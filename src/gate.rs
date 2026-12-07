//! App-open gate: the platform's own user verification, and nothing else.
//!
//! There is no app password and no app PIN. The vault data key lives in the OS
//! keystore (`keystore.rs`); before the key is read, the OS is asked to verify the
//! user (Windows Hello, Touch ID / Face ID, or polkit on Linux). A device with no enrolled
//! platform gate opens under the keystore's own at-rest protection, and the UI says
//! so plainly instead of inventing a weaker second secret.
//!
//! Android is the one target that does not live in this module: Rune's
//! [`Tx::request_user_presence`](rune::Tx::request_user_presence) owns the
//! `BiometricPrompt` there (API 26+, no AndroidX), so `model::gate` hands it the request
//! from `poll`. The other targets answer through the [`platform_verify`] worker below.
//!
//! The result type is Rune's [`UserPresenceResult`]: a probe or prompt that cannot
//! verify is not a boolean. `Unavailable`/`NotEnrolled` mean "this device has no gate"
//! (keystore protection is all there is), while `LockedOut`/`Failed` mean the gate
//! exists but refuses right now and the app must fail closed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rune::{UserPresenceError, UserPresenceResult};

/// User-facing copy for the platform gate. Windows Hello is the OS feature, and it may ask
/// for the Hello PIN, so the Windows build must not say "biometric", "face" or "fingerprint".
pub const LABEL: &str = if cfg!(target_os = "windows") {
    "gate.hello"
} else if cfg!(target_os = "linux") {
    "gate.system"
} else if cfg!(target_os = "android") {
    "gate.android"
} else {
    "gate.biometric"
};
pub const NOTE: &str = if cfg!(target_os = "windows") {
    "gate.hello_note"
} else if cfg!(target_os = "linux") {
    "gate.system_note"
} else if cfg!(target_os = "android") {
    "gate.android_note"
} else {
    "gate.biometric_note"
};
pub const USE: &str = if cfg!(target_os = "windows") {
    "gate.use_hello"
} else if cfg!(target_os = "linux") {
    "gate.use_system"
} else if cfg!(target_os = "android") {
    "gate.use_android"
} else {
    "gate.use_biometric"
};
pub const FAILED: &str = if cfg!(target_os = "windows") {
    "gate.hello_failed"
} else if cfg!(target_os = "linux") {
    "gate.system_failed"
} else if cfg!(target_os = "android") {
    "gate.android_failed"
} else {
    "gate.biometric_failed"
};

/// This device has no enrolled platform gate, so opening is left to the keystore's
/// own at-rest protection (the signed-in OS account). Never dress that up as a
/// verification step: there is nobody to verify against.
pub const NO_PLATFORM: &str = "gate.platform_missing";
/// The startup probe has not landed yet; the gate screens must not guess.
pub const CHECKING: &str = "gate.checking";
/// The gate exists but stopped verifying. Failing closed is the only safe answer:
/// opening from the keystore here would skip a verification the device promises.
pub const LOCKED_OUT: &str = "gate.locked_out";
/// A prompt reported the credential is no longer enrolled. The attempt stays closed;
/// the next one opens under the keystore, so the notice says what is about to happen.
pub const NOT_ENROLLED: &str = "gate.not_enrolled";
/// A prompt could not run (sensor busy, OS API error). Fail closed and retry.
/// Android maps this to "no gate" instead (its probe is the first prompt).
#[cfg_attr(target_os = "android", allow(dead_code))]
pub const UNAVAILABLE: &str = "gate.unavailable";
/// The reason shown in the OS prompt (Apple `localizedReason`, Windows Hello's message).
/// Unused on Linux and in test builds, where no real OS prompt is raised.
#[allow(dead_code)]
pub const REASON: &str = "gate.biometric_reason";
/// Android's prompt title wants a sentence, not the lowercase reason fragment Apple takes.
#[cfg(target_os = "android")]
pub const TITLE: &str = "gate.biometric_title";

/// Cancels the prompt a worker is showing. A lock flips this token and wakes the worker's
/// wait, so Apple's sheet is dismissed immediately instead of lingering for the timeout;
/// Windows and polkit cannot dismiss their system UI, but their verdict is fenced out.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// Mark the running prompt stale. The worker returns `Cancelled` as soon as it notices.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether the prompt was abandoned, so the worker should stop waiting.
    #[cfg_attr(any(test, target_os = "android"), allow(dead_code))]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Whether this device offers the platform gate (Hello, Touch ID, or polkit). Called only
/// from a worker: the check is itself a platform call (WinRT async, a pkexec version probe,
/// an LAContext preflight), so a view or a UI handler must never wait for it.
///
/// `Unavailable`/`NotEnrolled` say there is no gate to run; `LockedOut`/`Failed` say the
/// gate exists and must not be skipped.
#[cfg_attr(any(test, target_os = "android"), allow(dead_code))]
pub fn platform_available() -> UserPresenceResult {
    platform::available()
}

/// Show the platform gate's own prompt and block until the OS answers. Called only from
/// the gate worker; the UI thread stays free to paint, and on Windows that is also what
/// lets COM deliver the async completion instead of deadlocking the app.
///
/// `parent` is the native window handle used to own the prompt on Windows. Without it a
/// desktop `UserConsentVerifier` prompt can open behind the window, which looks exactly
/// like a frozen app. `cancel` is flipped when the vault locks while the prompt is up.
#[cfg_attr(any(test, target_os = "android"), allow(dead_code))]
pub fn platform_verify(parent: Option<isize>, cancel: &CancelToken) -> UserPresenceResult {
    platform::verify(parent, cancel)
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

#[cfg_attr(any(test, target_os = "android"), allow(dead_code))]
mod platform {
    use super::{CancelToken, UserPresenceError, UserPresenceResult};

    /// Ubuntu and every other polkit desktop: `pkexec` asks the session's authentication
    /// agent for an administrator password, then runs a no-op as root. There is no API to ask
    /// "would this prompt?", so the probe requires a graphical session: without a display
    /// there is no agent to draw the dialog and the app would be unopenable.
    #[cfg(target_os = "linux")]
    fn graphical() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
    }

    #[cfg(target_os = "linux")]
    pub fn available() -> UserPresenceResult {
        if !graphical() {
            // No agent to draw the dialog: this session has no gate step.
            return Err(UserPresenceError::Unavailable);
        }
        match std::process::Command::new("pkexec")
            .arg("--version")
            .output()
        {
            Ok(out) if out.status.success() => Ok(()),
            // Installed but broken (wrong permissions, a policy error): fail closed.
            Ok(_) => Err(UserPresenceError::Failed("pkexec probe failed".into())),
            // Not installed: no gate step, exactly like a desktop without polkit.
            Err(_) => Err(UserPresenceError::Unavailable),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn verify(_parent: Option<isize>, cancel: &CancelToken) -> UserPresenceResult {
        if cancel.is_cancelled() {
            return Err(UserPresenceError::Cancelled);
        }
        if !graphical() {
            return Err(UserPresenceError::Unavailable);
        }
        // The polkit dialog is drawn by the system; the app only sees the exit status.
        // `/usr/bin/true` is the no-op that proves the authorization; nothing of ours runs as root.
        match std::process::Command::new("pkexec")
            .arg("/usr/bin/true")
            .output()
        {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => match out.status.code() {
                // polkit's "the user dismissed the authentication dialog".
                Some(126) => Err(UserPresenceError::Cancelled),
                Some(127) => Err(UserPresenceError::Failed(
                    "polkit did not authorize the request".into(),
                )),
                other => Err(UserPresenceError::Failed(format!(
                    "pkexec exited with {}",
                    other.map_or_else(|| "a signal".to_string(), |code| code.to_string())
                ))),
            },
            Err(_) => Err(UserPresenceError::Unavailable),
        }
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
    #[allow(dead_code)]
    pub fn available() -> UserPresenceResult {
        // Android answers through `Tx::request_user_presence`; every other target here
        // (web, embedded views) has no platform gate in Rune v1.
        Err(UserPresenceError::Unavailable)
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "windows"
    )))]
    #[allow(dead_code)]
    pub fn verify(_parent: Option<isize>, _cancel: &CancelToken) -> UserPresenceResult {
        Err(UserPresenceError::Unavailable)
    }

    /// LocalAuthentication: the system owns the sensor and the prompt; the app only receives
    /// a verdict. This is an audited `unsafe` island because objc2 exposes every Objective-C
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
        use std::time::{Duration, Instant};

        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSError, NSString};
        use objc2_local_authentication::{LAContext, LAError, LAPolicy};

        use super::{CancelToken, UserPresenceError, UserPresenceResult};

        /// Keep the dialog open while the user reaches for the sensor, but never
        /// leave a gate call waiting forever.
        const TIMEOUT: Duration = Duration::from_secs(90);
        /// How often a waiting worker checks whether the vault locked underneath it.
        const POLL: Duration = Duration::from_millis(50);

        fn policy() -> LAPolicy {
            // Biometrics only, never `DeviceOwnerAuthentication`: the PIN fallback that policy
            // allows is the downgrade this app deliberately does not have.
            LAPolicy::DeviceOwnerAuthenticationWithBiometrics
        }

        /// Map an `LAError` code to the framework's typed outcome. Lockout is not "no
        /// gate": the device has an enrolled biometric and must fail closed.
        fn map_error(code: isize) -> UserPresenceError {
            match code {
                c if c == LAError::UserCancel.0
                    || c == LAError::UserFallback.0
                    || c == LAError::SystemCancel.0 =>
                {
                    UserPresenceError::Cancelled
                }
                c if c == LAError::BiometryNotEnrolled.0 || c == LAError::PasscodeNotSet.0 => {
                    UserPresenceError::NotEnrolled
                }
                c if c == LAError::BiometryNotAvailable.0 => UserPresenceError::Unavailable,
                c if c == LAError::BiometryLockout.0 => UserPresenceError::LockedOut,
                c if c == LAError::AuthenticationFailed.0 => {
                    UserPresenceError::Failed("authentication failed".into())
                }
                other => UserPresenceError::Failed(format!("LocalAuthentication error {other}")),
            }
        }

        /// True only when a fingerprint/face is enrolled and the sensor is usable right now.
        pub fn available() -> UserPresenceResult {
            // Headless tests must never depend on the machine's sensor or raise a system
            // prompt: the first-run tests bind the PIN path and would otherwise flip to
            // biometric on whichever Mac runs them.
            #[cfg(test)]
            {
                Err(UserPresenceError::Unavailable)
            }
            #[cfg(not(test))]
            {
                // SAFETY: `new` initializes a fresh LAContext; `canEvaluatePolicy` is a local
                // preflight query that shows no UI and returns an owned error on failure.
                unsafe {
                    match LAContext::new().canEvaluatePolicy_error(policy()) {
                        Ok(()) => Ok(()),
                        Err(error) => Err(map_error(error.code())),
                    }
                }
            }
        }

        /// Show the system biometric sheet and wait for its verdict (gate worker only).
        pub fn verify(_parent: Option<isize>, cancel: &CancelToken) -> UserPresenceResult {
            if cancel.is_cancelled() {
                return Err(UserPresenceError::Cancelled);
            }
            available()?;
            let reason = NSString::from_str(crate::i18n::t(crate::gate::REASON));
            let (sender, receiver) = mpsc::channel::<(bool, isize)>();
            let reply = RcBlock::new(move |success: Bool, error: *mut NSError| {
                // Map inside the block: the NSError pointer only lives for this call.
                // SAFETY: the pointer is either null or a live NSError for the call.
                let code = unsafe { error.as_ref().map_or(0, |error| error.code()) };
                // The receiver may be gone after a timeout; that is not an error.
                let _ = sender.send((success.as_bool(), code));
            });
            // SAFETY: the context stays alive for the whole call, the reason is a non-empty
            // NSString, and the reply block matches `BOOL (^)(BOOL, NSError *)`.
            unsafe {
                let context = LAContext::new();
                context.evaluatePolicy_localizedReason_reply(policy(), &reason, &reply);
                let started = Instant::now();
                loop {
                    match receiver.recv_timeout(POLL) {
                        Ok((true, _)) => return Ok(()),
                        Ok((false, code)) if code != 0 => return Err(map_error(code)),
                        Ok((false, _)) => {
                            return Err(UserPresenceError::Failed("authentication failed".into()))
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if cancel.is_cancelled() {
                                // Dismiss the sheet the lock walked away from.
                                context.invalidate();
                                return Err(UserPresenceError::Cancelled);
                            }
                            if started.elapsed() >= TIMEOUT {
                                context.invalidate();
                                return Err(UserPresenceError::Failed(
                                    "the system prompt timed out".into(),
                                ));
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            return Err(UserPresenceError::Failed(
                                "the system prompt closed without an answer".into(),
                            ))
                        }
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

        use super::{CancelToken, UserPresenceError, UserPresenceResult};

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
        pub fn available() -> UserPresenceResult {
            Err(UserPresenceError::Unavailable)
        }

        #[cfg(not(test))]
        pub fn available() -> UserPresenceResult {
            let Some(_apartment) = Apartment::enter() else {
                // Rune's host never initialized COM on this worker and the apartment
                // could not be entered: this is an error, not "no gate".
                return Err(UserPresenceError::Failed(
                    "the COM apartment could not be initialized".into(),
                ));
            };
            let state = UserConsentVerifier::CheckAvailabilityAsync()
                .and_then(|op| op.join())
                .map_err(|_| {
                    UserPresenceError::Failed("Windows Hello availability check failed".into())
                })?;
            if state == UserConsentVerifierAvailability::Available {
                Ok(())
            } else if state == UserConsentVerifierAvailability::NotConfiguredForUser {
                Err(UserPresenceError::NotEnrolled)
            } else if state == UserConsentVerifierAvailability::DeviceNotPresent
                || state == UserConsentVerifierAvailability::DisabledByPolicy
            {
                // No sensor, or the OS policy disabled Hello: nothing can verify here.
                Err(UserPresenceError::Unavailable)
            } else if state == UserConsentVerifierAvailability::DeviceBusy {
                // Another app owns the sensor right now: retryable, so fail closed.
                Err(UserPresenceError::Failed("Windows Hello is busy".into()))
            } else {
                Err(UserPresenceError::Unavailable)
            }
        }

        #[cfg(test)]
        #[allow(dead_code)]
        pub fn verify(_parent: Option<isize>, _cancel: &CancelToken) -> UserPresenceResult {
            Err(UserPresenceError::Unavailable)
        }

        /// Show the system Hello prompt and wait for its verdict. Gate worker only: the UI
        /// thread stays free to paint and to pump messages while this blocks. `parent` is
        /// the app window's raw HWND, so the sheet is owned by the window; without it the
        /// prompt can open behind the app.
        #[cfg(not(test))]
        pub fn verify(parent: Option<isize>, cancel: &CancelToken) -> UserPresenceResult {
            if cancel.is_cancelled() {
                return Err(UserPresenceError::Cancelled);
            }
            available()?;
            let Some(_apartment) = Apartment::enter() else {
                return Err(UserPresenceError::Failed(
                    "the COM apartment could not be initialized".into(),
                ));
            };
            let reason = HSTRING::from(crate::i18n::t(crate::gate::REASON));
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
                            Err(_) => {
                                return Err(UserPresenceError::Failed(
                                    "the Windows Hello prompt could not be shown".into(),
                                ))
                            }
                        },
                    }
                }
                // Headless or an early call before the window exists.
                None => match UserConsentVerifier::RequestVerificationAsync(&reason) {
                    Ok(operation) => operation,
                    Err(_) => {
                        return Err(UserPresenceError::Failed(
                            "the Windows Hello prompt could not be shown".into(),
                        ))
                    }
                },
            };
            let result = operation
                .join()
                .map_err(|_| UserPresenceError::Failed("the Windows Hello prompt failed".into()))?;
            // A lock may have landed while the sheet was up; never report a stale success.
            if cancel.is_cancelled() {
                return Err(UserPresenceError::Cancelled);
            }
            if result == UserConsentVerificationResult::Verified {
                Ok(())
            } else if result == UserConsentVerificationResult::Canceled {
                Err(UserPresenceError::Cancelled)
            } else if result == UserConsentVerificationResult::RetriesExhausted {
                Err(UserPresenceError::LockedOut)
            } else if result == UserConsentVerificationResult::NotConfiguredForUser {
                Err(UserPresenceError::NotEnrolled)
            } else if result == UserConsentVerificationResult::DeviceNotPresent
                || result == UserConsentVerificationResult::DisabledByPolicy
            {
                // The sensor left mid-prompt, or policy turned Hello off: fail closed
                // rather than demote the device to "no gate".
                Err(UserPresenceError::Unavailable)
            } else if result == UserConsentVerificationResult::DeviceBusy {
                Err(UserPresenceError::Failed("Windows Hello is busy".into()))
            } else {
                Err(UserPresenceError::Failed(
                    "Windows Hello verification failed".into(),
                ))
            }
        }
    }
}
