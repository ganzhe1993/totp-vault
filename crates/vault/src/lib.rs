//! Keystore-only encrypted vault for TOTP records.
//!
//! There is no user password and no legacy v1 format. A random 32-byte data key is
//! created with the vault, handed to the platform keystore, and never written back
//! into the file. The v2 file and the BKV1 backup use XChaCha20-Poly1305 throughout;
//! a wrong key, tampering, truncation or a stale write fails closed.

pub mod backup;
pub mod transfer;
pub mod v2;

/// Errors. Display strings are short and stable; the UI maps them to i18n keys.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("wrong key or damaged vault")]
    Authentication,
    #[error("vault changed on disk; lock and unlock again before saving")]
    Changed,
    #[error("vault is locked")]
    Locked,
    #[error("vault exceeds size limit")]
    TooBig,
    #[error("unsupported or damaged vault format")]
    BadFormat,
    #[error("invalid vault payload")]
    BadPayload,
    #[error("too many accounts")]
    TooMany,
    #[error("invalid account: {0}")]
    BadAccount(String),
    #[error("{0}")]
    Io(String),
}
