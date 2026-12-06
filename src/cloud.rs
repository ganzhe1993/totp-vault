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

/// Name of the D1 database this app uses, fixed for every user. It is matched by name
/// alone: a token is the only input the user gives, so the name is the one thing the app
/// and the account can agree on. An existing database under this name is reused, never
/// duplicated.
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

pub fn d1_error(e: D1Error) -> SyncError {
    match e {
        D1Error::Auth | D1Error::Forbidden => SyncError::Auth,
        D1Error::NotFound => SyncError::NotFound,
        D1Error::RateLimited { retry_ms } => SyncError::RateLimited { retry_ms },
        D1Error::Server(_) => SyncError::Server,
        D1Error::Quota => SyncError::Quota,
        other => SyncError::Other(other.to_string()),
    }
}

pub struct D1Transport {
    pub client: D1Client,
    pub vault_id: String,
    progress: Progress,
}

impl D1Transport {
    pub fn new(c: &Credentials, token: &str) -> Self {
        Self {
            client: D1Client::new(
                token.to_string(),
                c.account_id.clone(),
                c.database_id.clone(),
            ),
            vault_id: String::new(),
            progress: Progress::default(),
        }
    }

    /// Publish a stage before every round trip, so the UI can name what is in flight.
    pub fn with_progress(mut self, progress: Progress) -> Self {
        self.progress = progress;
        self
    }
}

fn meta_to_value(m: &Meta) -> Value {
    json!({
        "id": 1,
        "app_tag": m.app_tag,
        "vault_id": m.vault_id,
        "schema_ver": m.schema_ver,
        "kdf_salt": m.kdf_salt,
        "key_epoch": m.key_epoch,
        "created_at": m.created_at,
        "updated_at": m.updated_at,
    })
}

fn value_to_meta(v: &Value) -> Result<Meta, SyncError> {
    Ok(Meta {
        app_tag: str_field(v, "app_tag")?.into(),
        vault_id: str_field(v, "vault_id")?.into(),
        schema_ver: num_field(v, "schema_ver")? as u32,
        kdf_salt: str_field(v, "kdf_salt")?.into(),
        key_epoch: num_field(v, "key_epoch")? as u32,
        created_at: num_field(v, "created_at")?,
        updated_at: num_field(v, "updated_at")?,
    })
}

fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, SyncError> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| SyncError::Schema { detail: key.into() })
}

fn num_field(v: &Value, key: &str) -> Result<i64, SyncError> {
    v.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| SyncError::Schema { detail: key.into() })
}

fn row_to_value(r: &Row, vault_id: &str) -> Value {
    let state = r.state;
    json!({
        "account_key": r.key,
        "vault_id": vault_id,
        "rev": r.rev,
        "hlc_wall": r.hlc.wall,
        "hlc_ctr": r.hlc.ctr,
        "hlc_dev": r.hlc.dev,
        "deleted_at": r.deleted_at,
        "state": state,
        "purged_at": r.purged_at,
        "nonce": r.nonce,
        "ct": r.ct,
        "created_at": r.hlc.wall,
        "updated_at": r.hlc.wall,
    })
}

fn value_to_row(v: &Value) -> Result<Row, SyncError> {
    let state = u8::try_from(num_field(v, "state")?).map_err(|_| SyncError::Schema {
        detail: "state".into(),
    })?;
    let row = Row {
        key: str_field(v, "account_key")?.into(),
        rev: num_field(v, "rev")? as u32,
        hlc: totpvault_sync::Hlc {
            wall: num_field(v, "hlc_wall")?,
            ctr: num_field(v, "hlc_ctr")? as u32,
            dev: str_field(v, "hlc_dev")?.into(),
        },
        base_hlc: None,
        deleted_at: num_field(v, "deleted_at")?,
        state,
        purged_at: num_field(v, "purged_at")?,
        nonce: str_field(v, "nonce")?.into(),
        ct: str_field(v, "ct")?.into(),
        dirty: false,
        max_seen_hlc: None,
        force: false,
    };
    if !row.has_valid_state() {
        return Err(SyncError::Schema {
            detail: "state".into(),
        });
    }
    Ok(row)
}

impl SyncTransport for D1Transport {
    fn ensure_schema(&self) -> Result<(), SyncError> {
        self.progress.set(stage::SCHEMA);
        self.client.ensure_schema().map_err(d1_error)
    }

    fn meta(&self) -> Result<Option<Meta>, SyncError> {
        self.progress.set(stage::META);
        self.client
            .meta()
            .map_err(d1_error)?
            .as_ref()
            .map(value_to_meta)
            .transpose()
    }

    fn put_meta(&self, m: &Meta) -> Result<(), SyncError> {
        self.progress.set(stage::META);
        self.client.put_meta(&meta_to_value(m)).map_err(d1_error)
    }

    fn push(&self, rows: &[Row]) -> Result<Vec<String>, SyncError> {
        self.progress.set(stage::PUSH);
        let values: Vec<Value> = rows
            .iter()
            .map(|r| row_to_value(r, &self.vault_id))
            .collect();
        self.client.push_rows(&values).map_err(d1_error)
    }

    fn pull(&self, after: Cursor, limit: usize) -> Result<Vec<Row>, SyncError> {
        self.progress.set(stage::PULL);
        self.client
            .pull((after.wall, after.ctr, after.dev, after.key), limit)
            .map_err(d1_error)?
            .iter()
            .map(value_to_row)
            .collect()
    }

    fn put_device(
        &self,
        device_id: &str,
        name: &str,
        last_seen: i64,
        cursor: &Cursor,
    ) -> Result<(), SyncError> {
        self.progress.set(stage::DEVICES);
        self.client
            .put_device(
                device_id,
                name,
                last_seen,
                (
                    cursor.wall,
                    cursor.ctr,
                    cursor.dev.clone(),
                    cursor.key.clone(),
                ),
            )
            .map_err(d1_error)
    }

    fn list_devices(&self) -> Result<Vec<String>, SyncError> {
        self.progress.set(stage::DEVICES);
        self.client.list_devices().map_err(d1_error)
    }

    fn purge_expired(&self, before_ms: i64, ttl_ms: i64) -> Result<(), SyncError> {
        self.progress.set(stage::PURGE);
        self.client
            .purge_expired(before_ms, ttl_ms)
            .map_err(d1_error)
    }
}

// ---------------------------------------------------------------- credential store

#[derive(Serialize, Deserialize)]
struct CredFile {
    nonce: String,
    ct: String,
}

fn cred_key(vault: &Vault) -> Result<Zeroizing<[u8; 32]>, String> {
    let key = vault.vault_key().map_err(|e| e.to_string())?;
    let hk = Hkdf::<Sha256>::new(Some(b"totpvault-v4/credentials"), &key[..]);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(b"cloud-credential-v1", &mut out[..])
        .map_err(|_| "hkdf".to_string())?;
    Ok(out)
}

/// AAD for the credential envelope. Deliberately **not** the absolute file path:
/// iOS gives an app a new data-container UUID after a reinstall or a backup restore,
/// so the files move while their contents stay valid. A path-bound AAD made the
/// moved `credentials.enc` undecryptable while `vault.dat` (whose AAD is its own
/// header) still opened — the vault looked intact and the cloud screen claimed sync
/// had never been set up. The vault id binds the file to one vault, and the key is
/// already derived from that vault's key.
fn credentials_aad(vault: &Vault) -> Vec<u8> {
    let mut aad = b"totpvault-v4/cloud-credentials/".to_vec();
    aad.extend_from_slice(vault.vault_id().as_bytes());
    aad
}

pub fn save_credentials(
    path: &Path,
    vault: &Vault,
    creds: &Credentials,
    token: &str,
) -> Result<(), String> {
    let plain = serde_json::to_vec(&json!({
        "account_id": creds.account_id,
        "database_id": creds.database_id,
        "database_name": creds.database_name,
        "token": token,
    }))
    .map_err(|e| e.to_string())?;
    let key = cred_key(vault)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| "cipher".to_string())?;
    let mut nonce_bytes = [0u8; 24];
    rand::Rng::fill_bytes(&mut rand::rng(), &mut nonce_bytes);
    let nonce = XNonce::try_from(&nonce_bytes[..]).map_err(|_| "nonce".to_string())?;
    let mut body = plain;
    cipher
        .encrypt_in_place(&nonce, &credentials_aad(vault), &mut body)
        .map_err(|_| "encrypt".to_string())?;
    let out = CredFile {
        nonce: b64(&nonce_bytes),
        ct: b64(&body),
    };
    let bytes = serde_json::to_vec(&out).map_err(|e| e.to_string())?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    fs::write(path, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub struct StoredSecrets {
    pub credentials: Credentials,
    pub token: String,
}

pub fn load_secrets(path: &Path, vault: &Vault) -> Result<StoredSecrets, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let file: CredFile = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let key = cred_key(vault)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| "cipher".to_string())?;
    let nonce_bytes = unb64(&file.nonce).map_err(|e| e.to_string())?;
    let nonce = XNonce::try_from(nonce_bytes.as_slice()).map_err(|_| "nonce".to_string())?;
    let mut body = unb64(&file.ct).map_err(|e| e.to_string())?;
    cipher
        .decrypt_in_place(&nonce, &credentials_aad(vault), &mut body)
        .map_err(|_| "authentication".to_string())?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    body.zeroize();
    Ok(StoredSecrets {
        credentials: Credentials {
            account_id: str_field(&v, "account_id")
                .map_err(|e| e.to_string())?
                .into(),
            database_id: str_field(&v, "database_id")
                .map_err(|e| e.to_string())?
                .into(),
            database_name: str_field(&v, "database_name")
                .map_err(|e| e.to_string())?
                .into(),
        },
        token: str_field(&v, "token").map_err(|e| e.to_string())?.into(),
    })
}

pub fn delete_credentials(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Import failure with a stable UI key plus the original Cloudflare detail.
/// The detail is shown in the UI and written to the diagnostic log; the token
/// itself is never included.
#[derive(Clone, Debug)]
pub struct ImportError {
    pub key: &'static str,
    pub detail: String,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.key, self.detail)
    }
}

impl ImportError {
    fn d1(stage: &str, e: &D1Error) -> Self {
        Self {
            key: error_key(e),
            detail: format!("{stage}: {e}"),
        }
    }
}

/// What a fresh import needs from the local vault. Plain strings only: the vault key
/// itself never leaves `Vault`.
#[derive(Clone, Debug)]
pub struct VaultInfo {
    pub vault_id: String,
    pub kdf_salt: String,
    pub key_epoch: u32,
}

/// Import: one token in, the account and the fixed-name database out. Only strings cross
/// the thread boundary; no token is ever logged or echoed.
///
/// The database is found by name alone — the token is the user's only input, and the name
/// is fixed, so a matching database is reused as-is instead of creating a duplicate.
pub fn import_credentials(
    token: &str,
    info: &VaultInfo,
    progress: &Progress,
) -> Result<(Credentials, String), ImportError> {
    if token.trim().is_empty() {
        return Err(ImportError {
            key: "cloud.invalid_token",
            detail: "empty token".into(),
        });
    }
    progress.set(stage::ACCOUNT);
    let accounts =
        totpvault_d1::discover_accounts(token).map_err(|e| ImportError::d1("GET /accounts", &e))?;
    let account = accounts.first().ok_or_else(|| ImportError {
        key: "cloud.invalid_token",
        detail: "token has no Cloudflare accounts".into(),
    })?;
    progress.set(stage::DATABASES);
    let dbs = totpvault_d1::list_databases(token, &account.id)
        .map_err(|e| ImportError::d1("GET /accounts/{id}/d1/database", &e))?;

    let database = match named_database(&dbs) {
        Some(db) => db,
        None => {
            progress.set(stage::CREATE);
            totpvault_d1::create_database(token, &account.id, DB_NAME)
                .map_err(|e| ImportError::d1("POST /accounts/{id}/d1/database", &e))?
        }
    };
    // Stamping runs for both paths: a database left by an earlier install of the app has
    // the same name, so it is this app's database and is re-stamped for this vault rather
    // than replaced by a second one.
    claim_database(&client_from(&database, token, &account.id), info, progress)?;
    Ok((
        Credentials {
            account_id: account.id.clone(),
            database_id: database.id.clone(),
            database_name: database.name.clone(),
        },
        token.to_string(),
    ))
}

/// The database this app owns, chosen by name alone. Cloudflare requires names to be
/// unique per account, and the name is fixed, so an existing database under `DB_NAME` is
/// this app's and must be reused — never duplicated with a second create.
fn named_database(dbs: &[D1Database]) -> Option<D1Database> {
    dbs.iter().find(|db| db.name == DB_NAME).cloned()
}

/// Stamp a database as this app's: schema first, then `meta` only when the database
/// has no meta row yet. An existing meta is left untouched — records are encrypted
/// with the app-wide key, so every install can read every row and there is nothing to
/// re-bind. Overwriting it used to cut the database off from the data it held.
fn claim_database(
    client: &D1Client,
    info: &VaultInfo,
    progress: &Progress,
) -> Result<(), ImportError> {
    progress.set(stage::SCHEMA);
    client
        .ensure_schema()
        .map_err(|e| ImportError::d1("ensure_schema", &e))?;
    progress.set(stage::META);
    if client
        .meta()
        .map_err(|e| ImportError::d1("GET meta", &e))?
        .is_some()
    {
        return Ok(());
    }
    let meta = Meta {
        app_tag: "totp-vault/4".into(),
        vault_id: info.vault_id.clone(),
        schema_ver: SCHEMA_VER,
        kdf_salt: info.kdf_salt.clone(),
        key_epoch: info.key_epoch,
        created_at: crate::model::now_ms(),
        updated_at: crate::model::now_ms(),
    };
    client
        .put_meta(&meta_to_value(&meta))
        .map_err(|e| ImportError::d1("PUT meta", &e))
}

/// Import and store the credentials file in one background step: the encrypted write is
/// file IO, so it belongs on the worker, not in `poll`.
pub fn import_and_store(
    token: &str,
    info: &VaultInfo,
    vault: &Vault,
    credential_path: &Path,
    progress: &Progress,
) -> Result<Credentials, ImportError> {
    let started = Instant::now();
    let result = import_credentials(token, info, progress).and_then(|(creds, tok)| {
        save_credentials(credential_path, vault, &creds, &tok).map_err(|detail| ImportError {
            key: "cloud.error",
            detail: format!("save credentials: {detail}"),
        })?;
        Ok(creds)
    });
    let elapsed = started.elapsed().as_millis();
    match &result {
        Ok(creds) => crate::diag::info(
            "cloud/import",
            &format!(
                "ok in {elapsed}ms db={} stages: {}",
                creds.database_name,
                progress.trace()
            ),
        ),
        Err(error) => crate::diag::error(
            "cloud/import",
            &format!(
                "failed in {elapsed}ms: {} — stages: {}",
                crate::diag::redact(&error.detail, &[token]),
                progress.trace()
            ),
        ),
    }
    result
}

fn client_from(db: &D1Database, token: &str, account_id: &str) -> D1Client {
    D1Client::new(token.to_string(), account_id.to_string(), db.id.clone())
}

fn error_key(e: &D1Error) -> &'static str {
    match e {
        D1Error::Auth | D1Error::Forbidden => "cloud.invalid_token",
        D1Error::NotFound => "cloud.no_db",
        D1Error::RateLimited { .. } => "cloud.rate_limited",
        D1Error::Quota => "cloud.quota",
        D1Error::Server(_) => "cloud.server",
        D1Error::Network(_) => "cloud.offline",
        D1Error::Schema(_) | D1Error::BadResponse(_) | D1Error::VaultMismatch(_) => "cloud.error",
    }
}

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

fn local_rows(vault: &Vault, entries: &[Entry]) -> Vec<Row> {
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
        assert_eq!(named_database(std::slice::from_ref(&ours)), Some(ours));
        assert_eq!(named_database(&[]), None);
        assert_eq!(
            named_database(&[db("totp-vault"), db("totp-vault-9980")]),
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
        let rows = local_rows(&vault, &[entry]);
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
