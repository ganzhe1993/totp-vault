//! Cloudflare D1 REST client for TOTP Vault.
//!
//! Discipline (see `ARCHITECTURE.md`):
//! * Only ids returned by `discover_accounts` / `list_databases` may be used to
//!   build URLs. As a second line of defence every id is checked against a
//!   conservative ASCII whitelist before it is interpolated into a path.
//! * All SQL is a constant string with `?` placeholders. No caller-supplied
//!   text is ever concatenated into SQL.
//! * Neither the request body nor the `Authorization` header is ever logged.

use std::fmt;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

const BASE_URL: &str = "https://api.cloudflare.com/client/v4";
const MAX_RETRY_MS: i64 = 300_000;
const DEFAULT_BACKOFF_MS: u64 = 200;
const MAX_5XX_RETRIES: usize = 3;
const MAX_BIND_PARAMS: usize = 100;
const RECORD_COLUMNS: usize = 13;
const THIRTY_DAYS_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// A stalled handshake or a silent socket must fail the call, never hang the caller.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// Floor of the D1 bind-parameter budget divided by the columns per row.
/// Must be computed, not hard-coded: adding a column changes it automatically.
pub const fn batch_size(n_cols: usize) -> usize {
    match MAX_BIND_PARAMS.checked_div(n_cols) {
        Some(n) => n,
        None => 0,
    }
}

// ---------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------

pub const SQL_CREATE_META: &str = "CREATE TABLE IF NOT EXISTS meta (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  app_tag TEXT NOT NULL,
  vault_id TEXT NOT NULL,
  schema_ver INTEGER NOT NULL,
  kdf_salt TEXT NOT NULL,
  key_epoch INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
)";

pub const SQL_CREATE_RECORDS: &str = "CREATE TABLE IF NOT EXISTS records (
  account_key TEXT PRIMARY KEY,
  vault_id TEXT NOT NULL,
  rev INTEGER NOT NULL,
  hlc_wall INTEGER NOT NULL,
  hlc_ctr INTEGER NOT NULL,
  hlc_dev TEXT NOT NULL,
  deleted_at INTEGER NOT NULL DEFAULT 0,
  state INTEGER NOT NULL DEFAULT 0,
  purged_at INTEGER NOT NULL DEFAULT 0,
  nonce TEXT NOT NULL,
  ct TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
)";

pub const SQL_CREATE_DEVICES: &str = "CREATE TABLE IF NOT EXISTS devices (
  device_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  last_seen INTEGER NOT NULL,
  last_cursor_wall INTEGER NOT NULL DEFAULT 0,
  last_cursor_ctr INTEGER NOT NULL DEFAULT 0,
  last_cursor_dev TEXT NOT NULL DEFAULT ''
)";

pub const SQL_CREATE_INDEXES: [&str; 3] = [
    "CREATE INDEX IF NOT EXISTS idx_records_hlc ON records (hlc_wall, hlc_ctr, hlc_dev, account_key)",
    "CREATE INDEX IF NOT EXISTS idx_records_trash ON records (state, deleted_at)",
    "CREATE INDEX IF NOT EXISTS idx_records_state ON records (state, purged_at)",
];

// There is deliberately no in-place migration: a database created by an older
// schema is rejected, and the operator recreates it. `ensure_schema` only creates
// the tables and indexes for a fresh database.

// ---------------------------------------------------------------------------
// Statements
// ---------------------------------------------------------------------------

/// Conditional upsert. The comparison **must** be `>=`: an idempotent retry
/// resends the exact same HLC, and a strict `>` would reject it and manufacture
/// phantom conflict copies.
pub const SQL_PUSH_ROWS: &str = "INSERT INTO records
  (account_key, vault_id, rev, hlc_wall, hlc_ctr, hlc_dev, deleted_at, state, purged_at, nonce, ct, created_at, updated_at)
VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)
ON CONFLICT(account_key) DO UPDATE SET
  rev = excluded.rev, hlc_wall = excluded.hlc_wall, hlc_ctr = excluded.hlc_ctr,
  hlc_dev = excluded.hlc_dev, deleted_at = excluded.deleted_at,
  state = excluded.state, purged_at = excluded.purged_at,
  nonce = excluded.nonce, ct = excluded.ct, updated_at = excluded.updated_at
WHERE (excluded.hlc_wall, excluded.hlc_ctr, excluded.hlc_dev)
   >= (records.hlc_wall, records.hlc_ctr, records.hlc_dev)
RETURNING account_key";

/// Composite-cursor read. Tombstones are intentionally NOT filtered out
///. `>` here is the cursor comparison, unrelated to the
/// `>=` rule above.
///
/// There is no `vault_id` predicate: the database name is the identity of the
/// deployment, and every install that holds the token must see every row. Records
/// are encrypted with the app-wide key, so a fresh install can read them directly.
pub const SQL_PULL: &str = "SELECT account_key, rev, hlc_wall, hlc_ctr, hlc_dev, deleted_at, state, purged_at, nonce, ct, updated_at
FROM records
WHERE (hlc_wall, hlc_ctr, hlc_dev, account_key) > (?,?,?,?)
ORDER BY hlc_wall, hlc_ctr, hlc_dev, account_key
LIMIT ?";

pub const SQL_GET_META: &str = "SELECT * FROM meta WHERE id=1";

pub const SQL_PUT_META: &str = "INSERT OR REPLACE INTO meta
  (id, app_tag, vault_id, schema_ver, kdf_salt, key_epoch, created_at, updated_at)
VALUES (?,?,?,?,?,?,?,?)";

pub const SQL_PUT_DEVICE: &str = "INSERT INTO devices
  (device_id, name, last_seen, last_cursor_wall, last_cursor_ctr, last_cursor_dev)
VALUES (?,?,?,?,?,?)
ON CONFLICT(device_id) DO UPDATE SET
  name = excluded.name,
  last_seen = excluded.last_seen,
  last_cursor_wall = excluded.last_cursor_wall,
  last_cursor_ctr = excluded.last_cursor_ctr,
  last_cursor_dev = excluded.last_cursor_dev";

pub const SQL_LIST_DEVICES: &str =
    "SELECT device_id FROM devices WHERE last_seen >= ? ORDER BY last_seen DESC";

/// Clear the payload of expired tombstoned rows and mark them permanently deleted.
/// The tombstone row itself stays forever: it is the only thing that can suppress a
/// stale device or an old backup that still carries the key.
pub const SQL_PURGE_EXPIRED: &str = "UPDATE records SET
  nonce = '', ct = '',
  state = 2,
  purged_at = CASE WHEN purged_at > 0 THEN purged_at ELSE deleted_at + ? END
WHERE state <> 0 AND deleted_at > 0 AND deleted_at < ?
  AND (state <> 2 OR nonce <> '' OR ct <> '')";

const META_FIELDS: [&str; 8] = [
    "id",
    "app_tag",
    "vault_id",
    "schema_ver",
    "kdf_salt",
    "key_epoch",
    "created_at",
    "updated_at",
];

const RECORD_FIELDS: [&str; RECORD_COLUMNS] = [
    "account_key",
    "vault_id",
    "rev",
    "hlc_wall",
    "hlc_ctr",
    "hlc_dev",
    "deleted_at",
    "state",
    "purged_at",
    "nonce",
    "ct",
    "created_at",
    "updated_at",
];

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum D1Error {
    #[error("authentication failed: token is invalid or expired")]
    Auth,
    #[error("forbidden: token lacks the required permission")]
    Forbidden,
    #[error("not found: account or database does not exist")]
    NotFound,
    #[error("rate limited: retry after {retry_ms} ms")]
    RateLimited { retry_ms: i64 },
    #[error("server error: HTTP {0}")]
    Server(u16),
    #[error("schema mismatch: {0}")]
    Schema(String),
    #[error("vault mismatch: {0}")]
    VaultMismatch(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("bad response: {0}")]
    BadResponse(String),
    #[error("quota exceeded: writing is paused")]
    Quota,
}

/// Map an HTTP status to a typed error. A `None` means the response may still
/// be usable and should be parsed as a Cloudflare envelope.
pub fn classify(status: u16, headers: &[(String, String)]) -> Option<D1Error> {
    match status {
        401 => Some(D1Error::Auth),
        403 => Some(D1Error::Forbidden),
        404 => Some(D1Error::NotFound),
        429 => Some(D1Error::RateLimited {
            retry_ms: retry_ms(headers),
        }),
        500..=599 => Some(D1Error::Server(status)),
        _ => None,
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Cloudflare sends `retry-after` (seconds) and `ratelimit*` headers. We accept
/// both `retry-after` and `ratelimit` as a numeric number of seconds and clamp
/// to the documented 5-minute global limit.
fn retry_ms(headers: &[(String, String)]) -> i64 {
    for name in ["retry-after", "ratelimit"] {
        if let Some(value) = header(headers, name) {
            if let Ok(seconds) = value.trim().parse::<i64>() {
                if seconds >= 0 {
                    return seconds.saturating_mul(1000).min(MAX_RETRY_MS);
                }
            }
        }
    }
    0
}

// ---------------------------------------------------------------------------
// HTTP abstraction (so tests never touch the network)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

pub trait Http: Send + Sync {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, D1Error>;
}

struct UreqHttp;

/// One process-wide agent: it keeps connections (and TLS sessions) alive between the
/// dozen calls a sync makes, instead of a fresh handshake per request.
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(build_agent)
}

fn build_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .timeout_write(READ_TIMEOUT)
        .build()
}

/// Whether a transport failure is one a fresh connection can fix: the socket handed
/// back by the pool was already gone when the request was written to it, so nothing
/// reached Cloudflare. A dead link, a DNS failure or a connect timeout is not worth a
/// second ten-second wait, so those are reported as they are.
fn connection_was_dead(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    [
        "not connected", // ENOTCONN: the peer closed a kept-alive socket
        "broken pipe",   // EPIPE: the same, seen while writing
        "connection reset",
        "connection aborted",
        "unexpected eof", // closed between the request and the response head
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn send(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<HttpResponse, D1Error> {
    let mut request = agent.request(method, url);
    for &(name, value) in headers {
        request = request.set(name, value);
    }
    let result = match body {
        Some(payload) => request.send_string(payload),
        None => request.call(),
    };
    match result {
        Ok(response) => read_response(response),
        Err(ureq::Error::Status(_, response)) => read_response(response),
        Err(error) => Err(D1Error::Network(error.to_string())),
    }
}

impl Http for UreqHttp {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, D1Error> {
        match send(agent(), method, url, headers, body) {
            // A kept-alive connection can be closed by the edge while it sits idle, and
            // ureq's own recycled-connection retry never covers this client: it only
            // reconnects idempotent methods with an empty body, while every D1 call is a
            // POST carrying a JSON payload. Resending costs nothing here — a query is a
            // read and a push is an HLC `>=` upsert. The retry must use a throwaway agent:
            // the shared pool would hand out another socket that is just as likely dead.
            Err(D1Error::Network(detail)) if connection_was_dead(&detail) => {
                send(&build_agent(), method, url, headers, body)
            }
            other => other,
        }
    }
}

fn read_response(response: ureq::Response) -> Result<HttpResponse, D1Error> {
    let status = response.status();
    let mut headers = Vec::new();
    for name in response.headers_names() {
        for value in response.all(&name) {
            headers.push((name.clone(), value.to_owned()));
        }
    }
    let body = response
        .into_string()
        .map_err(|error| D1Error::Network(error.to_string()))?;
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

// ---------------------------------------------------------------------------
// Cloudflare envelope
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ApiError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    success: bool,
    result: Option<T>,
    #[serde(default)]
    errors: Vec<ApiError>,
}

#[derive(Debug, Deserialize)]
struct QueryResult {
    #[serde(default)]
    results: Vec<Value>,
}

fn parse_envelope<T: DeserializeOwned>(body: &str) -> Result<T, D1Error> {
    let envelope: Envelope<T> = serde_json::from_str(body)
        .map_err(|error| D1Error::BadResponse(format!("invalid JSON response: {error}")))?;
    for error in &envelope.errors {
        if error.message.to_ascii_lowercase().contains("quota") {
            return Err(D1Error::Quota);
        }
    }
    if !envelope.success {
        let message = envelope
            .errors
            .first()
            .map(|e| e.message.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "API error code {}",
                    envelope.errors.first().map_or(0, |e| e.code)
                )
            });
        return Err(D1Error::BadResponse(message));
    }
    envelope
        .result
        .ok_or_else(|| D1Error::BadResponse("response has no result field".to_owned()))
}

fn fetch<T: DeserializeOwned>(
    token: &str,
    http: &dyn Http,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<T, D1Error> {
    let url = format!("{BASE_URL}{path}");
    let auth = Zeroizing::new(format!("Bearer {token}"));
    let headers = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
    ];
    let response = http.request(method, &url, &headers, body)?;
    if let Some(error) = classify(response.status, &response.headers) {
        return Err(error);
    }
    parse_envelope(&response.body)
}

/// Only ids shaped like Cloudflare identifiers may reach a URL path.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn unsafe_id_error() -> D1Error {
    D1Error::BadResponse("refusing to build a URL from an unvalidated id".to_owned())
}

// ---------------------------------------------------------------------------
// Account / database discovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct D1Database {
    /// Cloudflare returns this as `uuid` on some endpoints and `id` on others.
    #[serde(default, alias = "uuid")]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// `GET /accounts`. The returned ids are the whitelist source for all later
/// calls; never let a user-supplied id bypass this function.
pub fn discover_accounts(token: &str) -> Result<Vec<Account>, D1Error> {
    fetch::<Vec<Account>>(token, &UreqHttp, "GET", "/accounts", None)
}

pub fn list_databases(token: &str, account_id: &str) -> Result<Vec<D1Database>, D1Error> {
    if !is_safe_id(account_id) {
        return Err(unsafe_id_error());
    }
    let path = format!("/accounts/{account_id}/d1/database");
    fetch(token, &UreqHttp, "GET", &path, None)
}

pub fn create_database(token: &str, account_id: &str, name: &str) -> Result<D1Database, D1Error> {
    if !is_safe_id(account_id) {
        return Err(unsafe_id_error());
    }
    let path = format!("/accounts/{account_id}/d1/database");
    let body = json!({ "name": name }).to_string();
    fetch(token, &UreqHttp, "POST", &path, Some(&body))
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

pub struct D1Client {
    token: Zeroizing<String>,
    account_id: String,
    database_id: String,
    http: Box<dyn Http>,
    backoff_base_ms: u64,
}

impl fmt::Debug for D1Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Deliberately redact every credential-bearing field.
        f.debug_struct("D1Client")
            .field("token", &"<redacted>")
            .field("account_id", &"<redacted>")
            .field("database_id", &"<redacted>")
            .finish()
    }
}

impl D1Client {
    /// `account_id` / `database_id` must come from `discover_accounts` /
    /// `list_databases`, not from raw user input.
    pub fn new(token: String, account_id: String, database_id: String) -> Self {
        Self {
            token: Zeroizing::new(token),
            account_id,
            database_id,
            http: Box::new(UreqHttp),
            backoff_base_ms: DEFAULT_BACKOFF_MS,
        }
    }

    /// Inject a transport (used by tests; production uses `ureq`).
    pub fn with_http(
        token: String,
        account_id: String,
        database_id: String,
        http: Box<dyn Http>,
    ) -> Self {
        Self {
            http,
            ..Self::new(token, account_id, database_id)
        }
    }

    /// Shorten the exponential backoff. Intended for tests only.
    pub fn with_backoff_base(mut self, milliseconds: u64) -> Self {
        self.backoff_base_ms = milliseconds;
        self
    }

    fn validate_ids(&self) -> Result<(), D1Error> {
        if !is_safe_id(&self.account_id) || !is_safe_id(&self.database_id) {
            return Err(unsafe_id_error());
        }
        Ok(())
    }

    /// POST a single parameterized statement. Retries 5xx up to three times
    /// with exponential backoff; 429 is a hard account-level block and is
    /// never retried.
    pub fn sql(&self, statement: &str, params: &[Value]) -> Result<Vec<Value>, D1Error> {
        self.validate_ids()?;
        let url = format!(
            "{}/accounts/{}/d1/database/{}/query",
            BASE_URL, self.account_id, self.database_id
        );
        let body = json!({ "sql": statement, "params": params }).to_string();
        let auth = Zeroizing::new(format!("Bearer {}", self.token.as_str()));
        let headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
        ];

        let mut attempt = 0usize;
        loop {
            let response = self.http.request("POST", &url, &headers, Some(&body))?;
            match classify(response.status, &response.headers) {
                Some(D1Error::Server(_)) if attempt < MAX_5XX_RETRIES => {
                    attempt += 1;
                    let delay = self.backoff_base_ms.saturating_mul(1u64 << (attempt - 1));
                    thread::sleep(Duration::from_millis(delay));
                }
                Some(error) => return Err(error),
                None => {
                    let results: Vec<QueryResult> = parse_envelope(&response.body)?;
                    return Ok(results
                        .into_iter()
                        .flat_map(|query| query.results)
                        .collect());
                }
            }
        }
    }

    pub fn ensure_schema(&self) -> Result<(), D1Error> {
        self.sql(SQL_CREATE_META, &[])?;
        self.sql(SQL_CREATE_RECORDS, &[])?;
        for index in SQL_CREATE_INDEXES {
            self.sql(index, &[])?;
        }
        self.sql(SQL_CREATE_DEVICES, &[])?;
        Ok(())
    }

    /// Read-only probe: `Some` when the database already holds this app's `meta` row.
    ///
    /// Import walks every database in the account, so probing must never write: a
    /// missing table simply means "not ours yet". One request per database instead of
    /// the six a `ensure_schema` + `meta` pair costs.
    pub fn probe_meta(&self) -> Result<Option<Value>, D1Error> {
        match self.sql(SQL_GET_META, &[]) {
            Ok(rows) => Ok(rows.into_iter().next()),
            Err(D1Error::BadResponse(message))
                if message.to_ascii_lowercase().contains("no such table") =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub fn meta(&self) -> Result<Option<Value>, D1Error> {
        Ok(self.sql(SQL_GET_META, &[])?.into_iter().next())
    }

    pub fn put_meta(&self, meta: &Value) -> Result<(), D1Error> {
        let mut params = Vec::with_capacity(META_FIELDS.len());
        for field in META_FIELDS {
            let value = meta
                .get(field)
                .ok_or_else(|| D1Error::Schema(format!("meta is missing field: {field}")))?;
            params.push(value.clone());
        }
        self.sql(SQL_PUT_META, &params)?;
        Ok(())
    }

    /// Batched conditional upsert. Every row is its own statement: the upsert binds one
    /// `VALUES` row, so sending a whole chunk's parameters in a single call would make
    /// D1 reject the request for a parameter-count mismatch. Returns the account keys
    /// the cloud actually accepted.
    pub fn push_rows(&self, rows: &[Value]) -> Result<Vec<String>, D1Error> {
        let mut accepted = Vec::new();
        for row in rows {
            let mut params = Vec::with_capacity(RECORD_COLUMNS);
            for field in RECORD_FIELDS {
                let value = row
                    .get(field)
                    .ok_or_else(|| D1Error::Schema(format!("record is missing field: {field}")))?;
                params.push(value.clone());
            }
            for returned in self.sql(SQL_PUSH_ROWS, &params)? {
                if let Some(key) = returned.get("account_key").and_then(Value::as_str) {
                    accepted.push(key.to_owned());
                }
            }
        }
        Ok(accepted)
    }

    /// Composite-cursor read. `after` is `(hlc_wall, hlc_ctr, hlc_dev, account_key)`.
    pub fn pull(
        &self,
        after: (i64, u32, String, String),
        limit: usize,
    ) -> Result<Vec<Value>, D1Error> {
        let (wall, counter, device, key) = after;
        self.sql(
            SQL_PULL,
            &[
                json!(wall),
                json!(counter),
                json!(device),
                json!(key),
                json!(limit),
            ],
        )
    }

    /// Upsert the per-device sync cursor. The fourth tuple element (account key) is
    /// not stored: `devices` only tracks `(wall, ctr, dev)`.
    pub fn put_device(
        &self,
        device_id: &str,
        name: &str,
        last_seen: i64,
        cursor: (i64, u32, String, String),
    ) -> Result<(), D1Error> {
        let (wall, counter, device, _key) = cursor;
        self.sql(
            SQL_PUT_DEVICE,
            &[
                json!(device_id),
                json!(name),
                json!(last_seen),
                json!(wall),
                json!(counter),
                json!(device),
            ],
        )?;
        Ok(())
    }

    pub fn list_devices(&self) -> Result<Vec<String>, D1Error> {
        let cutoff = now_ms().saturating_sub(THIRTY_DAYS_MS);
        let rows = self.sql(SQL_LIST_DEVICES, &[json!(cutoff)])?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                row.get("device_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect())
    }

    /// Clear the payload of expired tombstones; tombstone rows are permanent.
    pub fn purge_expired(&self, before_ms: i64, ttl_ms: i64) -> Result<(), D1Error> {
        self.sql(SQL_PURGE_EXPIRED, &[json!(ttl_ms), json!(before_ms)])?;
        Ok(())
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
