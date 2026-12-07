use super::*;

/// Delays before the automatic retries of a round that died at the socket layer. The
/// first is short enough that one closed keep-alive connection costs a second instead of
/// leaving the screen blocked; the streak stops after these and leaves the banner, the
/// sync button and the next unlock to the user.
const RETRY_BACKOFF_S: [f64; 4] = [2.0, 5.0, 15.0, 30.0];

impl State {
    pub fn sync_label(&self) -> &'static str {
        match self.net.sync {
            SyncState::Idle => "cloud.synced",
            SyncState::Pending(_) => "cloud.pending",
            SyncState::Running => "cloud.running",
            SyncState::Blocked => "cloud.blocked",
            SyncState::Conflict(n) if n > 0 => "cloud.blocked",
            SyncState::Conflict(_) => "cloud.synced",
        }
    }

    pub fn credential_path(&self) -> PathBuf {
        self.vault_path.with_file_name("credentials.enc")
    }

    /// Start the import on a worker. Every request to Cloudflare happens off the UI
    /// thread, so a slow account (or a slow link) can no longer freeze the window while
    /// the lookup runs; `poll` lands the answer and the stage arrives through `Progress`.
    pub fn request_import(&mut self, clock: f64) {
        use crate::cloud::{Progress, VaultInfo};
        self.touch(clock);
        self.net.sync_error = None;
        self.net.error_detail = None;
        if self.net.cloud_busy {
            return;
        }
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let info = VaultInfo {
            vault_id: vault.vault_id().to_string(),
            kdf_salt: vault.key_material().kdf_salt_b64(),
            key_epoch: vault.key_epoch(),
        };
        let token = Zeroizing::new(self.net.cloud_token.text.clone());
        self.net.cloud_token = TextEdit::new("");
        let path = self.credential_path();
        let progress = Progress::new();
        self.net.cloud_busy = true;
        self.net.net_progress = Some(progress.clone());
        self.net.net_step = (0, 0, 0);
        self.net.net_started_ms = now_ms();
        self.net.import_seq += 1;
        self.net.import_latest.request((), move |_| {
            crate::cloud::import_and_store(&token, &info, &vault, &path, &progress)
        });
    }

    /// Called from `poll`: land a finished import and redraw once.
    pub fn take_import_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.net.import_latest.take() else {
            return false;
        };
        self.net.cloud_busy = false;
        self.net.net_progress = None;
        self.net.net_step = (0, 0, 0);
        match result {
            Ok(creds) => {
                self.net.credentials = Some(creds);
                self.net.sync = SyncState::Idle;
                self.net.sync_message = None;
                self.net.sync_error = None;
                self.net.error_detail = None;
                // Entering a token is the user asking for the cloud's data: pull it in
                // right away instead of waiting for the next unlock/focus trigger. This
                // reuses the unthrottled edit path, so the 30 s gap does not apply.
                self.net.edit_sync = true;
                // No screen change: the import was started from the cloud screen, and a
                // user who navigated away meanwhile should not be pulled back.
            }
            // The worker already logged the stage detail, redacted; the UI only needs
            // the label, which is ours to translate.
            Err(err) => {
                self.net.sync_error = Some(err.key);
                self.net.error_detail = None;
            }
        }
        tx.instant();
        true
    }

    /// The shared gate for every automatic round: a configured vault, nothing in
    /// flight, and no round that finished a moment ago. Pure, so the policy is testable
    /// without a network.
    pub(crate) fn sync_allowed(&self) -> bool {
        self.vault.is_some()
            && self.net.credentials.is_some()
            && !self.net_busy()
            && !(self.net.last_sync_ms != 0
                && now_ms() - self.net.last_sync_ms < UNLOCK_SYNC_GAP_MS)
    }

    /// Whether a round is due because the vault just opened.
    pub fn sync_due_after_unlock(&self) -> bool {
        self.net.unlock_sync && self.sync_allowed()
    }

    /// Called from `tick`: start the unlock round at most once per unlock. A failure lands
    /// in `take_sync_result` like any other round and leaves local data untouched.
    pub fn sync_after_unlock(&mut self, clock: f64) -> bool {
        let due = self.sync_due_after_unlock();
        self.net.unlock_sync = false;
        if !due {
            return false;
        }
        self.request_sync(clock);
        true
    }

    /// Called from the focus hook: coming back to the window is a trigger too, throttled by
    /// the same 30 s gap so alt-tabbing cannot dial Cloudflare in a loop.
    pub fn sync_after_focus(&mut self, clock: f64) -> bool {
        if !self.sync_allowed() {
            return false;
        }
        self.request_sync(clock);
        true
    }

    /// A user action — the sync button, a token import, an edit — starts a new streak of
    /// automatic retries and then runs one round.
    pub fn request_sync(&mut self, clock: f64) {
        self.net.sync_retry_n = 0;
        self.request_round(clock);
    }

    /// One round, from a caller that already decided one is due.
    pub(crate) fn request_round(&mut self, clock: f64) {
        use crate::cloud::{load_secrets, Progress};
        self.touch(clock);
        self.net.sync_message = None;
        self.net.sync_retry_at = 0.0;
        if self.net.sync == SyncState::Running {
            return;
        }
        let Some(creds) = self.net.credentials.clone() else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let path = self.credential_path();
        let secrets = match load_secrets(&path, &vault) {
            Ok(s) => s,
            Err(_) => {
                crate::diag::error("cloud/secrets", "no readable encrypted credentials");
                self.net.sync = SyncState::Blocked;
                self.net.sync_error = Some("cloud.credentials");
                self.net.error_detail = None;
                return;
            }
        };
        let token = Zeroizing::new(secrets.token);
        self.net.sync_seq = self.net.edit_seq;
        // This round's snapshot carries every change persisted so far, so a pending
        // edit-triggered round would only repeat it.
        self.net.edit_sync = false;
        let (entries, device_id) = (self.entries.clone(), self.device_id.clone());
        let progress = Progress::new();
        self.net.sync = SyncState::Running;
        self.net.net_progress = Some(progress.clone());
        self.net.net_step = (0, 0, 0);
        self.net.net_started_ms = now_ms();
        self.net.sync_latest.request((), move |_| {
            crate::cloud::sync_once(&vault, entries, &creds, &token, &device_id, &progress)
        });
    }

    /// Called from `poll`: merge a finished round into the visible list and redraw once.
    pub fn take_sync_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.net.sync_latest.take() else {
            return false;
        };
        self.net.net_progress = None;
        self.net.net_step = (0, 0, 0);
        // A vault that locked while the round ran must not be repopulated from it.
        if self.vault.is_none() {
            self.net.sync = SyncState::Idle;
            tx.instant();
            return true;
        }
        match result {
            Ok(report) => {
                self.apply_sync(report);
                self.net.sync = SyncState::Idle;
                self.net.last_sync_ms = now_ms();
                self.net.sync_message = None;
                self.net.sync_error = None;
                self.net.error_detail = None;
                self.net.sync_retry_at = 0.0;
                self.net.sync_retry_n = 0;
            }
            Err(e) => {
                let key = crate::cloud::sync_error_key(&e);
                self.net.sync = SyncState::Blocked;
                self.net.sync_error = Some(key);
                self.net.sync_message = Some("cloud.blocked");
                // The banner carries this app's own short reason; the transport string
                // (an English library message with the api url inside) is already in the
                // log, written by `sync_once` for this same failure.
                self.net.error_detail = None;
                self.schedule_retry(tx.clock(), key);
            }
        }
        tx.instant();
        true
    }

    /// Schedule the automatic retry of a round that failed at the network layer, for
    /// `tick` to fire. Only an unreachable edge is retried: a bad token, a foreign vault
    /// or a quota refusal needs the user, and repeating it would only repeat the refusal.
    fn schedule_retry(&mut self, clock: f64, key: &'static str) {
        self.net.sync_retry_at = 0.0;
        if key != "cloud.offline" {
            self.net.sync_retry_n = 0;
            return;
        }
        let Some(delay) = RETRY_BACKOFF_S.get(self.net.sync_retry_n as usize) else {
            return;
        };
        self.net.sync_retry_n += 1;
        self.net.sync_retry_at = clock + delay;
    }

    /// Adopt a round's rows. An edit made while the round was in flight wins and is
    /// pushed by the next round instead of being overwritten here. Either way the
    /// merged records are written back to the vault: a pulled account, a conflict copy
    /// or a remote delete that only lives in memory would vanish on the next unlock.
    pub(crate) fn apply_sync(&mut self, report: crate::cloud::SyncReport) {
        self.net.device_count = report.device_count;
        // A purge may have landed while a sheet or the code screen was open. Drop
        // every reference to it before the list is replaced; the marker itself stays
        // in `entries`, hidden from the trash and the account list.
        for key in &report.deleted {
            if self.selected_key.as_deref() == Some(key) {
                self.selected_key = None;
            }
            if self.menu_key.as_deref() == Some(key) {
                self.menu_key = None;
            }
            if self.edit_key.as_deref() == Some(key) {
                self.edit_key = None;
                // The form still holds the secret; never leave it behind.
                self.add = AddForm::default();
                if self.screen == Screen::Edit {
                    self.screen = Screen::Codes;
                }
            }
            if self.undo_key.as_deref() == Some(key) {
                self.undo_key = None;
            }
            if self.confirm_purge.as_deref() == Some(key) {
                self.confirm_purge = None;
            }
            if self.swipe.as_ref().is_some_and(|s| s.key == *key) {
                self.swipe = None;
            }
        }
        let untouched = self.net.edit_seq == self.net.sync_seq;
        let mut records = report.records;
        if untouched {
            self.entries = report.entries;
        } else {
            for row in report.entries {
                match self.entries.iter_mut().find(|e| e.key == row.key) {
                    // A persisted edit (delete/undo/add) made while this round ran is newer
                    // than the report's snapshot: keep it and let the next round push it.
                    Some(local) if local.dirty || local.hlc > row.hlc => {}
                    Some(local) => *local = row,
                    None => self.entries.push(row),
                }
            }
            // Keep every record written while the round ran. The report snapshot is
            // older than those bytes, so replacing the file with it would undo them;
            // a key the report dropped for a hard delete resurfaces here and is
            // settled by the next round.
            let current: Vec<Record> = self
                .vault
                .as_ref()
                .map(|v| v.records().to_vec())
                .unwrap_or_default();
            for local in current {
                match records.iter().position(|r| r.key == local.key) {
                    Some(i) if records[i].hlc < local.hlc => records[i] = local,
                    None => records.push(local),
                    _ => {}
                }
            }
        }
        if let Some(vault) = self.vault.as_mut() {
            if let Err(err) = vault.save(records) {
                // The round succeeded on the wire; failing to write it down is a local
                // disk problem and is reported in the log, not as a sync error.
                crate::diag::error("vault/save", &err.to_string());
            }
        }
    }

    /// Whether a network job is in flight, whichever screen started it.
    pub fn net_busy(&self) -> bool {
        self.net.cloud_busy || self.net.sync == SyncState::Running
    }

    /// Seconds the running job has spent so far; 0 when nothing is running.
    pub fn net_elapsed(&self) -> i64 {
        if !self.net_busy() || self.net.net_started_ms == 0 {
            return 0;
        }
        (now_ms() - self.net.net_started_ms).max(0) / 1000
    }

    /// The one-line description of what the worker is doing right now.
    pub fn net_label(&self) -> String {
        let (code, index, total) = self.net.net_step;
        if code == 0 {
            return crate::i18n::t("cloud.connecting").to_string();
        }
        if code == crate::cloud::stage::PROBE && total > 0 {
            return crate::i18n::f("cloud.step_probe", "value", &format!("{index}/{total}"));
        }
        let key = match code {
            crate::cloud::stage::ACCOUNT => "cloud.step_account",
            crate::cloud::stage::DATABASES => "cloud.step_databases",
            crate::cloud::stage::PROBE => "cloud.step_probe_one",
            crate::cloud::stage::CREATE => "cloud.step_create",
            crate::cloud::stage::SCHEMA => "cloud.step_schema",
            crate::cloud::stage::META => "cloud.step_meta",
            crate::cloud::stage::PUSH => "cloud.step_push",
            crate::cloud::stage::PULL => "cloud.step_pull",
            crate::cloud::stage::DEVICES => "cloud.step_devices",
            crate::cloud::stage::PURGE => "cloud.step_purge",
            _ => "cloud.connecting",
        };
        crate::i18n::t(key).to_string()
    }
}
