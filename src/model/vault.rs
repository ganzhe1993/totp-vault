use super::types::{hlc_from, retained_payload};
use super::*;

/// Search rank: the issuer is the card's title, so a hit there outranks a hit in the
/// account name (its subtitle). Typing a provider keeps its accounts above rows that
/// only mention the query in an account name; `None` means the entry does not match.
fn match_rank(e: &Entry, q: &str) -> Option<u8> {
    if q.is_empty() {
        Some(0)
    } else if e.plain.issuer.to_lowercase().contains(q) {
        Some(0)
    } else if e.plain.name.to_lowercase().contains(q) {
        Some(1)
    } else {
        None
    }
}

fn matches_query(e: &Entry, q: &str) -> bool {
    match_rank(e, q).is_some()
}

fn hlc_tuple(h: &Hlc) -> totpvault_vault::v2::Hlc {
    (h.wall, h.ctr, h.dev.clone())
}

fn record_from_entry(e: &Entry, vault: &Vault) -> Record {
    // A clean entry keeps the exact ciphertext that was last persisted.
    if let Some(rec) = vault.records().iter().find(|r| r.key == e.key) {
        return rec.clone();
    }
    // No persisted record for this entry (a merged row whose save did not land).
    // Re-encrypting keeps the payload; writing an empty ciphertext would destroy it.
    let hlc = hlc_tuple(&e.hlc);
    let mut rec = if e.state == EntryState::Purged {
        Record {
            key: e.key.clone(),
            rev: e.rev,
            hlc,
            base_hlc: e.base_hlc.as_ref().map(hlc_tuple),
            deleted_at: e.deleted_at,
            state: EntryState::Purged.as_u8(),
            purged_at: e.purged_at,
            force: false,
            nonce: String::new(),
            ct: String::new(),
            dirty: false,
            max_seen_hlc: e.max_seen_hlc.as_ref().map(hlc_tuple),
        }
    } else {
        vault
            .encrypt(&e.plain, &e.key, e.rev.max(1), hlc.clone())
            .unwrap_or_else(|_| Record {
                key: e.key.clone(),
                rev: e.rev,
                hlc: hlc.clone(),
                base_hlc: None,
                deleted_at: 0,
                state: 0,
                purged_at: 0,
                force: false,
                nonce: String::new(),
                ct: String::new(),
                dirty: false,
                max_seen_hlc: None,
            })
    };
    rec.base_hlc = e.base_hlc.as_ref().map(hlc_tuple);
    rec.deleted_at = e.deleted_at;
    rec.state = e.state.as_u8();
    rec.purged_at = e.purged_at;
    rec.force = e.force;
    rec.dirty = false;
    rec.max_seen_hlc = e.max_seen_hlc.as_ref().map(hlc_tuple);
    rec
}

/// Remove one app-owned file. A missing file is already clear; any other error is
/// logged and makes the caller report a partial clear.
fn remove_local_file(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            crate::diag::error("clear/file", &e.to_string());
            false
        }
    }
}

/// A crash during a vault save can leave a hidden `.totpvault-*` temp file beside the
/// real one. It is unused but may hold a complete previous body, so a local wipe
/// removes those too.
fn remove_marker_temp_files(file: &Path) -> bool {
    let Some(dir) = file.parent() else {
        return true;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    let mut ok = true;
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".totpvault-")
        {
            ok &= remove_local_file(&entry.path());
        }
    }
    ok
}

/// Read the stored credentials, keeping "never configured" (no file) distinct from
/// "the file is there but cannot be read". Collapsing both into `None` is what made a
/// moved or corrupt `credentials.enc` look like a fresh install instead of an error.
fn vault_ref(
    vault: &totpvault_vault::v2::Vault,
    path: &std::path::Path,
) -> Result<Option<Credentials>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let secrets =
        crate::cloud::load_secrets(path, vault).map_err(|e| format!("credentials.enc: {e}"))?;
    Ok(Some(secrets.credentials))
}

impl State {
    /// Common post-open setup, shared by first-run creation and gate unlock.
    pub(crate) fn adopt_vault(&mut self, vault: Vault) {
        let entries: Vec<Entry> = vault
            .records()
            .iter()
            .filter_map(|r| Entry::from_record(&vault, r))
            .collect();
        // Carry the persisted high-water mark into the new session. A restart (or a
        // wall clock that moved backwards) must not let this device mint an HLC below
        // what it has already seen, or the cloud's conditional upsert rejects the push.
        let mut last = Hlc {
            wall: 0,
            ctr: 0,
            dev: self.device_id.clone(),
        };
        let mut pending = 0usize;
        for r in vault.records() {
            let hlc = hlc_from(r.hlc.clone());
            if hlc > last {
                last = hlc;
            }
            if let Some(seen) = &r.max_seen_hlc {
                let seen = hlc_from(seen.clone());
                if seen > last {
                    last = seen;
                }
            }
            if r.dirty {
                pending += 1;
            }
        }
        let path = self.credential_path();
        match vault_ref(&vault, &path) {
            Ok(creds) => self.net.credentials = creds,
            Err(detail) => {
                self.net.credentials = None;
                crate::diag::error("cloud/credentials", &detail);
                self.net.sync_error = Some("cloud.credentials");
                self.net.error_detail = None;
            }
        }
        // Opening the vault is a sync trigger. Without credentials the vault is
        // offline-complete and nothing is scheduled at all.
        self.net.unlock_sync = self.net.credentials.is_some();
        self.vault = Some(vault);
        self.entries = entries;
        self.expire_trash_local(now_ms());
        self.last_hlc = last;
        // Records left unpushed by the last session keep their dot and label honest
        // until the unlock round lands.
        if pending > 0 {
            self.net.sync = SyncState::Pending(pending);
        }
        self.gate.auth_error = None;
        self.creating = false;
        self.screen = Screen::Codes;
    }

    /// Clear payloads whose 90-day trash window has already closed. This is a local
    /// maintenance step, not an edit: the HLC is deliberately left alone so a restore
    /// performed on an offline device inside the window is not beaten by a "now" time.
    pub(crate) fn expire_trash_local(&mut self, now: i64) {
        let Some(vault) = self.vault.as_mut() else {
            return;
        };
        let mut records = vault.records().to_vec();
        let mut changed = false;
        for e in &mut self.entries {
            if e.is_trashed()
                && e.deleted_at > 0
                && now.saturating_sub(e.deleted_at) >= TRASH_TTL_MS
            {
                e.state = EntryState::Purged;
                e.purged_at = e.deleted_at.saturating_add(TRASH_TTL_MS);
                e.plain = PlainRecord::default();
                e.force = false;
                if let Some(r) = records.iter_mut().find(|r| r.key == e.key) {
                    r.state = EntryState::Purged.as_u8();
                    r.purged_at = e.purged_at;
                    r.nonce.clear();
                    r.ct.clear();
                    r.force = false;
                    changed = true;
                }
            }
        }
        if changed {
            if let Err(err) = vault.save(records) {
                crate::diag::error("vault/save", &err.to_string());
            }
        }
    }

    /// First run: a random data key is created, handed to the OS keystore, and the
    /// vault file is written without any password envelope. If the keystore refuses
    /// the key, the file is deleted rather than leaving an unopenable vault behind.
    pub fn create_vault(&mut self) -> bool {
        let Ok((vault, key)) = Vault::create(&self.vault_path) else {
            self.gate.auth_error = Some("create.key_failed");
            return false;
        };
        let id = vault.vault_id().to_string();
        if let Err(e) = self.key_store.save(&id, &key) {
            crate::diag::error("keystore/create", &e);
            let _ = std::fs::remove_file(&self.vault_path);
            self.gate.auth_error = Some("create.key_failed");
            return false;
        }
        self.adopt_vault(vault);
        true
    }

    /// Delete every local copy of the vault and return to first-run setup.
    ///
    /// This removes the vault file, settings, gate, cloud credentials, logs and the
    /// `vault_key` in the platform keystore. Cloud D1 data is deliberately left alone:
    /// it is ciphertext, and clearing one device is not a cloud-wide wipe. Refused while
    /// a network job is in flight, because the import worker writes `credentials.enc`
    /// after it returns.
    pub fn clear_local_data(&mut self) -> bool {
        if self.net.cloud_busy || self.net.sync == SyncState::Running {
            self.confirm_clear_data = false;
            self.net.error_detail = Some(crate::i18n::t("clear.busy").to_string());
            return false;
        }
        // A locked app has no Vault value, but the header still names the key to
        // remove from the platform store. Read it before deleting the file.
        let id = self
            .vault
            .as_ref()
            .map(|v| v.vault_id().to_string())
            .or_else(|| totpvault_vault::v2::read_vault_id(&self.vault_path).ok());
        let vault_path = self.vault_path.clone();
        let credentials = self.credential_path();
        let prefs = self.prefs_path.clone();
        // Drop every decrypted value before deleting the files it came from.
        self.lock();
        let mut ok = true;
        for path in [&credentials, &prefs] {
            ok &= remove_local_file(path);
        }
        if let Some(parent) = prefs.parent() {
            ok &= remove_local_file(&parent.join("totp-vault.log"));
            ok &= remove_local_file(&parent.join("totp-vault.log.1"));
        }
        ok &= remove_marker_temp_files(&vault_path);
        ok &= remove_marker_temp_files(&prefs);

        // The vault file is the sensitive one: remove it before its key, so a failure
        // here never leaves an unreadable file behind with no keychain entry.
        if !remove_local_file(&vault_path) {
            self.gate.auth_error = Some("clear.failed");
            self.confirm_clear_data = false;
            return false;
        }
        if let Some(id) = id {
            if let Err(e) = self.key_store.delete(&id) {
                crate::diag::error("clear/key", &e);
                ok = false;
            }
        }
        // Settings are gone with `prefs.json`; reset the session to defaults but keep
        // the language the window is already drawing in.
        let locale = self.locale;
        let locale_manual = self.prefs.locale_manual;
        self.prefs = crate::prefs::Prefs::default();
        self.prefs.locale = locale;
        self.prefs.locale_manual = locale_manual;
        self.device_id = device_id();
        self.prefs.device_id = self.device_id.clone();
        self.last_hlc = Hlc {
            wall: 0,
            ctr: 0,
            dev: self.device_id.clone(),
        };
        self.auto_lock_min = self.prefs.auto_lock_min;
        self.theme = self.prefs.theme_override;
        self.gate.auto_unlock_pending = false;
        self.lang_open = false;
        self.creating = true;
        self.screen = Screen::Unlock;
        self.selected_key = None;
        self.edit_key = None;
        self.undo_key = None;
        self.add = AddForm::default();
        self.confirm_purge = None;
        self.confirm_remove_cred = false;
        self.confirm_cloud_empty = false;
        self.confirm_uri = None;
        self.confirm_clear_data = false;
        self.net.credentials = None;
        self.net.cloud_token = TextEdit::new("");
        self.net.cloud_busy = false;
        self.net.sync = SyncState::Idle;
        self.net.sync_error = None;
        self.net.sync_message = None;
        self.net.error_detail = None;
        self.net.device_count = 0;
        self.net.last_sync_ms = 0;
        self.net.unlock_sync = false;
        self.net.edit_sync = false;
        let _ = self.net.import_latest.take();
        let _ = self.net.sync_latest.take();
        let _ = self.add_image_latest.take();
        self.gate.auth_error = (!ok).then_some("clear.failed");
        ok
    }

    pub fn lock(&mut self) {
        self.stop_scan();
        // A prompt started before the lock must never release the key after it.
        self.cancel_gate_prompt();
        if let Some(v) = &mut self.vault {
            v.lock();
        }
        self.vault = None;
        self.entries.clear();
        self.screen = Screen::Unlock;
        self.search = TextEdit::new("");
        self.menu_key = None;
        self.swipe = None;
        self.transfer.qr_drag = None;
        self.toast = None;
        self.lock_open = false;
        self.confirm_clear_data = false;
        // A round that is still on a worker has nothing to land into once the vault locks.
        self.net.net_progress = None;
        self.net.unlock_sync = false;
        self.net.edit_sync = false;
        self.net.net_step = (0, 0, 0);
        // A retry scheduled for a vault that just closed has nothing to sync into; the
        // next unlock schedules its own round.
        self.net.sync_retry_at = 0.0;
        self.net.sync_retry_n = 0;
        if self.net.sync == SyncState::Running {
            self.net.sync = SyncState::Idle;
        }
        // The transfer symbol and preview hold raw seeds: none may survive a lock.
        self.reset_transfer_export();
        self.reset_transfer_import();
        self.reset_google_import();
        self.reset_google_export();
    }

    /// Persist all dirty entries, generating a fresh per-record nonce and HLC.
    pub fn persist(&mut self) -> Result<(), String> {
        let Some(vault) = &mut self.vault else {
            return Ok(());
        };
        let clock = HlcClock::new(self.device_id.clone());
        let now = now_ms();
        let mut last = self.last_hlc.clone();
        let mut changed = 0usize;
        let mut records: Vec<Record> = Vec::with_capacity(self.entries.len());
        let mut written: Vec<String> = Vec::new();
        for e in &mut self.entries {
            if e.dirty {
                changed += 1;
                // A trashed row whose display payload could not be read has nothing
                // restorable left; promote it rather than failing to encrypt an empty
                // account on every later save.
                if e.state == EntryState::Trashed
                    && e.plain.secret.is_empty()
                    && e.plain.name.trim().is_empty()
                {
                    e.state = EntryState::Purged;
                    e.purged_at = e.purged_at.max(now);
                    e.force = false;
                }
                let h = clock.local(now, Some(&last));
                last = h.clone();
                e.rev += 1;
                e.hlc = h.clone();
                e.base_hlc = None;
                // A permanent delete has no plaintext left to encrypt: the tombstone
                // keeps only its state, and the row is still pushed with an empty
                // payload so the cloud and the other devices learn about it.
                let mut rec = if e.state == EntryState::Purged {
                    Record {
                        key: e.key.clone(),
                        rev: e.rev,
                        hlc: (h.wall, h.ctr, h.dev.clone()),
                        base_hlc: None,
                        deleted_at: e.deleted_at,
                        state: EntryState::Purged.as_u8(),
                        purged_at: if e.purged_at > 0 { e.purged_at } else { now },
                        force: false,
                        nonce: String::new(),
                        ct: String::new(),
                        dirty: true,
                        max_seen_hlc: None,
                    }
                } else {
                    vault
                        .encrypt(&e.plain, &e.key, e.rev, (h.wall, h.ctr, h.dev.clone()))
                        .map_err(|err| err.to_string())?
                };
                rec.deleted_at = e.deleted_at;
                rec.state = e.state.as_u8();
                rec.purged_at = e.purged_at;
                rec.force = e.force;
                rec.dirty = true;
                rec.max_seen_hlc = e.max_seen_hlc.as_ref().map(hlc_tuple);
                records.push(rec);
                written.push(e.key.clone());
            } else {
                records.push(record_from_entry(e, vault));
            }
        }
        self.last_hlc = last;
        vault.save(records).map_err(|err| {
            let detail = err.to_string();
            crate::diag::error("vault/save", &detail);
            detail
        })?;
        // Clear the pending flag only after the file write landed. Clearing it inside
        // the loop above lost the edit when save failed: the next persist skipped the
        // entry, while its already-bumped rev could still be pushed with the old
        // ciphertext (the AAD binds rev, so other devices could not decrypt it).
        for key in written {
            if let Some(e) = self.entries.iter_mut().find(|e| e.key == key) {
                e.dirty = false;
            }
        }
        if changed > 0 {
            self.net.sync = SyncState::Pending(changed);
            // A round already in flight must not overwrite what was just written.
            self.net.edit_seq += 1;
            // Add/delete/restore is a user action, not an idle trigger: sync it once now.
            self.net.edit_sync = self.net.credentials.is_some();
        }
        Ok(())
    }

    /// Persist from a UI handler and make a failed write visible. Persist keeps the
    /// dirty flags when the write fails, so the next save retries it; this only adds
    /// the toast (when the handler has a window clock) and the detail line.
    pub fn persist_or_report(&mut self, clock: Option<f64>) {
        if let Err(e) = self.persist() {
            crate::diag::error("vault/save", &e);
            self.net.error_detail = Some(crate::i18n::t("vault.save_failed").to_string());
            if let Some(clock) = clock {
                self.toast = Some(crate::i18n::t("vault.save_failed").to_string());
                self.toast_until = clock + 4.0;
            }
        }
    }

    pub fn add_entry(&mut self) -> Result<(), &'static str> {
        let mut plain = self.add.to_plain();
        if plain.name.trim().is_empty() {
            return Err("add.name_required");
        }
        let account = plain.account().map_err(|_| "add.invalid")?;
        // Store the normalized secret: the record key is derived from it, so the
        // same account entered with a different case/spacing must hash identically.
        plain.secret = account.secret;
        let key = totpvault_vault::v2::account_key(&plain.secret);
        // A QR/photo import overwrites an account that is already there; a hand-typed
        // duplicate keeps asking the user to confirm what they meant.
        let imported = self.add.scanned_secret.as_deref() == Some(plain.secret.as_str());
        if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
            if existing.is_active() && !imported {
                return Err("add.duplicate");
            }
            // The key is the identity: one secret is one record. An import refreshes
            // it, and adding a trashed or purged key is an explicit resurrection.
            existing.state = EntryState::Active;
            existing.deleted_at = 0;
            existing.purged_at = 0;
            existing.force = true;
            existing.plain = plain;
            existing.dirty = true;
        } else {
            self.entries.push(Entry {
                key,
                rev: 0,
                hlc: self.last_hlc.clone(),
                base_hlc: None,
                state: EntryState::Active,
                deleted_at: 0,
                purged_at: 0,
                dirty: true,
                max_seen_hlc: None,
                force: true,
                plain,
            });
        }
        self.add = AddForm::default();
        self.screen = Screen::Codes;
        Ok(())
    }

    pub fn soft_delete(&mut self, key: &str, clock: f64) {
        let Some(e) = self.entries.iter_mut().find(|e| e.key == key) else {
            return;
        };
        if !e.is_active() {
            return;
        }
        e.state = EntryState::Trashed;
        e.deleted_at = now_ms();
        e.purged_at = 0;
        e.force = false;
        e.dirty = true;
        self.undo_key = Some(key.to_string());
        self.menu_key = None;
        self.swipe = None;
        self.show_toast(crate::i18n::t("undo.delete"), clock);
    }

    pub fn restore(&mut self, key: &str) -> bool {
        let Some(index) = self.entries.iter().position(|e| e.key == key) else {
            return false;
        };
        if !self.entries[index].can_restore(now_ms()) {
            return false;
        }
        // A trashed entry was loaded without its secret. Restoring it must decrypt
        // the retained payload again; otherwise persisting writes back an empty account
        // and the next sync pushes that emptiness to every other device.
        let recovered = self.vault.as_ref().and_then(|vault| {
            vault
                .records()
                .iter()
                .find(|r| r.key == key)
                .and_then(|rec| retained_payload(vault, rec))
        });
        let e = &mut self.entries[index];
        match recovered {
            Some(plain) => e.plain = plain,
            // Only a reclaimed payload can bring the account back: a trashed entry
            // holds its name and issuer for display, never its secret.
            None if e.plain.secret.is_empty() => return false,
            None => {}
        }
        e.state = EntryState::Active;
        e.deleted_at = 0;
        e.purged_at = 0;
        // The user explicitly chose "restore": it may beat an older purge that this
        // offline device has not seen yet. A newer purge still wins below.
        e.force = true;
        e.dirty = true;
        self.undo_key = None;
        true
    }

    /// Permanent delete: the payload is dropped now, the marker stays forever.
    /// `deleted_at` keeps its original value (the 90-day window is anchored to it);
    /// `purged_at` records this action instead.
    pub fn purge(&mut self, key: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.key == key) {
            if e.is_purged() {
                self.confirm_purge = None;
                return;
            }
            if e.deleted_at <= 0 {
                e.deleted_at = now_ms();
            }
            e.state = EntryState::Purged;
            e.purged_at = now_ms();
            e.plain = PlainRecord::default();
            e.force = false;
            e.dirty = true;
        }
        self.undo_key = None;
        self.confirm_purge = None;
        self.menu_key = None;
        self.swipe = None;
        if self.selected_key.as_deref() == Some(key) {
            self.selected_key = None;
        }
        if self.edit_key.as_deref() == Some(key) {
            self.edit_key = None;
        }
    }

    pub fn visible(&self) -> Vec<&Entry> {
        let q = self.search.text.trim().to_lowercase();
        let mut out: Vec<(u8, &Entry)> = self
            .entries
            .iter()
            .filter(|e| e.state == EntryState::Active)
            .filter_map(|e| match_rank(e, &q).map(|rank| (rank, e)))
            .collect();
        // Provider-name hits first, then account-name hits; within a rank the list keeps
        // the alphabetical-by-account order it has always used.
        out.sort_by_cached_key(|(rank, e)| (*rank, e.plain.name.to_lowercase()));
        out.into_iter().map(|(_, e)| e).collect()
    }

    /// The query hid every card even though the vault holds active accounts. The list is
    /// filtered, not empty, and the empty state must say that instead of asking for a secret
    /// the user already has.
    pub fn no_matches(&self) -> bool {
        let q = self.search.text.trim().to_lowercase();
        if q.is_empty() {
            return false;
        }
        let mut active = false;
        for e in &self.entries {
            if e.state != EntryState::Active {
                continue;
            }
            if matches_query(e, &q) {
                return false;
            }
            active = true;
        }
        active
    }

    pub fn trashed(&self) -> Vec<&Entry> {
        // `view` must not read the clock; the one-second tick keeps `now_sec` current.
        let now = self.now_sec.saturating_mul(1000);
        self.entries
            .iter()
            .filter(|e| e.is_trashed() && e.days_left(now) > 0)
            .collect()
    }

    pub fn save_edit(&mut self) {
        let Some(old_key) = self.edit_key.clone() else {
            return;
        };
        // The record may have been permanently deleted by another device while this
        // form was open. Saving would resurrect it with a fresh HLC; close instead.
        let Some(entry) = self.entries.iter().find(|e| e.key == old_key) else {
            return;
        };
        if !entry.is_active() {
            self.edit_key = None;
            self.screen = Screen::Codes;
            return;
        }
        // The secret is the identity and editing never changes it: the form shows it
        // read-only, and here the stored secret overrides whatever the form holds, so
        // a save can never rotate the key. Replacing a key means deleting the account
        // and adding it again.
        let mut plain = self.add.to_plain();
        plain.secret = entry.plain.secret.clone();
        if plain.name.trim().is_empty() {
            self.add.error = Some("add.name_required");
            return;
        }
        // Validation only: the key stays byte-for-byte as stored.
        if plain.account().is_err() {
            self.add.error = Some("add.invalid");
            return;
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.key == old_key) {
            e.plain = plain;
            e.dirty = true;
        }
        if let Err(e) = self.persist() {
            crate::diag::error("vault/save", &e);
            self.net.error_detail = Some(crate::i18n::t("vault.save_failed").to_string());
        }
        self.edit_key = None;
        self.screen = Screen::Codes;
    }
}
