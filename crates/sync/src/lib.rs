//! TOTP Vault 同步内核。
//!
//! 纯逻辑 crate：不碰网络、不碰文件 IO。网络侧由 `crates/d1` 实现
//! [`SyncTransport`]，与本 crate 只通过该 trait 交互。

mod clock;
mod error;
mod model;
mod sync;
mod transport;

pub use clock::{Clock, HlcClock, TestClock};
pub use error::SyncError;
pub use model::{
    batch_size, classify_http, Cursor, Hlc, Meta, Row, SyncOptions, SyncOutcome, ROWS_COLS,
    SCHEMA_VER, STATE_ACTIVE, STATE_PURGED, STATE_TRASHED,
};
pub use sync::sync_round;
pub use transport::{FakeTransport, SyncTransport};
