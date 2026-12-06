use serde::{Deserialize, Serialize};

use crate::error::SyncError;

/// Lifecycle stored in the record's `state` column: active, 90-day trash, or a
/// permanent tombstone.
pub const STATE_ACTIVE: u8 = 0;
pub const STATE_TRASHED: u8 = 1;
pub const STATE_PURGED: u8 = 2;

/// 一行/一条记录的本地同步元数据。按 `(wall, ctr, dev)` 字典序全序（§6.2）。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Hlc {
    pub wall: i64,
    pub ctr: u32,
    pub dev: String,
}

/// 云端单行；字段与 §6.4 的 `records` 表一一对应，另加客户端本地状态列。
/// `key` 是账号密钥的稳定标识，也是记录唯一的身份（不存在单独的 id）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub key: String,
    pub rev: u32,
    pub hlc: Hlc,
    /// 上次同步成功时云端的 HLC（仅持久化，LWW 判定只比较 `hlc`）。
    pub base_hlc: Option<Hlc>,
    pub deleted_at: i64,
    /// 0 active, 1 in the 90-day trash, 2 permanently deleted.
    pub state: u8,
    /// When the record became permanently deleted. Never reset by a restore.
    pub purged_at: i64,
    pub nonce: String,
    pub ct: String,
    /// outbox 标记：dirty=1 的集合就是待推送队列。
    pub dirty: bool,
    /// 该账号见过的最高 HLC，只增不减。
    pub max_seen_hlc: Option<Hlc>,
    /// A deliberate user action (re-adding a purged key). It may beat an older
    /// purge even on a device that never saw that purge. Local-only, never pushed.
    pub force: bool,
}

impl Row {
    /// Whether `state` is one of the three defined lifecycle values.
    pub fn has_valid_state(&self) -> bool {
        self.state <= STATE_PURGED
    }

    pub fn is_active(&self) -> bool {
        self.state == STATE_ACTIVE
    }

    pub fn is_trashed(&self) -> bool {
        self.state == STATE_TRASHED
    }

    pub fn is_purged(&self) -> bool {
        self.state == STATE_PURGED
    }
}

/// 云端 `meta` 单行（§6.4）。三处冗余副本之一（§4.1.1）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub app_tag: String,
    pub vault_id: String,
    pub schema_ver: u32,
    pub kdf_salt: String,
    pub key_epoch: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 本地 vault 身份（历史字段）。`meta` 里的值只是一种安装标识，不参与合并判定：
/// 记录用应用内固定密钥加密，任何拿到 API token 的安装都应能读到同一批行。
pub const DEFAULT_VAULT_ID: &str = "00000000-0000-4000-8000-000000000000";
pub const DEFAULT_APP_TAG: &str = "totp-vault/4";
/// Schema 3 drops the redundant `deleted` mirror (state is authoritative) and the
/// unused password-KDF/meta wrapping columns. There is no in-place migration: a
/// database with any other version is rejected and must be recreated.
pub const SCHEMA_VER: u32 = 3;

impl Default for Meta {
    fn default() -> Self {
        Self {
            app_tag: DEFAULT_APP_TAG.to_string(),
            vault_id: DEFAULT_VAULT_ID.to_string(),
            schema_ver: SCHEMA_VER,
            kdf_salt: String::new(),
            key_epoch: 0,
            created_at: 0,
            updated_at: 0,
        }
    }
}

/// 复合游标 `(wall, ctr, dev, key)`（§6.6）。不用 OFFSET。
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Cursor {
    pub wall: i64,
    pub ctr: u32,
    pub dev: String,
    pub key: String,
}

impl Cursor {
    /// 安全窗口回退（§6.11.1）：只回退 wall，ctr / dev / key 清零，
    /// 从而把窗口内已见过的行重新拉一遍，靠幂等覆盖填掉「游标空洞」。
    pub fn rewind_ms(mut self, ms: i64) -> Self {
        self.wall = self.wall.saturating_sub(ms);
        self.ctr = 0;
        self.dev.clear();
        self.key.clear();
        self
    }

    pub fn from_row(row: &crate::model::Row) -> Self {
        Self {
            wall: row.hlc.wall,
            ctr: row.hlc.ctr,
            dev: row.hlc.dev.clone(),
            key: row.key.clone(),
        }
    }
}

/// D1 单语句最多 100 个绑定参数（§6.5）。`n_cols = 0 → 0`。
pub const ROWS_COLS: usize = 14;

pub fn batch_size(n_cols: usize) -> usize {
    100usize.checked_div(n_cols).unwrap_or(0)
}

/// HTTP 状态码 → SyncError（§6.10）；返回 None 表示可重试/无需特殊处理。
pub fn classify_http(status: u16, retry_after_ms: Option<i64>) -> Option<SyncError> {
    match status {
        401 | 403 => Some(SyncError::Auth),
        404 => Some(SyncError::NotFound),
        429 => Some(SyncError::RateLimited {
            retry_ms: retry_after_ms.unwrap_or(0),
        }),
        500.. => Some(SyncError::Server),
        _ => None,
    }
}

/// 一轮同步的输入参数。时间由调用方注入（不读系统时钟）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncOptions {
    /// 设备身份：HLC 的 tie-breaker 与 `devices` 行。
    pub device_id: String,
    pub device_name: String,
    pub batch_limit: usize,
    pub page_limit: usize,
    pub safety_window_ms: i64,
    pub trash_ttl_ms: i64,
    pub now_ms: i64,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            device_id: "dev-default".to_string(),
            device_name: "default".to_string(),
            batch_limit: batch_size(ROWS_COLS), // 100 / 14 = 7 行 → 98 参数
            page_limit: 200,
            safety_window_ms: 600_000, // 10 分钟
            trash_ttl_ms: 90 * 24 * 3600 * 1000,
            now_ms: 0,
        }
    }
}

/// 一轮同步的结果。`deleted_local` 装的是这一轮里变成「彻底删除」的 key 列表：
/// 界面据此关掉选中/编辑/撤销引用；记录本身仍以无载荷墓碑的形式保留。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    pub pushed: usize,
    pub pulled: usize,
    pub conflicts: usize,
    pub cursor: Cursor,
    pub tombstones_purged: usize,
    pub deleted_local: Vec<String>,
}
