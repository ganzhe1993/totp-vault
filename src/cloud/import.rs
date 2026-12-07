use super::*;
use super::transport::meta_to_value;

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
pub(super) fn named_database(dbs: &[D1Database]) -> Option<D1Database> {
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
