//! App-open gate: the platform's own user verification, and nothing else.
//!
//! There is no app password and no app PIN. The vault data key lives in the OS
//! keystore (`keystore.rs`); before the key is read, the OS is asked to verify the
//! user (Windows Hello, Touch ID / Face ID, fprintd). A device with no enrolled
//! platform gate opens under the keystore's own at-rest protection, and the UI says
//! so plainly instead of inventing a weaker second secret.

/// User-facing copy for the platform gate. Windows Hello is the OS feature, and it may ask
/// for the Hello PIN, so the Windows build must not say "biometric", "face" or "fingerprint".
pub const LABEL: &str = if cfg!(target_os = "windows") {
    "gate.hello"
} else if cfg!(target_os = "linux") {
    "gate.system"
} else {
    "gate.biometric"
};
pub const NOTE: &str = if cfg!(target_os = "windows") {
    "gate.hello_note"
} else if cfg!(target_os = "linux") {
    "gate.system_note"
} else {
    "gate.biometric_note"
};
pub const USE: &str = if cfg!(target_os = "windows") {
    "gate.use_hello"
} else if cfg!(target_os = "linux") {
    "gate.use_system"
} else {
    "gate.use_biometric"
};
pub const FAILED: &str = if cfg!(target_os = "windows") {
    "gate.hello_failed"
} else if cfg!(target_os = "linux") {
    "gate.system_failed"
} else {
    "gate.biometric_failed"
};

/// This device has no enrolled platform gate, so opening is left to the keystore's
/// own at-rest protection (the signed-in OS account). Never dress that up as a
/// verification step: there is nobody to verify against.
pub const NO_PLATFORM: &str = "gate.platform_missing";
/// The startup probe has not landed yet; the gate screens must not guess.
pub const CHECKING: &str = "gate.checking";

/// Whether this device offers the platform gate (Hello, Touch ID, fprintd). Called only
/// from a worker: the check is itself a platform call (WinRT async, fprintd-list, an
/// LAContext preflight), so a view or a UI handler must never wait for it.
pub fn platform_available() -> bool {
    platform::available()
}

/// Show the platform gate's own prompt and block until the OS answers. Called only from
/// the gate worker; the UI thread stays free to paint, and on Windows that is also what
/// lets COM deliver the async completion instead of deadlocking the app.
///
/// `parent` is the native window handle used to own the prompt on Windows. Without it a
/// desktop `UserConsentVerifier` prompt can open behind the window, which looks exactly
/// like a frozen app.
pub fn platform_verify(parent: Option<isize>) -> bool {
    platform::verify(parent)
}

/// The parent handle for the system prompt. Only Windows needs one; every other target
/// keeps the platform's own prompt ownership.
#[cfg(target_os = "windows")]
pub fn parent_handle(window: &rune::WindowHandle) -> Option<isize> {
    use rune::raw_window_handle::RawWindowHandle;
    window
        .with_raw_handle(|handle| match handle.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        })
        .ok()
        .flatten()
}

#[cfg(not(target_os = "windows"))]
pub fn parent_handle(_window: &rune::WindowHandle) -> Option<isize> {
    None
}

mod platform {
    /// True when `fprintd-list` reports at least one enrolled fingerprint.
    #[cfg(target_os = "linux")]
    fn fingerprint_enrolled() -> bool {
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

    /// Ubuntu's password gate: `pkexec` asks the session's polkit agent to authenticate
    /// an administrator, then runs a no-op as root. There is no API to ask "would this
    /// prompt?", so the probe requires a graphical session: without a display there is
    /// no agent to draw the dialog and the app would be unopenable.
    #[cfg(target_os = "linux")]
    fn polkit_ready() -> bool {
        let graphical =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        graphical
            && std::process::Command::new("pkexec")
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
    }

    #[cfg(target_os = "linux")]
    pub fn available() -> bool {
        fingerprint_enrolled() || polkit_ready()
    }

    #[cfg(target_os = "linux")]
    pub fn verify(_parent: Option<isize>) -> bool {
        // An enrolled fingerprint is the gate; a sensor failure does not silently
        // downgrade to the password path (the same rule Apple's policy follows).
        if fingerprint_enrolled() {
            let user = std::env::var("USER").unwrap_or_default();
            if user.is_empty() {
                return false;
            }
            return std::process::Command::new("fprintd-verify")
                .arg(&user)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        }
        if !polkit_ready() {
            return false;
        }
        // The polkit dialog is drawn by the system; the app only sees the exit status.
        // `/usr/bin/true` is the no-op that proves the authorization; nothing of ours runs as root.
        std::process::Command::new("pkexec")
            .arg("/usr/bin/true")
            .output()
            .map(|out| out.status.success())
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
    pub fn verify(_parent: Option<isize>) -> bool {
        false
    }

    /// LocalAuthentication: the system owns the sensor and the prompt; the app only receives
    /// a boolean. This is an audited `unsafe` island because objc2 exposes every Objective-C
    /// call as unsafe.
    ///
    /// `evaluatePolicy` is asynchronous and its reply runs on a private framework queue (see
    /// `LAContext.h`), so this wrapper blocks on a channel with a timeout. It runs on the
    /// gate worker, never the UI thread: the key must not be released before the OS answered,
    /// and the system sheet is independent of the app's run loop, so it stays interactive
    /// while the window keeps painting.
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

        /// Show the system biometric sheet and wait for its verdict (gate worker only).
        pub fn verify(_parent: Option<isize>) -> bool {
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
    /// Every call here runs on the gate worker, never the UI thread. `IAsyncOperation::join`
    /// blocks the calling thread; on an STA, COM delivers the completion as a message to that
    /// same thread, so joining on the UI thread deadlocked the window ("Not responding") and
    /// the Hello sheet never completed. The worker enters an MTA apartment, where completions
    /// arrive on a thread-pool thread. The prompt itself is raised with
    /// `RequestVerificationForWindowAsync` and the app's HWND, because a desktop app that
    /// calls the plain `RequestVerificationAsync` may see the sheet open behind its window.
    ///
    /// Rune disables winit's drag and drop and therefore winit's OLE initialization, so the
    /// first WinRT call has to enter a COM apartment itself. This is an audited `unsafe`
    /// island for `CoInitializeEx`/`CoUninitialize` and the interop call's raw HWND only;
    /// the WinRT calls it wraps are safe.
    #[cfg(target_os = "windows")]
    #[allow(unsafe_code)]
    mod windows_hello {
        // Only the real (non-test) calls use these; the test stubs never touch the OS.
        #[cfg(not(test))]
        use windows::core::{factory, HSTRING};
        #[cfg(not(test))]
        use windows::Security::Credentials::UI::{
            UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
        };
        #[cfg(not(test))]
        use windows::Win32::Foundation::HWND;
        #[cfg(not(test))]
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        #[cfg(not(test))]
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
        };
        #[cfg(not(test))]
        use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
        #[cfg(not(test))]
        use windows_future::IAsyncOperation;

        /// Balances the COM apartment this call entered, when it entered one.
        #[cfg(not(test))]
        struct Apartment {
            uninit: bool,
        }

        #[cfg(not(test))]
        impl Apartment {
            fn enter() -> Option<Self> {
                // SAFETY: initializes COM on the calling thread only. An MTA is what lets
                // `IAsyncOperation::join` finish: completions are delivered on a
                // thread-pool thread instead of being queued to a message loop that is
                // blocked inside the wait. `CoInitializeEx` is refcounted, so `S_FALSE`
                // (already in an apartment) still needs its matching `CoUninitialize`;
                // `RPC_E_CHANGED_MODE` means another apartment is already active on this
                // thread and must not be torn down here.
                let hr =
                    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED | COINIT_DISABLE_OLE1DDE) };
                if hr.is_ok() {
                    Some(Self { uninit: true })
                } else if hr == RPC_E_CHANGED_MODE {
                    Some(Self { uninit: false })
                } else {
                    None
                }
            }
        }

        #[cfg(not(test))]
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
        pub fn verify(_parent: Option<isize>) -> bool {
            false
        }

        /// Show the system Hello prompt and wait for its verdict. Gate worker only: the UI
        /// thread stays free to paint and to pump messages while this blocks. `parent` is
        /// the app window's raw HWND, so the sheet is owned by the window; without it the
        /// prompt can open behind the app.
        #[cfg(not(test))]
        pub fn verify(parent: Option<isize>) -> bool {
            if !available() {
                return false;
            }
            let Some(_apartment) = Apartment::enter() else {
                return false;
            };
            let reason = HSTRING::from(crate::i18n::t("gate.biometric_reason"));
            let operation = match parent.filter(|hwnd| *hwnd != 0) {
                Some(raw) => {
                    let hwnd = HWND(raw as *mut core::ffi::c_void);
                    let owned = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()
                        .and_then(|interop| {
                            // SAFETY: `hwnd` is this process's own live window, passed to
                            // the interop interface the UserConsentVerifier runtime class
                            // implements; the operation type is the documented one.
                            unsafe {
                                interop.RequestVerificationForWindowAsync::<
                                    IAsyncOperation<UserConsentVerificationResult>,
                                >(hwnd, &reason)
                            }
                        });
                    match owned {
                        Ok(operation) => operation,
                        // Windows 10 has no interop interface (and a window may already be
                        // gone): the plain static API still verifies, it just cannot promise
                        // that the sheet is owned by the app window.
                        Err(_) => match UserConsentVerifier::RequestVerificationAsync(&reason) {
                            Ok(operation) => operation,
                            Err(_) => return false,
                        },
                    }
                }
                // Headless or an early call before the window exists.
                None => match UserConsentVerifier::RequestVerificationAsync(&reason) {
                    Ok(operation) => operation,
                    Err(_) => return false,
                },
            };
            operation
                .join()
                .is_ok_and(|result| result == UserConsentVerificationResult::Verified)
        }
    }
}
