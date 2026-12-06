/// 同步错误（§6.10 枚举化 + §6.2 回滚）。
///
/// UI 应按变体给不同文案，不要把变体压成字符串。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// 401 / 403：凭据失效，停止自动同步，本地数据不动。
    #[error("authentication failed")]
    Auth,

    /// 404：库不存在。
    #[error("not found")]
    NotFound,

    /// 429：账号级硬限流。
    #[error("rate limited, retry after {retry_ms} ms")]
    RateLimited { retry_ms: i64 },

    /// 5xx：平台过载。
    #[error("server error")]
    Server,

    /// app_tag / schema_ver 不符。
    #[error("schema mismatch: {detail}")]
    Schema { detail: String },

    /// 写入额度用尽。
    #[error("quota exceeded")]
    Quota,

    /// 第 N 次操作断网等可重试故障。
    #[error("offline")]
    Offline,

    #[error("{0}")]
    Other(String),
}
