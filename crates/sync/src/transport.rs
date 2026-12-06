use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::error::SyncError;
use crate::model::{Cursor, Meta, Row};

/// 同步传输层：crates/sync 与 crates/d1 之间唯一的接口。
///
/// 所有方法接收 `&self`：真实实现用连接池/异步通道 internally 同步化，
/// 测试用的 [`FakeTransport`] 用 `Mutex` + `AtomicUsize`。
pub trait SyncTransport {
    fn ensure_schema(&self) -> Result<(), SyncError>;
    fn meta(&self) -> Result<Option<Meta>, SyncError>;
    fn put_meta(&self, m: &Meta) -> Result<(), SyncError>;
    /// 按 §6.5 的条件写 `>=` 推送；返回**云端接受**的 key 集合。
    fn push(&self, rows: &[Row]) -> Result<Vec<String>, SyncError>;
    /// 从复合游标之后按 `(wall, ctr, dev, key)` 升序翻页，**含墓碑**。
    fn pull(&self, after: Cursor, limit: usize) -> Result<Vec<Row>, SyncError>;
    fn put_device(
        &self,
        device_id: &str,
        name: &str,
        last_seen: i64,
        cursor: &Cursor,
    ) -> Result<(), SyncError>;
    fn list_devices(&self) -> Result<Vec<String>, SyncError>;
    fn purge_expired(&self, before_ms: i64, ttl_ms: i64) -> Result<(), SyncError>;
}

/// 内存传输层 + 故障注入，用于 headless 测试。
#[derive(Debug, Default)]
pub struct FakeTransport {
    rows: Mutex<BTreeMap<String, Row>>,
    meta: Mutex<Option<Meta>>,
    devices: Mutex<Vec<String>>,
    ops: AtomicUsize,

    /// 第 N 次操作（1-indexed）返回 Offline，之后恢复正常。
    pub fail_after: Option<usize>,
    pub fail_auth: bool,
    pub fail_rate: Option<i64>,
    pub fail_server: bool,
    /// pull 时假装这些 key 还不可见（旧副本 / 游标空洞），可中途清空。
    pub stale_skip: Vec<String>,
    /// 每次 push 只接受前 N 行；0 = 不限制。
    pub partial_push: usize,
}

impl FakeTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// 用给定的云端行构造 transport（测试里的「远端状态」）。
    pub fn remote_rows(rows: Vec<Row>) -> Self {
        let mut transport = Self::new();
        transport.insert_rows(rows);
        transport
    }

    pub fn insert_row(&mut self, row: Row) {
        self.rows.lock().unwrap().insert(row.key.clone(), row);
    }

    pub fn insert_rows(&mut self, rows: Vec<Row>) {
        for row in rows {
            self.insert_row(row);
        }
    }

    /// 直接替换远端行（例如把云端换成旧版本，测回滚攻击）。
    pub fn replace_row(&mut self, row: Row) {
        self.insert_row(row);
    }

    pub fn remove_row(&mut self, key: &str) {
        self.rows.lock().unwrap().remove(key);
    }

    pub fn remote_row(&self, key: &str) -> Option<Row> {
        self.rows.lock().unwrap().get(key).cloned()
    }

    pub fn remote_row_count(&self) -> usize {
        self.rows.lock().unwrap().len()
    }

    pub fn set_meta(&mut self, meta: Meta) {
        *self.meta.lock().unwrap() = Some(meta);
    }

    pub fn remote_meta(&self) -> Option<Meta> {
        self.meta.lock().unwrap().clone()
    }

    pub fn clear_stale_skip(&mut self) {
        self.stale_skip.clear();
    }

    /// 已执行的操作数（每次 trait 方法调用 +1，包括失败的那次）。
    pub fn ops(&self) -> usize {
        self.ops.load(Ordering::SeqCst)
    }

    fn bump(&self) -> Result<(), SyncError> {
        let n = self.ops.fetch_add(1, Ordering::SeqCst) + 1;
        if self.fail_after == Some(n) {
            return Err(SyncError::Offline);
        }
        if self.fail_auth {
            return Err(SyncError::Auth);
        }
        if let Some(retry_ms) = self.fail_rate {
            return Err(SyncError::RateLimited { retry_ms });
        }
        if self.fail_server {
            return Err(SyncError::Server);
        }
        Ok(())
    }
}

fn row_cursor(row: &Row) -> Cursor {
    Cursor {
        wall: row.hlc.wall,
        ctr: row.hlc.ctr,
        dev: row.hlc.dev.clone(),
        key: row.key.clone(),
    }
}

impl SyncTransport for FakeTransport {
    fn ensure_schema(&self) -> Result<(), SyncError> {
        self.bump()
    }

    fn meta(&self) -> Result<Option<Meta>, SyncError> {
        self.bump()?;
        Ok(self.meta.lock().unwrap().clone())
    }

    fn put_meta(&self, m: &Meta) -> Result<(), SyncError> {
        self.bump()?;
        *self.meta.lock().unwrap() = Some(m.clone());
        Ok(())
    }

    fn push(&self, rows: &[Row]) -> Result<Vec<String>, SyncError> {
        self.bump()?;
        let take = if self.partial_push == 0 {
            rows.len()
        } else {
            self.partial_push.min(rows.len())
        };
        let mut accepted = Vec::new();
        let mut store = self.rows.lock().unwrap();
        for row in rows.iter().take(take) {
            // §6.5：excluded.hlc >= records.hlc，相等也算接受（幂等重放）。
            let wins = match store.get(&row.key) {
                Some(existing) => existing.hlc <= row.hlc,
                None => true,
            };
            if wins {
                let mut stored = row.clone();
                stored.dirty = false; // 云端没有 dirty 概念
                stored.force = false;
                store.insert(row.key.clone(), stored);
                accepted.push(row.key.clone());
            }
        }
        Ok(accepted)
    }

    fn pull(&self, after: Cursor, limit: usize) -> Result<Vec<Row>, SyncError> {
        self.bump()?;
        let store = self.rows.lock().unwrap();
        let mut page: Vec<Row> = store
            .values()
            .filter(|row| !self.stale_skip.contains(&row.key))
            .filter(|row| row_cursor(row) > after)
            .cloned()
            .collect();
        page.sort_by_key(row_cursor);
        page.truncate(limit);
        for row in &mut page {
            row.dirty = false;
            row.force = false;
        }
        Ok(page)
    }

    fn put_device(
        &self,
        device_id: &str,
        _name: &str,
        _last_seen: i64,
        _cursor: &Cursor,
    ) -> Result<(), SyncError> {
        self.bump()?;
        let mut devices = self.devices.lock().unwrap();
        if !devices.iter().any(|d| d == device_id) {
            devices.push(device_id.to_string());
        }
        Ok(())
    }

    fn list_devices(&self) -> Result<Vec<String>, SyncError> {
        self.bump()?;
        Ok(self.devices.lock().unwrap().clone())
    }

    fn purge_expired(&self, before_ms: i64, ttl_ms: i64) -> Result<(), SyncError> {
        self.bump()?;
        let mut store = self.rows.lock().unwrap();
        for row in store.values_mut() {
            if row.is_trashed() && row.deleted_at > 0 && row.deleted_at < before_ms {
                row.state = crate::model::STATE_PURGED;
                if row.purged_at <= 0 {
                    row.purged_at = row.deleted_at.saturating_add(ttl_ms);
                }
                row.nonce.clear();
                row.ct.clear();
                row.force = false;
            }
        }
        Ok(())
    }
}
