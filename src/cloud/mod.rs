//! Cloud sync glue: D1-backed `SyncTransport`, encrypted credential storage and one
//! complete sync round. All network work is called from a background task; nothing here
//! touches Rune elements.

use std::convert::TryFrom;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aead::AeadInOut;
use base64::Engine;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use totpvault_d1::{D1Client, D1Database, D1Error};
use totpvault_sync::{
    sync_round, Cursor, Meta, Row, SyncError, SyncOptions, SyncTransport, SCHEMA_VER, STATE_ACTIVE,
    STATE_PURGED, STATE_TRASHED,
};
use totpvault_vault::v2::Vault;

use crate::model::{Credentials, Entry, EntryState};

mod credentials;
mod import;
mod round;
mod transport;

pub use credentials::{delete_credentials, load_secrets, save_credentials};
pub use import::{import_and_store, ImportError, VaultInfo};
pub use round::{sync_error_key, sync_once, SyncReport};

pub const DB_NAME: &str = "totp-vault-998";

// ---------------------------------------------------------------- progress

/// Coarse stage of one network job. Codes are stored in a single atomic, so the worker
/// publishes a stage without a lock and the UI reads it without blocking.
pub mod stage {
    pub const ACCOUNT: u8 = 1;
    pub const DATABASES: u8 = 2;
    pub const PROBE: u8 = 3;
    pub const CREATE: u8 = 4;
    pub const SCHEMA: u8 = 5;
    pub const META: u8 = 6;
    pub const PUSH: u8 = 7;
    pub const PULL: u8 = 8;
    pub const DEVICES: u8 = 9;
    pub const PURGE: u8 = 10;

    /// Short, `Debug`-free name used in the diagnostic log (never user-visible text).
    pub fn trace_name(code: u8) -> &'static str {
        match code {
            ACCOUNT => "account",
            DATABASES => "databases",
            PROBE => "probe",
            CREATE => "create",
            SCHEMA => "schema",
            META => "meta",
            PUSH => "push",
            PULL => "pull",
            DEVICES => "devices",
            PURGE => "purge",
            _ => "start",
        }
    }
}

struct ProgressInner {
    code: AtomicU8,
    index: AtomicU8,
    total: AtomicU8,
    /// `(stage, ms since start)` in the order the worker entered them. Only the worker
    /// writes it, so a finished run can explain where its time went.
    marks: Mutex<Vec<(u8, u64)>>,
    start: Instant,
}

/// A handle a background job publishes its stage on; the UI only ever reads atomics.
///
/// Cloning shares one job's progress. A default `Progress` is inert: useful for callers
/// (tests, the CLI) that have nothing to report to.
#[derive(Clone)]
pub struct Progress {
    inner: Arc<ProgressInner>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            inner: Arc::new(ProgressInner {
                code: AtomicU8::new(0),
                index: AtomicU8::new(0),
                total: AtomicU8::new(0),
                marks: Mutex::new(Vec::new()),
                start: Instant::now(),
            }),
        }
    }
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enter `code` with no counter; a repeated code is not re-stamped.
    pub fn set(&self, code: u8) {
        self.set_counted(code, 0, 0);
    }

    /// Enter `code` while reporting `index` of `total` sub-steps (e.g. the n-th database).
    pub fn set_counted(&self, code: u8, index: u8, total: u8) {
        {
            let mut marks = self.inner.marks.lock().unwrap_or_else(|e| e.into_inner());
            let ms = self.elapsed_ms();
            if marks.last().is_none_or(|(last, _)| *last != code) {
                marks.push((code, ms));
            }
        }
        self.inner.index.store(index, Ordering::Relaxed);
        self.inner.total.store(total, Ordering::Relaxed);
        self.inner.code.store(code, Ordering::Relaxed);
    }

    /// `(code, index, total)`; all zero before the first stage.
    pub fn step(&self) -> (u8, u8, u8) {
        (
            self.inner.code.load(Ordering::Relaxed),
            self.inner.index.load(Ordering::Relaxed),
            self.inner.total.load(Ordering::Relaxed),
        )
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.inner.start.elapsed().as_millis() as u64
    }

    /// `account@0ms probe@820ms create@3100ms` — the diagnostic log's view of a slow run.
    pub fn trace(&self) -> String {
        let marks = self.inner.marks.lock().unwrap_or_else(|e| e.into_inner());
        if marks.is_empty() {
            return "no stages".into();
        }
        marks
            .iter()
            .map(|(code, ms)| format!("{}@{ms}ms", stage::trace_name(*code)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn unb64(s: &str) -> Result<Vec<u8>, SyncError> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|_| SyncError::Other("bad base64".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(name: &str) -> D1Database {
        D1Database {
            id: "database-fixture".into(),
            name: name.into(),
            created_at: None,
        }
    }

    /// The database is identified by its fixed name and nothing else: an existing
    /// `totp-vault-998` is reused, a look-alike name is not, and an empty account means
    /// import creates the database once.
    #[test]
    fn the_database_is_matched_by_name_alone() {
        let ours = db(DB_NAME);
        assert_eq!(
            import::named_database(std::slice::from_ref(&ours)),
            Some(ours)
        );
        assert_eq!(import::named_database(&[]), None);
        assert_eq!(
            import::named_database(&[db("totp-vault"), db("totp-vault-9980")]),
            None,
            "a look-alike name is not this app's database"
        );
        assert_eq!(
            DB_NAME, "totp-vault-998",
            "the name is fixed for every user"
        );
    }

    fn plain(name: &str) -> totpvault_vault::v2::PlainRecord {
        totpvault_vault::v2::PlainRecord {
            name: name.into(),
            issuer: "Example".into(),
            secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        }
    }

    /// An edit persisted by this session must still reach the cloud. `Entry::dirty`
    /// is cleared once the bytes are on disk, so the round has to read the outbox flag
    /// from the record — otherwise nothing is ever pushed until the next restart.
    #[test]
    fn a_persisted_edit_still_reads_as_pending_for_the_round() {
        let dir = std::env::temp_dir().join(format!("totp-outbox-{}", crate::model::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.dat");
        let (mut vault, _key) = Vault::create(&path).unwrap();
        let key = totpvault_vault::v2::account_key(&plain("alice@example.com").secret);
        let mut record = vault
            .encrypt(&plain("alice@example.com"), &key, 2, (10, 0, "dev".into()))
            .unwrap();
        record.dirty = true;
        vault.save(vec![record.clone()]).unwrap();

        let entry = Entry::from_record(&vault, &vault.records()[0]).unwrap();
        assert!(!entry.dirty, "the entry itself is already on disk");
        let rows = round::local_rows(&vault, &[entry]);
        assert!(
            rows[0].dirty,
            "the persisted outbox flag must keep the row pending"
        );
        assert_eq!(
            rows[0].nonce, record.nonce,
            "the saved ciphertext is reused, not re-encrypted"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An iOS reinstall (or a backup restore) hands the app a new data-container UUID,
    /// so every file moves to a new absolute path while its bytes stay valid. The
    /// credential envelope must not bind to that path: otherwise the vault still opens
    /// (its AAD is its own header) and the cloud screen claims sync was never set up.
    #[test]
    fn credentials_survive_a_moved_container() {
        let dir = std::env::temp_dir().join(format!("totp-cred-move-{}", crate::model::now_ms()));
        let first = dir.join("first-container");
        std::fs::create_dir_all(&first).unwrap();
        let (vault, _key) = Vault::create(&first.join("vault.dat")).unwrap();
        let creds = Credentials {
            account_id: "account-fixture".into(),
            database_id: "database-fixture".into(),
            database_name: DB_NAME.into(),
        };
        let saved = first.join("credentials.enc");
        save_credentials(&saved, &vault, &creds, "cf-token-fixture").unwrap();

        let second = dir.join("second-container");
        std::fs::create_dir_all(&second).unwrap();
        let moved = second.join("credentials.enc");
        std::fs::copy(&saved, &moved).unwrap();

        let loaded = load_secrets(&moved, &vault).unwrap();
        assert_eq!(loaded.token, "cf-token-fixture");
        assert_eq!(loaded.credentials.database_name, DB_NAME);
        let _ = std::fs::remove_dir_all(dir);
    }
}
