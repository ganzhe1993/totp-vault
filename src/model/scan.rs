use super::*;

/// Notice key for a failed image decode. Only the size refusal has its own wording; every
/// other failure means the image held no readable code.
fn image_error_key(err: totpvault_qrimg::Error) -> &'static str {
    match err {
        totpvault_qrimg::Error::TooBig => "add.image_too_big",
        _ => "scan.invalid",
    }
}

/// Notice key for a failed screen-capture decode. A screen with no symbol is its own message;
/// every other failure means the shot could not be read as an image at all.
fn screen_image_error_key(err: totpvault_qrimg::Error) -> &'static str {
    match err {
        totpvault_qrimg::Error::NotFound
        | totpvault_qrimg::Error::DecodeFailed
        | totpvault_qrimg::Error::NoText => "scan.screen_missing",
        _ => "scan.screen_failed",
    }
}

impl State {
    /// Start capturing after entering `Screen::Scan`. Called from a UI handler, never from
    /// `view`. When capture is not permitted (headless tests) or no device is available,
    /// the screen shows a clear reason; image entry lives on the add-account page.
    pub fn begin_scan(&mut self) {
        if !self.camera_allowed {
            self.scan.phase = ScanPhase::Error("scan.no_camera");
            return;
        }
        if !crate::camera::available() {
            self.scan.phase = ScanPhase::Error("scan.no_camera");
            return;
        }
        self.scan.phase = ScanPhase::Starting;
        self.scan
            .stop
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.scan
            .started
            .store(false, std::sync::atomic::Ordering::Relaxed);
        crate::camera::spawn(
            self.scan.preview.clone(),
            self.scan.latest.clone(),
            self.scan.stop.clone(),
            self.scan.started.clone(),
        );
    }

    /// Capture the whole desktop and decode a QR shown anywhere on it. Desktop only; the entry
    /// lives on the add-account page and is hidden on phones. Called from a UI handler, never
    /// from `view`.
    ///
    /// Two automatic passes, no area picker and no manual step. The first shot is taken with
    /// the window still on screen, so a code beside the app is recognised without moving
    /// anything. If that finds nothing, the window may be covering the code: the form says so,
    /// the window minimizes (it stays in the taskbar), a second shot is taken, and the window
    /// comes back with the result. Nothing is hidden and nothing looks like a restart.
    pub fn request_screen_scan(&mut self) {
        if !crate::screen::supported()
            || matches!(self.scan.phase, ScanPhase::Capturing | ScanPhase::Retrying)
        {
            return;
        }
        let Some(window) = self.window.clone() else {
            self.add.error = Some("scan.screen_unavailable");
            return;
        };
        if !self.screen_allowed {
            self.add.error = Some("scan.screen_unavailable");
            return;
        }
        self.add.error = None;
        // The add page has no camera, but stop anyway: a capture must never race a camera
        // result.
        self.stop_scan();
        self.scan
            .screen_cancel
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.scan.phase = ScanPhase::Capturing;

        let cancel = self.scan.screen_cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("qr-screen".into())
            .spawn(move || {
                use std::sync::atomic::Ordering;
                let capture_once = || {
                    crate::screen::capture()
                        .map_err(crate::screen::Error::i18n_key)
                        .and_then(|bytes| {
                            totpvault_qrimg::decode_screen_bytes(&bytes)
                                .map_err(screen_image_error_key)
                        })
                };
                let first = capture_once();
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let mut minimized = false;
                let result = match first {
                    Ok(text) => Ok(text),
                    Err("scan.screen_missing") => {
                        // The code may be behind this window. Say so before the window leaves
                        // the screen, then retry with the desktop uncovered.
                        window.update(|s: &mut State, tx: &mut rune::Tx| {
                            if s.screen == Screen::Add && s.scan.phase == ScanPhase::Capturing {
                                s.scan.phase = ScanPhase::Retrying;
                                tx.instant();
                            }
                        });
                        std::thread::sleep(std::time::Duration::from_millis(220));
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        window.minimize();
                        minimized = true;
                        std::thread::sleep(std::time::Duration::from_millis(320));
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        capture_once()
                    }
                    Err(other) => Err(other),
                };
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                window.update(move |s: &mut State, tx: &mut rune::Tx| {
                    s.finish_screen_scan(result, tx);
                });
                if minimized && !cancel.load(Ordering::Relaxed) {
                    window.open();
                }
            });
        if spawned.is_err() {
            self.scan.phase = ScanPhase::Idle;
            self.add.error = Some("scan.screen_failed");
        }
    }

    /// Land the outcome of a screen capture (already on the UI thread). A stale result —
    /// the user left the add form, or another capture superseded this one — is dropped.
    pub fn finish_screen_scan(&mut self, result: Result<String, &'static str>, tx: &mut rune::Tx) {
        if !matches!(self.scan.phase, ScanPhase::Capturing | ScanPhase::Retrying) {
            return;
        }
        if self.screen != Screen::Add {
            self.scan.phase = ScanPhase::Idle;
            tx.instant();
            return;
        }
        self.scan.phase = ScanPhase::Idle;
        match result {
            Ok(text) => {
                self.add.error = None;
                // One entry point, three accepted shapes: a single `otpauth://` account
                // fills the form, while this app's transfer code and a Google migration
                // payload each open their own preview.
                self.apply_add_qr(&text);
            }
            Err(key) => self.add.error = Some(key),
        }
        tx.instant();
    }

    /// Flip Starting→Live once the capture thread reports its first frame. Returns true
    /// only on that single transition, so idle frames keep costing nothing.
    pub fn poll_scan_started(&mut self) -> bool {
        if self.scan.phase == ScanPhase::Starting
            && self.scan.started.load(std::sync::atomic::Ordering::Relaxed)
        {
            self.scan.phase = ScanPhase::Live;
            return true;
        }
        false
    }

    /// Signal the capture thread to stop. Safe to call repeatedly; the thread clears the
    /// device when it notices. Idempotent and cheap enough for every navigation path.
    pub fn stop_scan(&mut self) {
        self.scan
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.scan
            .screen_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if self.scan.phase != ScanPhase::Idle {
            self.scan.phase = ScanPhase::Idle;
        }
    }

    /// Land a decode result from the capture thread. The QR payload is still untrusted text;
    /// each target re-parses it with its own strict parser so non-matching codes fail closed.
    /// Returns true when visible state changed (called from `poll`).
    pub fn take_scan_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.scan.latest.take() else {
            return false;
        };
        match result {
            Ok(text) => {
                self.scan.phase = ScanPhase::Found;
                self.apply_scan_text(&text);
            }
            Err(err) => {
                self.scan.phase = ScanPhase::Error(err.i18n_key());
            }
        }
        self.scan
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        tx.instant();
        true
    }

    /// Interpret one decoded QR string according to the active scan target, then navigate
    /// back to the originating screen. Shared by every QR entry so each path enforces the
    /// exact same strict parsing and fail-closed behaviour.
    pub fn apply_scan_text(&mut self, text: &str) {
        match self.scan.target {
            ScanTarget::AddAccount => self.apply_add_qr(text),
            ScanTarget::GoogleTransfer => {
                self.read_google_transfer(text);
                self.screen = Screen::ImportGoogle;
            }
            ScanTarget::VaultTransfer => {
                self.read_transfer(text);
                self.screen = Screen::ImportTransfer;
            }
        }
        self.scan
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Fill the add form from one decoded payload. The camera, the clipboard image and a
    /// picked image file all come through here. A single `otpauth://` URI opens the form;
    /// this app's `totpvault-transfer://` and Google's `otpauth-migration://` are routed to
    /// their own previews so multi-account codes are never dropped into one form.
    pub(crate) fn apply_add_qr(&mut self, text: &str) {
        let text = text.trim();
        if text.starts_with("otpauth-migration://") {
            self.read_google_transfer(text);
            self.screen = Screen::ImportGoogle;
            return;
        }
        if totpvault_vault::transfer::looks_like(text) {
            self.read_transfer(text);
            self.screen = Screen::ImportTransfer;
            return;
        }
        match totpvault_totp::parse_uri(text) {
            Ok(account) => {
                let plain = PlainRecord::from_account(&account);
                self.add.fill(&plain);
                self.add.scanned_secret = Some(plain.secret.clone());
                self.add.error = None;
            }
            Err(_) => self.add.error = Some("add.invalid"),
        }
        self.screen = Screen::Add;
    }

    /// Decode a QR from clipboard PNG bytes off the UI thread; the answer lands in `poll`.
    pub fn request_add_image(&mut self, png: Vec<u8>) {
        self.add_image_latest.request(png, move |bytes| {
            totpvault_qrimg::decode_bytes(&bytes).map_err(image_error_key)
        });
    }

    /// Decode a QR from a file the user picked, off the UI thread and only up to the codec's
    /// own size limit; the dialog answer itself never reads the file on the UI thread.
    pub fn request_add_image_file(&mut self, handle: rune::FileHandle) {
        self.add_image_latest.request(handle, move |handle| {
            if handle
                .size()
                .is_some_and(|n| n > totpvault_qrimg::MAX_IMAGE_BYTES as u64)
            {
                return Err("add.image_too_big");
            }
            let bytes = handle.read_bytes().map_err(|_| "scan.invalid")?;
            totpvault_qrimg::decode_bytes(&bytes).map_err(image_error_key)
        });
    }

    /// Called from `poll`: an image decode finished. Dropped when the form is no longer on
    /// screen, so an answer that arrives late never pulls the user back or edits elsewhere.
    pub fn take_add_image_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.add_image_latest.take() else {
            return false;
        };
        if self.screen != Screen::Add {
            return false;
        }
        match result {
            Ok(text) => self.apply_add_qr(&text),
            Err(key) => {
                self.add.error = Some(key);
                self.screen = Screen::Add;
            }
        }
        tx.instant();
        true
    }
}
