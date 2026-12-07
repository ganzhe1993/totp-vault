use super::*;

impl State {
    /// Colour of the dot between an account name and its issuer: that entry's cloud
    /// backup state. Local-only stays neutral, unsynced changes warn, blocked syncs fail.
    pub fn backup_color(&self, e: &Entry, t: &crate::theme::AppTheme) -> rune::Color {
        if self.net.credentials.is_none() {
            return t.line_strong;
        }
        match self.net.sync {
            SyncState::Blocked | SyncState::Conflict(_) => t.danger,
            SyncState::Pending(_) | SyncState::Running => t.warn,
            SyncState::Idle if e.dirty => t.warn,
            SyncState::Idle => t.ok,
        }
    }

    /// Build the plaintext same-app transfer code from active accounts. This is a
    /// deliberate export: no vault key, no encryption, no key prompt on the other side.
    pub fn build_transfer_export(&mut self) -> bool {
        self.reset_transfer_export();
        let records: Vec<PlainRecord> = self
            .entries
            .iter()
            .filter(|e| e.is_active())
            .map(|e| e.plain.clone())
            .collect();
        match totpvault_vault::transfer::build(&records) {
            Ok(export) => {
                self.transfer.exported = export.exported;
                self.transfer.skipped = export.skipped_invalid;
                self.set_transfer_frames(export.batches);
                true
            }
            Err(_) => {
                self.net.sync_message = Some("backup.empty");
                false
            }
        }
    }

    /// UI handler for the same-app branch. `tx.instant()` repaints the symbol.
    pub fn request_transfer(&mut self, tx: &mut rune::Tx) {
        // One branch at a time: opening the app transfer retires the Google one, so the
        // screen shows a single symbol and holds a single set of plaintext seeds.
        self.reset_google_export();
        self.build_transfer_export();
        tx.instant();
    }

    /// Forget a generated same-app transfer and its pixels; also used on lock/leave.
    pub fn reset_transfer_export(&mut self) {
        if self.transfer.qr_drag.is_some_and(|d| d.key == "backup/qr") {
            self.transfer.qr_drag = None;
        }
        self.transfer.qr_frames.clear();
        self.transfer.qr_index = 0;
        self.transfer.qr = None;
        self.transfer.exported = 0;
        self.transfer.skipped = 0;
    }

    /// Cache a batch set and show the first symbol.
    pub fn set_transfer_frames(&mut self, frames: Vec<String>) {
        self.transfer.qr_frames = frames;
        self.transfer.qr_index = 0;
        self.refresh_transfer_qr();
    }

    pub(crate) fn refresh_transfer_qr(&mut self) {
        self.transfer.qr = None;
        let Some(frame) = self.transfer.qr_frames.get(self.transfer.qr_index) else {
            return;
        };
        // Whole-module pixels, so the nearest filter in the view keeps the symbol crisp
        // when every frame is drawn into the same square. The largest module size that
        // still fits the card wins; a symbol too dense for that is downscaled, not clipped.
        for module_px in [5u32, 4, 3, 2] {
            let Ok((w, h, rgba)) = totpvault_qrimg::frame_to_rgba(frame, module_px) else {
                continue;
            };
            if w as f32 <= 330.0 || module_px == 2 {
                self.transfer.qr = Some(rune::Pixels::from_rgba(w, h, rgba));
                return;
            }
        }
    }

    /// Frame-by-frame paging. A transfer is scanned manually, so nothing advances on a timer.
    pub fn step_transfer_qr(&mut self, dir: i32) {
        if self.transfer.qr_frames.is_empty() {
            return;
        }
        let n = self.transfer.qr_frames.len() as i32;
        self.transfer.qr_index = (self.transfer.qr_index as i32 + dir).rem_euclid(n) as usize;
        self.refresh_transfer_qr();
    }

    pub fn reset_google_import(&mut self) {
        self.transfer.google_import = GoogleImport::default();
    }

    /// Parse the text from a screenshot of Google's transfer QR. The result is only a
    /// preview: no seed enters the vault until `import_google_accounts` is pressed.
    pub fn read_google_transfer(&mut self, text: &str) {
        match totpvault_totp::parse_migration_uri(text) {
            Ok(parsed) => {
                self.transfer.google_import = GoogleImport {
                    accounts: parsed.accounts,
                    skipped_hotp: parsed.skipped_hotp,
                    skipped_unsupported: parsed.skipped_unsupported,
                    skipped_invalid: parsed.skipped_invalid,
                    skipped_duplicate: parsed.skipped_duplicate,
                    batch_index: parsed.batch_index,
                    batch_size: parsed.batch_size,
                    error: None,
                };
            }
            Err(_) => {
                crate::diag::warn("google/parse", "unreadable transfer code");
                self.reset_google_import();
                self.transfer.google_import.error = Some("google.invalid");
            }
        }
    }

    /// Copy the previewed accounts into the live vault. The secret is the record
    /// identity, so an account that is already present — active or trashed — is
    /// overwritten by the imported data instead of being added twice. Returns how
    /// many accounts the import handled.
    pub fn import_google_accounts(&mut self) -> usize {
        let parsed = std::mem::take(&mut self.transfer.google_import);
        if parsed.accounts.is_empty() {
            return 0;
        }
        let mut imported = 0;
        for a in parsed.accounts {
            let plain = totpvault_vault::v2::PlainRecord::from_account(&a);
            let key = totpvault_vault::v2::account_key(&plain.secret);
            if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
                existing.plain = plain;
                existing.state = EntryState::Active;
                existing.deleted_at = 0;
                existing.purged_at = 0;
                existing.force = true;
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
            imported += 1;
        }
        imported
    }

    pub fn reset_transfer_import(&mut self) {
        self.transfer.import = TransferImport::default();
    }

    /// Parse one plaintext `totpvault-transfer://` QR. The payload already carries
    /// complete records; the preview only drops duplicates within the same batch.
    pub fn read_transfer(&mut self, text: &str) {
        match totpvault_vault::transfer::parse_uri(text) {
            Ok(batch) => {
                let mut seen = std::collections::HashSet::new();
                let mut accounts = Vec::with_capacity(batch.accounts.len());
                let mut skipped_duplicate = 0;
                for account in batch.accounts {
                    let key = totpvault_vault::v2::account_key(&account.secret);
                    if !seen.insert(key) {
                        skipped_duplicate += 1;
                        continue;
                    }
                    accounts.push(account);
                }
                self.transfer.import = TransferImport {
                    accounts,
                    batch_index: batch.batch,
                    batch_size: batch.total,
                    skipped_duplicate,
                    error: None,
                };
            }
            Err(_) => {
                crate::diag::warn("transfer/parse", "unreadable app transfer code");
                self.reset_transfer_import();
                self.transfer.import.error = Some("transfer.invalid");
            }
        }
    }

    /// Copy the previewed records into the live vault. The secret is the identity, so an
    /// existing account is replaced in place by the full record carried in the code.
    pub fn import_transfer_accounts(&mut self) -> usize {
        let parsed = std::mem::take(&mut self.transfer.import);
        if parsed.accounts.is_empty() {
            return 0;
        }
        let mut imported = 0;
        for plain in parsed.accounts {
            let key = totpvault_vault::v2::account_key(&plain.secret);
            if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
                existing.plain = plain;
                existing.state = EntryState::Active;
                existing.deleted_at = 0;
                existing.purged_at = 0;
                existing.force = true;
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
            imported += 1;
        }
        imported
    }

    pub fn reset_google_export(&mut self) {
        if self
            .transfer
            .qr_drag
            .is_some_and(|d| d.key == "backup/google-qr")
        {
            self.transfer.qr_drag = None;
        }
        self.transfer.google_export = GoogleExport::default();
    }

    /// Build Google-compatible transfer codes from the live (non-trashed) accounts and
    /// render the first QR. The URIs hold raw seeds in memory until the screen is left.
    pub fn build_google_export(&mut self) -> bool {
        self.reset_google_export();
        let accounts: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.state == EntryState::Active)
            .filter_map(|e| e.plain.account().ok())
            .collect();
        let batch_id = (now_ms() & 0x7fff_ffff) as i32;
        match totpvault_totp::build_migration_export(&accounts, batch_id) {
            Ok(export) => {
                let g = &mut self.transfer.google_export;
                g.exported = export.exported;
                g.skipped_period = export.skipped_period;
                g.skipped_invalid = export.skipped_invalid;
                g.batches = export.batches;
            }
            Err(_) => {
                crate::diag::warn("google/export", "no exportable accounts");
                self.transfer.google_export.error = Some("backup.google_empty");
                return false;
            }
        }
        self.refresh_google_export_qr();
        true
    }

    /// UI handler for the Google-compatible branch.
    pub fn request_google_export(&mut self, tx: &mut rune::Tx) {
        // Same rule, mirrored: the Google code replaces the app transfer instead of
        // stacking a second symbol (and a second plaintext payload) under it.
        self.reset_transfer_export();
        self.build_google_export();
        tx.instant();
    }

    pub(crate) fn refresh_google_export_qr(&mut self) {
        self.transfer.google_export.qr = None;
        let Some(uri) = self
            .transfer
            .google_export
            .batches
            .get(self.transfer.google_export.index)
            .map(|b| b.uri.clone())
        else {
            return;
        };
        // Same whole-module rendering as the app transfer: batches differ in payload
        // size, and the view scales each frame into one fixed square so paging does not
        // change the symbol's footprint.
        for module_px in [5u32, 4, 3, 2] {
            let Ok((w, h, rgba)) = totpvault_qrimg::frame_to_rgba(&uri, module_px) else {
                continue;
            };
            if w as f32 <= 330.0 || module_px == 2 {
                self.transfer.google_export.qr = Some(rune::Pixels::from_rgba(w, h, rgba));
                return;
            }
        }
    }

    pub fn step_google_export_qr(&mut self, dir: i32) {
        if self.transfer.google_export.batches.is_empty() {
            return;
        }
        let n = self.transfer.google_export.batches.len() as i32;
        self.transfer.google_export.index =
            (self.transfer.google_export.index as i32 + dir).rem_euclid(n) as usize;
        self.refresh_google_export_qr();
    }
}
