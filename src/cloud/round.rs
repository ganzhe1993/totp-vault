use super::transport::D1Transport;
use super::*;

/// Classify a sync error string (already logged with its full detail) so the UI
/// can show a short stable label while the detail stays available in the log.
pub fn sync_error_key(detail: &str) -> &'static str {
    if detail == "cloud.mismatch" {
        return "cloud.mismatch";
    }
    let lower = detail.to_ascii_lowercase();
    if lower.contains("authentication failed") || lower.contains("forbidden") {
        "cloud.invalid_token"
    } else if lower.contains("not found") {
        "cloud.no_db"
    } else if lower.contains("rate limited") {
        "cloud.rate_limited"
    } else if lower.contains("quota") {
        "cloud.quota"
    } else if lower.contains("server error") {
        "cloud.server"
    } else if lower.contains("network error") {
        "cloud.offline"
    } else {
        "cloud.error"
    }
}

fn make_meta(vault: &Vault) -> Meta {
    let m = vault.key_material();
    Meta {
        app_tag: "totp-vault/4".into(),
        vault_id: m.vault_id_str.clone(),
        schema_ver: SCHEMA_VER,
        kdf_salt: m.kdf_salt_b64(),
        key_epoch: m.key_epoch,
        created_at: crate::model::now_ms(),
        updated_at: crate::model::now_ms(),
    }
}

/// What one successful round hands back to the UI thread.
pub struct SyncReport {
    /// The round's rows, already merged with remote wins, decrypted where needed.
    pub entries: Vec<Entry>,
    /// Keys that became permanently deleted this round. The caller clears UI
    /// references; the no-payload marker stays in `entries` and on disk.
    pub deleted: Vec<String>,
    /// The records to persist, carrying the exact ciphertext the cloud holds. Saving
    /// these is what makes a pulled row, a conflict copy or a hard delete survive a
    /// restart; without it the next unlock resurrects the previous local snapshot.
    pub records: Vec<totpvault_vault::v2::Record>,
    pub device_count: usize,
    pub pushed: usize,
    pub pulled: usize,
    pub conflicts: usize,
}

/// Run one round of sync against D1 using the same ciphertext bytes stored locally.
///
/// The round itself (`sync_round`) verifies `meta`, creates the schema only when the
/// database is empty, and pushes/pulls. This function used to `ensure_schema` (five
/// writes) and read `meta` up front, then the round repeated both — nine round trips
/// before a single row moved. Now the common case is one.
pub fn sync_once(
    vault: &Vault,
    entries: Vec<Entry>,
    creds: &Credentials,
    token: &str,
    device_id: &str,
    progress: &Progress,
) -> Result<SyncReport, String> {
    let started = Instant::now();

    let result = sync_round_try(vault, entries, creds, token, device_id, progress);
    let elapsed = started.elapsed().as_millis();
    match &result {
        Ok(report) => crate::diag::info(
            "cloud/sync",
            &format!(
                "ok in {elapsed}ms pushed={} pulled={} conflicts={} devices={} stages: {}",
                report.pushed,
                report.pulled,
                report.conflicts,
                report.device_count,
                progress.trace()
            ),
        ),
        Err(error) => crate::diag::error(
            "cloud/sync",
            &format!(
                "failed in {elapsed}ms: {} — stages: {}",
                crate::diag::redact(error, &[token]),
                progress.trace()
            ),
        ),
    }
    result
}

fn sync_round_try(
    vault: &Vault,
    mut entries: Vec<Entry>,
    creds: &Credentials,
    token: &str,
    device_id: &str,
    progress: &Progress,
) -> Result<SyncReport, String> {
    let mut transport = D1Transport::new(creds, token).with_progress(progress.clone());

    transport.vault_id = vault.vault_id().to_string();
    progress.set(stage::META);
    match transport.meta().map_err(|e| e.to_string())? {
        Some(m) if m.app_tag != "totp-vault/4" || m.schema_ver != SCHEMA_VER => {
            return Err("cloud.mismatch".into());
        }
        Some(_) => {}
        None => {
            // Brand-new database: create the tables once, then record its identity.
            transport.ensure_schema().map_err(|e| e.to_string())?;
            transport
                .put_meta(&make_meta(vault))
                .map_err(|e| e.to_string())?;
        }
    }
    let mut rows = local_rows(vault, &entries);
    let opts = SyncOptions {
        device_id: device_id.to_string(),
        device_name: device_id.to_string(),
        now_ms: crate::model::now_ms(),
        ..SyncOptions::default()
    };
    let outcome = sync_round(&mut rows, &transport, &opts).map_err(|e| e.to_string())?;
    // Pulled rows that are new or won remotely become entries; decrypt with our key.
    for row in &rows {
        let state = row.state;
        if let Some(e) = entries.iter_mut().find(|e| e.key == row.key) {
            let known = vault.records().iter().find(|r| r.key == row.key);
            let payload_changed = known.is_none_or(|r| r.ct != row.ct);
            e.hlc = row.hlc.clone();
            e.base_hlc = row.base_hlc.clone();
            e.state =
                EntryState::from_u8(state).ok_or_else(|| "invalid record state".to_string())?;
            e.deleted_at = row.deleted_at;
            e.purged_at = row.purged_at;
            e.force = row.force;
            e.max_seen_hlc = row.max_seen_hlc.clone();
            // The round's merge is the state that gets written to disk; the pending
            // (outbox) flag lives on the record, not on this in-memory copy.
            e.dirty = false;
            match state {
                STATE_PURGED => {
                    // Keep a marker, never the payload or the secret.
                    e.plain = totpvault_vault::v2::PlainRecord::default();
                }
                STATE_TRASHED => {
                    // A tombstone wins, but its retained payload still names the account
                    // in the 90-day trash. Keep only that: the secret must not stay alive
                    // in memory once the account is deleted.
                    e.plain = crate::model::trash_display(vault, &record_of(row));
                }
                STATE_ACTIVE if payload_changed && !row.ct.is_empty() => {
                    // The winning row carries the ciphertext another device wrote. Updating
                    // only the metadata would leave the old plaintext on screen forever.
                    if let Ok(plain) = vault.decrypt(&record_of(row)) {
                        e.plain = plain;
                    }
                }
                _ => {}
            }
        } else if state == STATE_PURGED {
            // New to this device: land a no-payload marker so a stale local copy can
            // never be re-uploaded, and an explicit re-add can prove it saw the purge.
            if let Some(entry) = Entry::from_record(vault, &record_of(row)) {
                entries.push(entry);
            }
        } else if !row.nonce.is_empty() && !row.ct.is_empty() {
            if let Some(entry) = Entry::from_record(vault, &record_of(row)) {
                entries.push(entry);
            }
        }
    }
    // Purged keys stay in `entries` as markers; the UI list filters them out. The
    // list is still returned so the app can close a selection/editor that pointed at
    // the account when it disappeared.
    let deleted = outcome.deleted_local.clone();
    // Persist only rows an entry still represents: a row that cannot be decrypted with
    // this vault's key must never be saved as if it were ours.
    let records: Vec<totpvault_vault::v2::Record> = rows
        .iter()
        .filter(|row| entries.iter().any(|e| e.key == row.key))
        .map(record_of)
        .collect();
    // The device list rides along with the round it belongs to instead of costing a
    // second credential read and transport on the caller.
    progress.set(stage::DEVICES);
    let device_count = transport.list_devices().map(|d| d.len()).unwrap_or(0);
    Ok(SyncReport {
        entries,
        deleted,
        records,
        device_count,
        pushed: outcome.pushed,
        pulled: outcome.pulled,
        conflicts: outcome.conflicts,
    })
}

/// One sync row as the vault record it is persisted as.
fn record_of(row: &Row) -> totpvault_vault::v2::Record {
    totpvault_vault::v2::Record {
        key: row.key.clone(),
        rev: row.rev,
        hlc: (row.hlc.wall, row.hlc.ctr, row.hlc.dev.clone()),
        base_hlc: row
            .base_hlc
            .as_ref()
            .map(|h| (h.wall, h.ctr, h.dev.clone())),
        deleted_at: row.deleted_at,
        state: row.state,
        purged_at: row.purged_at,
        force: row.force,
        nonce: row.nonce.clone(),
        ct: row.ct.clone(),
        dirty: row.dirty,
        max_seen_hlc: row
            .max_seen_hlc
            .as_ref()
            .map(|h| (h.wall, h.ctr, h.dev.clone())),
    }
}

pub(super) fn local_rows(vault: &Vault, entries: &[Entry]) -> Vec<Row> {
    let mut rows = Vec::new();
    for e in entries {
        let rec = vault.records().iter().find(|r| r.key == e.key);
        // `Entry::dirty` means "not written to disk yet"; a persisted record keeps its
        // own outbox flag until a round gets it accepted, so both count as pending.
        let pending = e.dirty || rec.is_some_and(|r| r.dirty);
        let (nonce, ct) = if e.state == EntryState::Purged {
            // A permanent tombstone never carries a payload, even while its push is
            // still pending. The secret is already gone from memory.
            (String::new(), String::new())
        } else {
            match rec {
                Some(r) if !e.dirty => (r.nonce.clone(), r.ct.clone()),
                _ => {
                    let plain = e.plain.clone();
                    match vault.encrypt(
                        &plain,
                        &e.key,
                        e.rev.max(1),
                        (e.hlc.wall, e.hlc.ctr, e.hlc.dev.clone()),
                    ) {
                        Ok(r) => (r.nonce, r.ct),
                        Err(_) => (String::new(), String::new()),
                    }
                }
            }
        };
        let mut row = e.to_row();
        row.dirty = pending;
        row.nonce = nonce;
        row.ct = ct;
        rows.push(row);
    }
    rows
}
