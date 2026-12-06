//! App-open gate: biometric when the device has one, otherwise a 4–12 character PIN.
//!
//! There is no user password anywhere in this app any more. The vault data key
//! lives in the OS keystore (`keystore.rs`); this module only decides *when* it
//! may be read. A configured biometric gate never falls back to the PIN: if the
//! sensor or API fails, opening fails with a clear error. PIN is used only on
//! devices that never offered biometrics in the first place.

use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use rand::Rng;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GateKind {
    /// Platform consent API: Face ID/Touch ID, fprintd, Windows Hello (which may ask for the
    /// Hello PIN) and, once wired, Android BiometricPrompt. No app-PIN fallback is ever
    /// attempted for this kind.
    Biometric,
    /// Local PIN, 4–12 characters of any kind. Used only when no biometric is enrolled.
    Pin,
}

impl GateKind {
    pub fn label(self) -> &'static str {
        match self {
            // Windows Hello accepts the Hello PIN as well as face/fingerprint/security key,
            // so the Windows build names the OS feature instead of promising a biometric.
            GateKind::Biometric if cfg!(target_os = "windows") => "gate.hello",
            GateKind::Biometric => "gate.biometric",
            GateKind::Pin => "gate.pin",
        }
    }
}

/// User-facing copy for the platform gate. Windows Hello is the OS feature, and it may ask
/// for the Hello PIN, so the Windows build must not say "biometric", "face" or "fingerprint".
pub const NOTE_BIOMETRIC: &str = if cfg!(target_os = "windows") {
    "gate.hello_note"
} else {
    "gate.biometric_note"
};
pub const UNLOCK_NOTE_BIOMETRIC: &str = if cfg!(target_os = "windows") {
    "gate.hello_unlock_note"
} else {
    "gate.biometric_unlock_note"
};
pub const USE_BIOMETRIC: &str = if cfg!(target_os = "windows") {
    "gate.use_hello"
} else {
    "gate.use_biometric"
};
pub const CHANGED_BIOMETRIC: &str = if cfg!(target_os = "windows") {
    "gate.hello_changed"
} else {
    "gate.biometric_changed"
};
pub const SWITCH_BIOMETRIC: &str = if cfg!(target_os = "windows") {
    "gate.switch_hello"
} else {
    "gate.switch_biometric"
};
pub const FAILED_BIOMETRIC: &str = if cfg!(target_os = "windows") {
    "gate.hello_failed"
} else {
    "gate.biometric_failed"
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateConfig {
    pub kind: GateKind,
    /// Argon2id salt for the PIN verifier; empty for biometric devices.
    pub salt: String,
    /// Argon2id hash of the PIN; empty for biometric devices. Never the vault key.
    pub hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateError {
    /// The platform biometric API refused or is unavailable *after* being bound.
    Biometric,
    /// Wrong PIN (or a gate that has no PIN verifier).
    Pin,
}

impl GateError {
    pub fn i18n_key(self) -> &'static str {
        match self {
            GateError::Biometric => FAILED_BIOMETRIC,
            GateError::Pin => "gate.pin_error",
        }
    }
}

/// Gate configuration lives beside prefs, not inside them: it is a separate,
/// permission-restricted file and is never synced or backed up.
pub fn path_in(prefs_path: &Path) -> PathBuf {
    prefs_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("gate.json")
}

/// Pick the strongest gate this device actually offers. Biometrics win; there is
/// deliberately no way to choose a PIN on a device with an enrolled sensor.
pub fn preferred_kind() -> GateKind {
    if platform::available() {
        GateKind::Biometric
    } else {
        GateKind::Pin
    }
}

pub fn load_at(path: &Path) -> Option<GateConfig> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn save_at(path: &Path, config: &GateConfig) -> Result<(), String> {
    let bytes = serde_json::to_vec(config).map_err(|e| e.to_string())?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut rnd = [0u8; 8];
    rand::rng().fill_bytes(&mut rnd);
    let tmp = parent.join(format!(
        ".gate-{}",
        rnd.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ));
    let mut file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    use std::io::Write as _;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Only the character count is constrained. Letters (any case), digits, symbols
/// and non-ASCII text are all accepted — the user picks whatever they want.
const PIN_MIN: usize = 4;
const PIN_MAX: usize = 12;

fn pin_kek(pin: &str, salt: &[u8; 16]) -> Zeroizing<[u8; 32]> {
    let params = Params::new(64 * 1024, 3, 4, Some(32)).expect("fixed argon2 params");
    let ctx = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    ctx.hash_password_into(pin.as_bytes(), salt, &mut key[..])
        .expect("argon2id");
    key
}

fn valid_pin(pin: &str) -> bool {
    (PIN_MIN..=PIN_MAX).contains(&pin.chars().count())
}

/// Bind a PIN to this device. The PIN itself is never stored, only a slow hash;
/// the vault key is untouched and remains in the OS keystore.
pub fn configure_pin_at(path: &Path, pin: &str, confirm: &str) -> Result<GateConfig, &'static str> {
    if !valid_pin(pin) {
        return Err("gate.short");
    }
    if pin != confirm {
        return Err("gate.mismatch");
    }
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let hash = pin_kek(pin, &salt);
    let config = GateConfig {
        kind: GateKind::Pin,
        salt: base64::engine::general_purpose::STANDARD.encode(salt),
        hash: base64::engine::general_purpose::STANDARD.encode(hash.as_slice()),
    };
    save_at(path, &config).map_err(|_| "gate.save_failed")?;
    Ok(config)
}

/// Bind the platform biometric gate. No secret is written to disk: the keystore
/// entry itself is expected to be released by the OS after a successful match.
pub fn configure_biometric_at(path: &Path) -> Result<GateConfig, &'static str> {
    if !platform::available() || !platform::verify() {
        return Err(FAILED_BIOMETRIC);
    }
    let config = GateConfig {
        kind: GateKind::Biometric,
        salt: String::new(),
        hash: String::new(),
    };
    save_at(path, &config).map_err(|_| "gate.save_failed")?;
    Ok(config)
}

/// Verify before releasing the keystore key. The match is exhaustive: a biometric
/// configuration can never take the PIN branch, even if the PIN text box happens
/// to contain something.
pub fn verify(config: &GateConfig, pin: &str) -> Result<(), GateError> {
    match config.kind {
        GateKind::Biometric => {
            if platform::verify() {
                Ok(())
            } else {
                Err(GateError::Biometric)
            }
        }
        GateKind::Pin => {
            let salt_bytes = base64::engine::general_purpose::STANDARD
                .decode(config.salt.as_bytes())
                .map_err(|_| GateError::Pin)?;
            let hash_bytes = base64::engine::general_purpose::STANDARD
                .decode(config.hash.as_bytes())
                .map_err(|_| GateError::Pin)?;
            if salt_bytes.len() != 16 || hash_bytes.len() != 32 {
                return Err(GateError::Pin);
            }
            let mut salt = [0u8; 16];
            salt.copy_from_slice(&salt_bytes);
            let mut candidate = pin_kek(pin, &salt);
            let mut diff = 0u8;
            for (a, b) in candidate.iter().zip(hash_bytes.iter()) {
                diff |= a ^ b;
            }
            candidate.zeroize();
            if diff == 0 {
                Ok(())
            } else {
                Err(GateError::Pin)
            }
        }
    }
}

/// Platform biometric backends. Linux uses fprintd, Apple platforms use LocalAuthentication
/// (Touch ID on macOS, Face ID or Touch ID on iOS), Windows uses Windows Hello through
/// `UserConsentVerifier`; Android still uses the PIN until its native module lands (see
/// docs/PLATFORM-AUTH.md).
mod platform {
    #[cfg(target_os = "linux")]
    pub fn available() -> bool {
        let user = std::env::var("USER").unwrap_or_default();
        if user.is_empty() {
            return false;
        }
        let Ok(out) = std::process::Command::new("fprintd-list")
            .arg(&user)
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
        text.lines().any(|line| {
            line.split_once("fingerprints:").is_some_and(|(_, value)| {
                let value = value.trim();
                !value.is_empty() && !value.starts_with("none") && !value.starts_with("(null)")
            })
        })
    }

    #[cfg(target_os = "linux")]
    pub fn verify() -> bool {
        let user = std::env::var("USER").unwrap_or_default();
        if user.is_empty() {
            return false;
        }
        std::process::Command::new("fprintd-verify")
            .arg(&user)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub use apple::{available, verify};

    #[cfg(target_os = "windows")]
    pub use windows_hello::{available, verify};

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "windows"
    )))]
    pub fn available() -> bool {
        false
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "windows"
    )))]
    pub fn verify() -> bool {
        false
    }

    /// LocalAuthentication: the system owns the sensor and the prompt; the app only receives
    /// a boolean. This is an audited `unsafe` island because objc2 exposes every Objective-C
    /// call as unsafe.
    ///
    /// `evaluatePolicy` is asynchronous and its reply runs on a private framework queue (see
    /// `LAContext.h`), so this wrapper blocks on a channel with a timeout. Blocking is
    /// deliberate: the key must not be released before the OS answered, and the platform
    /// system sheet is independent of the app's run loop, so it stays interactive.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[allow(unsafe_code)]
    mod apple {
        use std::sync::mpsc;
        use std::time::Duration;

        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSError, NSString};
        use objc2_local_authentication::{LAContext, LAPolicy};

        /// Keep the dialog open while the user reaches for the sensor, but never
        /// leave a gate call waiting forever.
        const TIMEOUT: Duration = Duration::from_secs(90);

        fn policy() -> LAPolicy {
            // Biometrics only, never `DeviceOwnerAuthentication`: the PIN fallback that policy
            // allows is the downgrade this app deliberately does not have.
            LAPolicy::DeviceOwnerAuthenticationWithBiometrics
        }

        /// True only when a fingerprint/face is enrolled and the sensor is usable right now.
        pub fn available() -> bool {
            // Headless tests must never depend on the machine's sensor or raise a system
            // prompt: the first-run tests bind the PIN path and would otherwise flip to
            // biometric on whichever Mac runs them.
            #[cfg(test)]
            {
                false
            }
            #[cfg(not(test))]
            {
                // SAFETY: `new` initializes a fresh LAContext; `canEvaluatePolicy` is a local
                // preflight query that shows no UI and returns an owned error on failure.
                unsafe {
                    let context = LAContext::new();
                    context.canEvaluatePolicy_error(policy()).is_ok()
                }
            }
        }

        /// Show the system biometric sheet and wait for its verdict.
        pub fn verify() -> bool {
            if !available() {
                return false;
            }
            let reason = NSString::from_str(crate::i18n::t("gate.biometric_reason"));
            let (sender, receiver) = mpsc::channel();
            let reply = RcBlock::new(move |success: Bool, _error: *mut NSError| {
                // The receiver may be gone after a timeout; that is not an error.
                let _ = sender.send(success.as_bool());
            });
            // SAFETY: the context stays alive for the whole call, the reason is a non-empty
            // NSString, and the reply block matches `BOOL (^)(BOOL, NSError *)`.
            unsafe {
                let context = LAContext::new();
                context.evaluatePolicy_localizedReason_reply(policy(), &reason, &reply);
                match receiver.recv_timeout(TIMEOUT) {
                    Ok(ok) => ok,
                    Err(_) => {
                        // Cancel the pending evaluation so dismissing the app cannot leave a
                        // system sheet waiting on a dead call.
                        context.invalidate();
                        false
                    }
                }
            }
        }
    }

    /// Windows Hello through `UserConsentVerifier`: the OS owns the credential and the
    /// prompt, so the app only ever sees a verdict. Hello accepts whichever method the user
    /// configured (face, fingerprint, security key or the Hello PIN); there is no
    /// biometrics-only policy like `LAContext`, which is why the UI calls this "Windows
    /// Hello" rather than "biometrics".
    ///
    /// Rune disables winit's drag and drop and therefore winit's OLE initialization, so the
    /// first WinRT call has to enter a COM apartment itself. This is an audited `unsafe`
    /// island for `CoInitializeEx`/`CoUninitialize` only; the WinRT calls it wraps are safe.
    #[cfg(target_os = "windows")]
    #[allow(unsafe_code)]
    mod windows_hello {
        use windows::core::HSTRING;
        use windows::Security::Credentials::UI::{
            UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
        };
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };

        /// Balances the COM apartment this call entered, when it entered one.
        struct Apartment {
            uninit: bool,
        }

        impl Apartment {
            fn enter() -> Option<Self> {
                // SAFETY: initializes COM on the calling thread only. `CoInitializeEx` is
                // refcounted, so `S_FALSE` (already STA) still needs its matching
                // `CoUninitialize`; `RPC_E_CHANGED_MODE` means another apartment is already
                // active on this thread and must not be torn down here.
                let hr = unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                };
                if hr.is_ok() {
                    Some(Self { uninit: true })
                } else if hr == RPC_E_CHANGED_MODE {
                    Some(Self { uninit: false })
                } else {
                    None
                }
            }
        }

        impl Drop for Apartment {
            fn drop(&mut self) {
                if self.uninit {
                    // SAFETY: balances the successful `CoInitializeEx` in `enter`.
                    unsafe { CoUninitialize() };
                }
            }
        }

        /// Headless tests must not depend on the machine's Hello enrollment or raise a system
        /// prompt: the first-run tests bind the PIN path and would otherwise flip to biometric
        /// on whichever Windows machine runs them.
        #[cfg(test)]
        pub fn available() -> bool {
            false
        }

        #[cfg(not(test))]
        pub fn available() -> bool {
            let Some(_apartment) = Apartment::enter() else {
                return false;
            };
            UserConsentVerifier::CheckAvailabilityAsync()
                .and_then(|op| op.join())
                .is_ok_and(|state| state == UserConsentVerifierAvailability::Available)
        }

        #[cfg(test)]
        pub fn verify() -> bool {
            false
        }

        /// Show the system Hello prompt and wait for its verdict. Blocking is deliberate: the
        /// key must not be released before the OS answered, and the system sheet is its own
        /// process, so it stays interactive while this thread waits.
        #[cfg(not(test))]
        pub fn verify() -> bool {
            if !available() {
                return false;
            }
            let Some(_apartment) = Apartment::enter() else {
                return false;
            };
            let reason = HSTRING::from(crate::i18n::t("gate.biometric_reason"));
            UserConsentVerifier::RequestVerificationAsync(&reason)
                .and_then(|op| op.join())
                .is_ok_and(|result| result == UserConsentVerificationResult::Verified)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let mut rnd = [0u8; 8];
        rand::rng().fill_bytes(&mut rnd);
        p.push(format!(
            "gate-{tag}-{}",
            rnd.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn pin_gate_round_trip_and_rejection() {
        let dir = temp_dir("pin");
        let path = dir.join("gate.json");
        // Mixed case plus a symbol proves the alphabet is no longer restricted.
        let pin = "Ab3!xY";
        let cfg = configure_pin_at(&path, pin, pin).unwrap();
        assert_eq!(cfg.kind, GateKind::Pin);
        let loaded = load_at(&path).unwrap();
        assert_eq!(verify(&loaded, pin), Ok(()));
        assert_eq!(verify(&loaded, "654321"), Err(GateError::Pin));
        assert!(std::fs::read_to_string(&path).unwrap().find(pin).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pin_accepts_four_to_twelve_characters_of_any_kind() {
        let dir = temp_dir("short");
        let path = dir.join("gate.json");
        // Only the character count is checked: 3 and 13 fail, 4 succeeds.
        assert_eq!(
            configure_pin_at(&path, "abc", "abc").unwrap_err(),
            "gate.short"
        );
        assert_eq!(
            configure_pin_at(&path, "a1!b2#c3$d4e5", "a1!b2#c3$d4e5").unwrap_err(),
            "gate.short"
        );
        assert_eq!(
            configure_pin_at(&path, "aB3!", "nope").unwrap_err(),
            "gate.mismatch"
        );
        assert!(load_at(&path).is_none());
        // Four characters, two of them non-ASCII: char count, not byte count.
        let cfg = configure_pin_at(&path, "密码12", "密码12").unwrap();
        assert_eq!(cfg.kind, GateKind::Pin);
        assert_eq!(verify(&load_at(&path).unwrap(), "密码12"), Ok(()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
