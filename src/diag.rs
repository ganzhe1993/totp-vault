//! Tiny append-only diagnostic log. Never disabled: errors from
//! cloud import/sync, vault IO and preference storage land here so a failure
//! can be investigated without guessing from the red notice in the UI.
//!
//! Rules: never write a password, token, otpauth URI, decrypted entry or full
//! request/response body. Only caller-supplied, already-redacted detail strings
//! are appended, and the file is capped so it cannot grow without bound.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::prefs;

const MAX_LOG_BYTES: u64 = 256 * 1024;

pub fn path() -> PathBuf {
    prefs::path()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("totp-vault.log")
}

pub fn error(scope: &str, detail: &str) {
    push("ERROR", scope, detail);
}

pub fn warn(scope: &str, detail: &str) {
    push("WARN", scope, detail);
}

/// A successful but slow operation: enough to see where a sync's time went without
/// needing a debugger, and bounded by the same size cap as everything else.
pub fn info(scope: &str, detail: &str) {
    push("INFO", scope, detail);
}

/// Replace every occurrence of a secret with a marker before anything is logged.
pub fn redact(message: &str, secrets: &[&str]) -> String {
    let mut out = message.to_string();
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        out = out.replace(secret, "[redacted]");
    }
    out
}

fn push(level: &str, scope: &str, detail: &str) {
    append_to(&path(), level, scope, detail);
}

/// Exposed for tests so a log write can be verified without touching the real
/// user config directory.
pub fn append_to(path: &Path, level: &str, scope: &str, detail: &str) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > MAX_LOG_BYTES {
        let rotated = path.with_extension("log.1");
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(path, &rotated);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    let line = format!(
        "{} {} {}: {}\n",
        stamp(),
        level,
        scope,
        detail.lines().next().unwrap_or("")
    );
    let _ = file.write_all(line.as_bytes());
}

/// UTC timestamp without pulling a date/time crate into the app.
fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's civil calendar conversion; valid for Unix timestamps.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_removes_every_secret_occurrence() {
        let out = redact("bad token cf_ABC then cf_ABC", &["cf_ABC"]);
        assert_eq!(out, "bad token [redacted] then [redacted]");
        assert!(!out.contains("cf_ABC"));
    }

    #[test]
    fn log_line_is_written_with_scope_and_redacted_detail() {
        let dir = std::env::temp_dir().join(format!(
            "totp-log-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("totp-vault.log");
        append_to(&path, "ERROR", "cloud/import", "GET /accounts: forbidden");
        append_to(&path, "ERROR", "cloud/import", "second line");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("ERROR cloud/import: GET /accounts: forbidden"));
        assert_eq!(text.lines().count(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stamp_is_iso_like() {
        let s = stamp();
        assert_eq!(s.len(), 20);
        assert!(s.ends_with('Z'));
        assert_eq!(s.matches('-').count(), 2);
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
    }
}
