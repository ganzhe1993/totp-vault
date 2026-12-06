//! Automatic whole-desktop capture for "scan the QR code shown anywhere on this desktop".
//!
//! There is no area picker: the user presses one button and the app captures, searches the
//! whole image for a QR code and fills the form. The caller keeps this window on screen for
//! the first attempt (the code is often beside it) and only minimizes it for a second attempt
//! when the first shot found nothing, because then the window may be covering the code.
//!
//! This is a desktop-only feature: [`supported`] is false on Android/iOS, and the scan screen
//! hides the entry there. Every backend blocks (portal round trip, `screencapture`, PowerShell),
//! so callers run [`capture`] on a worker thread — never in `view`, `poll` or a UI handler.
//!
//! | target | backend |
//! | --- | --- |
//! | Linux | XDG portal `Screenshot` (Wayland and X11), with local tools as fallback |
//! | macOS | the built-in `/usr/sbin/screencapture` |
//! | Windows | whole desktop through Windows PowerShell (`CopyFromScreen`) |
//!
//! No unsafe code and no extra system libraries: each backend is the platform's own capture
//! facility. A denial, a missing portal, a slow desktop and a broken tool all fail closed with
//! one of the few [`Error`] variants the UI knows how to explain.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Refuse a screenshot bigger than this before reading it into memory. A 5K PNG of a desktop
/// is a few MiB; this is an order of magnitude above that and still bounds the allocation.
pub const MAX_SHOT_BYTES: u64 = 48 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// This target has no capture backend compiled in.
    #[allow(dead_code)]
    Unsupported,
    /// No portal / screencapture / PowerShell answered.
    Unavailable,
    /// The user refused the screen-recording permission, or the portal was cancelled.
    /// Only the XDG portal reports this; the other backends fold a refusal into a failure.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Denied,
    /// The backend did not answer in time; the caller can try again.
    /// Only the portal call has its own deadline; the tool backends kill and report failure.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Timeout,
    /// The backend ran but produced no readable image.
    Failed,
    /// The backend produced an empty or oversized file.
    Empty,
}

impl Error {
    pub fn i18n_key(self) -> &'static str {
        match self {
            Error::Denied => "scan.screen_denied",
            Error::Timeout => "scan.screen_timeout",
            Error::Unsupported | Error::Unavailable | Error::Failed | Error::Empty => {
                "scan.screen_failed"
            }
        }
    }
}

/// Whether this build can offer a screen capture. The scan screen uses this to hide the
/// entry entirely on phones and tablets, where reading the device's own display makes no sense.
pub const fn supported() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "windows",
        target_os = "macos"
    ))
}

/// Capture every display into PNG bytes. Blocking; call from a worker thread.
pub fn capture() -> Result<Vec<u8>, Error> {
    platform::capture()
}

fn temp_path() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "totp-vault-screen-{}-{nanos}-{seq}.png",
        std::process::id()
    ))
}

/// Read the shot back, refusing empty/oversized files, and remove the temporary file.
fn read_shot(path: &Path) -> Result<Vec<u8>, Error> {
    let result = read_shot_inner(path);
    let _ = std::fs::remove_file(path);
    result
}

fn read_shot_inner(path: &Path) -> Result<Vec<u8>, Error> {
    let size = std::fs::metadata(path).map_err(|_| Error::Failed)?.len();
    if size == 0 || size > MAX_SHOT_BYTES {
        return Err(Error::Empty);
    }
    std::fs::read(path).map_err(|_| Error::Failed)
}

/// How a capture command ended. A missing program falls through to the next fallback; a
/// program that ran but failed is reported rather than silently retried as success.
enum Ran {
    SpawnFailed,
    Exited(bool),
}

/// Wait for a capture command, killing it if it hangs. A broken tool must not hold the worker
/// forever.
fn run(mut cmd: std::process::Command, timeout: Duration) -> Ran {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return Ran::SpawnFailed;
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ran::Exited(status.success()),
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Ran::Exited(false);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => return Ran::Exited(false),
        }
    }
}

// ---- Platform backends ----------------------------------------------------------------

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    /// A whole-desktop shot is fast; this only stops a hung portal from holding the worker
    /// forever. (The local tools below get their own per-command deadline.)
    const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);

    /// The portal is the one backend that works on both Wayland and X11. The desktop's own
    /// screenshot service may still be missing (a bare WM without xdg-desktop-portal), so the
    /// local tools below are tried when the portal itself cannot be reached.
    pub fn capture() -> Result<Vec<u8>, Error> {
        match portal_capture() {
            Ok(bytes) => Ok(bytes),
            Err(Error::Denied) => Err(Error::Denied),
            Err(portal_error) => commands_capture().map_err(|_| portal_error),
        }
    }

    /// Run the portal call with a hard deadline. zbus' blocking iterator has no timeout of its
    /// own, so the call runs on a helper thread and we stop waiting after a few seconds; the
    /// abandoned thread drops its connection when the backend finally answers.
    fn portal_capture() -> Result<Vec<u8>, Error> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("portal-shot".into())
            .spawn(move || {
                let _ = tx.send(portal_capture_inner());
            })
            .map_err(|_| Error::Unavailable)?;
        match rx.recv_timeout(CAPTURE_TIMEOUT) {
            Ok(result) => result,
            Err(_) => Err(Error::Timeout),
        }
    }

    fn portal_capture_inner() -> Result<Vec<u8>, Error> {
        use zbus::blocking::{Connection, MessageIterator, Proxy};
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

        let conn = Connection::session().map_err(|_| Error::Unavailable)?;
        // Subscribe before calling: the Response signal is emitted on the request object the
        // call returns, and a fast backend can answer before the call reply reaches us.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.portal.Desktop")
            .map_err(|_| Error::Unavailable)?
            .interface("org.freedesktop.portal.Request")
            .map_err(|_| Error::Unavailable)?
            .member("Response")
            .map_err(|_| Error::Unavailable)?
            .build();
        let mut responses = MessageIterator::for_match_rule(rule, &conn, Some(16))
            .map_err(|_| Error::Unavailable)?;

        let proxy = Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Screenshot",
        )
        .map_err(|_| Error::Unavailable)?;
        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        // A plain shot of the whole desktop: no picker, no extra user step.
        options.insert("interactive", Value::from(false));
        options.insert("modal", Value::from(false));
        let request: OwnedObjectPath = proxy
            .call("Screenshot", &("", options))
            .map_err(|_| Error::Unavailable)?;

        for message in responses.by_ref() {
            let Ok(message) = message else {
                return Err(Error::Failed);
            };
            if message.header().path().map(|p| p.as_str()) != Some(request.as_str()) {
                continue;
            }
            let (code, results): (u32, HashMap<String, OwnedValue>) =
                message.body().deserialize().map_err(|_| Error::Failed)?;
            match code {
                0 => {}
                1 => return Err(Error::Denied),
                _ => return Err(Error::Failed),
            }
            let uri = results.get("uri").ok_or(Error::Failed)?;
            let uri = String::try_from(uri.clone()).map_err(|_| Error::Failed)?;
            let path = file_uri_to_path(&uri).ok_or(Error::Failed)?;
            return read_shot(&path);
        }
        Err(Error::Failed)
    }

    /// Local fallbacks for a desktop without a working portal. Ordered from the most common
    /// Wayland tool to X11-only ones; the first one that writes a file wins.
    fn commands_capture() -> Result<Vec<u8>, Error> {
        let path = temp_path();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let candidates: &[(&str, &[&str])] = &[
            ("grim", &[]),
            ("gnome-screenshot", &["-f"]),
            ("spectacle", &["-b", "-n", "-f", "-o"]),
            ("import", &["-window", "root"]),
            ("scrot", &["-o"]),
            ("xfce4-screenshooter", &["-f", "-s"]),
        ];
        for (program, prefix) in candidates {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let mut cmd = std::process::Command::new(program);
            cmd.args(prefix.iter().map(OsString::from));
            cmd.arg(&path);
            if matches!(
                run(cmd, left.min(Duration::from_secs(5))),
                Ran::Exited(true)
            ) {
                if let Ok(bytes) = read_shot(&path) {
                    return Ok(bytes);
                }
            }
            let _ = std::fs::remove_file(&path);
        }
        Err(Error::Unavailable)
    }

    /// `file:///path` from the portal, percent-encoded for non-ASCII directory names.
    fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
        let rest = uri.strip_prefix("file://")?;
        Some(PathBuf::from(percent_decode(rest)?))
    }

    fn percent_decode(text: &str) -> Option<String> {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hi = hex(*bytes.get(i + 1)?)?;
                let lo = hex(*bytes.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).ok()
    }

    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn portal_file_uri_decodes_non_ascii_paths() {
            let uri = "file:///home/alice/%E5%9B%BE%E7%89%87/Screenshot-4.png";
            assert_eq!(
                file_uri_to_path(uri).unwrap(),
                PathBuf::from("/home/alice/图片/Screenshot-4.png")
            );
            assert_eq!(file_uri_to_path("https://example.com/x.png"), None);
            assert_eq!(file_uri_to_path("file:///bad%zz"), None);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ffi::OsString;

    pub fn capture() -> Result<Vec<u8>, Error> {
        let path = temp_path();
        let mut args: Vec<OsString> = ["-x", "-t", "png"].iter().map(OsString::from).collect();
        args.push(path.as_os_str().to_owned());
        // Full path first: a Finder-launched app may not have /usr/sbin on PATH.
        let mut full = std::process::Command::new("/usr/sbin/screencapture");
        full.args(&args);
        let mut bare = std::process::Command::new("screencapture");
        bare.args(&args);
        let ok = matches!(run(full, Duration::from_secs(8)), Ran::Exited(true))
            || matches!(run(bare, Duration::from_secs(8)), Ran::Exited(true));
        if !ok {
            let _ = std::fs::remove_file(&path);
            return Err(Error::Unavailable);
        }
        read_shot(&path)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;

    /// Copy the whole virtual desktop (all monitors) into a PNG through .NET. PowerShell ships
    /// with Windows, so this needs no native crate or build-time library.
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$b = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
try {
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  try {
    $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
  } finally { $g.Dispose() }
  $bmp.Save($env:TOTP_VAULT_SCREEN_PATH, [System.Drawing.Imaging.ImageFormat]::Png)
} finally { $bmp.Dispose() }
"#;

    pub fn capture() -> Result<Vec<u8>, Error> {
        let path = temp_path();
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            SCRIPT,
        ])
        .env("TOTP_VAULT_SCREEN_PATH", &path);
        // CREATE_NO_WINDOW: no console flashes over the desktop being captured.
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if !matches!(run(cmd, Duration::from_secs(10)), Ran::Exited(true)) {
            let _ = std::fs::remove_file(&path);
            return Err(Error::Unavailable);
        }
        read_shot(&path)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use super::*;

    pub fn capture() -> Result<Vec<u8>, Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_keys_are_stable() {
        assert_eq!(Error::Denied.i18n_key(), "scan.screen_denied");
        assert_eq!(Error::Timeout.i18n_key(), "scan.screen_timeout");
        assert_eq!(Error::Unavailable.i18n_key(), "scan.screen_failed");
        assert_eq!(Error::Empty.i18n_key(), "scan.screen_failed");
    }

    /// Writing and reading a shot is bounded and always removes the temporary file.
    #[test]
    fn read_shot_rejects_empty_and_cleans_up() {
        let path = temp_path();
        std::fs::write(&path, b"png").unwrap();
        assert_eq!(read_shot(&path).unwrap(), b"png");
        assert!(!path.exists());

        let empty = temp_path();
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(read_shot(&empty).unwrap_err(), Error::Empty);
        assert!(!empty.exists());
    }

    #[test]
    fn desktop_builds_support_the_feature() {
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        assert!(supported());
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        assert!(!supported());
    }
}
