use super::*;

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

pub(super) fn meta_to_value(m: &Meta) -> Value {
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

pub(super) fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, SyncError> {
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
