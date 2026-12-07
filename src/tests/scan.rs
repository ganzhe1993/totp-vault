use super::*;

#[test]
fn google_transfer_previews_before_it_writes_anything() {
    let (mut state, _dir) = fresh_gated_state("google-preview");
    let before = state.entries.len();
    state.read_google_transfer(GOOGLE_SAMPLE_URI);
    assert_eq!(state.transfer.google_import.accounts.len(), 1);
    assert_eq!(
        state.entries.len(),
        before,
        "a scan must not add accounts by itself"
    );
    assert!(state.transfer.google_import.error.is_none());
}

#[test]
fn google_transfer_rejects_bad_images_and_keeps_the_vault_intact() {
    let (mut state, _dir) = fresh_gated_state("google-bad");
    let before = state.entries.len();
    state.read_google_transfer("otpauth://totp/x?secret=JBSWY3DPEB3W64TMMQ");
    assert_eq!(state.transfer.google_import.error, Some("google.invalid"));
    assert!(state.transfer.google_import.accounts.is_empty());
    assert_eq!(state.entries.len(), before);
}

#[test]
fn google_transfer_imports_accounts_and_overwrites_a_second_scan() {
    let (mut state, _dir) = fresh_gated_state("google-import");
    let before = state.entries.len();
    state.read_google_transfer(GOOGLE_SAMPLE_URI);
    assert_eq!(state.import_google_accounts(), 1);
    assert_eq!(state.entries.len(), before + 1);
    let added = state.entries.last().unwrap().clone();
    assert_eq!(added.plain.name, "alice@google.com");
    assert_eq!(added.plain.issuer, "Example");
    assert!(added.dirty, "the new record must be written on persist");
    // The secret is the identity: re-scanning the same code refreshes that one
    // record instead of adding a second one (and the count still reports it).
    state.read_google_transfer(GOOGLE_SAMPLE_URI);
    assert_eq!(state.import_google_accounts(), 1);
    assert_eq!(
        state.entries.len(),
        before + 1,
        "the duplicate overwrote the same record"
    );
    state.persist().unwrap();
    // A fresh unlock sees exactly the imported account.
    let mut reopened = State::with_fixtures_at(state.prefs_path.clone());
    reopened.vault_path = state.vault_path.clone();
    reopened.key_store = state.key_store.clone();
    reopened.gate.platform = model::PlatformGate::Present;
    assert!(
        open_with_os(&mut reopened),
        "{:?}",
        reopened.gate.auth_error
    );
    assert!(reopened
        .entries
        .iter()
        .any(|e| e.plain.name == "alice@google.com"));
}

#[test]
fn google_transfer_locks_discard_pending_seeds() {
    let (mut state, _dir) = fresh_gated_state("google-lock");
    state.read_google_transfer(GOOGLE_SAMPLE_URI);
    assert!(!state.transfer.google_import.accounts.is_empty());
    state.lock();
    assert!(state.transfer.google_import.accounts.is_empty());
}

#[test]
fn google_import_screen_paste_and_confirm_end_to_end() {
    let (mut state, _dir, _rk) = state_with_vault("google-ui", 0);
    state.screen = Screen::ImportGoogle;
    state.read_google_transfer(GOOGLE_SAMPLE_URI);
    let mut r = rt(state);
    assert!(r.find("google/paste").is_some());
    assert!(r.find("google/preview").is_some());
    tap(&mut r, "google/import");
    assert_eq!(
        r.state.entries.len(),
        1,
        "the confirm button must write the preview"
    );
    assert_eq!(r.state.screen, Screen::Codes);
    assert!(r.state.toast.is_some());
}

// ---- camera QR scan ----------------------------------------------------------------

#[test]
fn scanning_headless_degrades_without_opening_a_device() {
    // fixtures have camera_allowed = false: the camera screen must degrade, not panic.
    let mut state = State::with_fixtures();
    state.open_scan(crate::model::ScanTarget::AddAccount);
    assert_eq!(state.screen, Screen::Scan);
    assert_eq!(
        state.scan.phase,
        crate::model::ScanPhase::Error("scan.no_camera")
    );
    let r = rt(state);
    assert!(
        r.find("scan/preview").is_some(),
        "the preview panel always renders"
    );
    assert!(
        r.find("scan/preview-empty").is_some(),
        "a degraded scan shows the empty preview"
    );
    assert!(
        r.find("scan/from-image").is_none(),
        "the image picker lives on the add-account page, not the scan screen"
    );
}

#[test]
fn camera_hit_fills_the_add_form_and_fails_closed_on_garbage() {
    let mut state = State::with_fixtures();
    state.open_scan(crate::model::ScanTarget::AddAccount);
    state.apply_scan_text(
        "otpauth://totp/Example:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example",
    );
    assert_eq!(
        state.screen,
        Screen::Add,
        "a good URI lands on the prefilled form"
    );
    assert_eq!(state.add.name.text, "alice@example.com");
    assert_eq!(state.add.issuer.text, "Example");
    assert_eq!(state.add.error, None);

    // A Google export code is recognised from the same add-account scan and goes to its
    // preview screen: many seeds must never be written without confirmation.
    let mut google = State::with_fixtures();
    google.open_scan(crate::model::ScanTarget::AddAccount);
    google.apply_scan_text(GOOGLE_SAMPLE_URI);
    assert_eq!(google.screen, Screen::ImportGoogle);
    assert!(!google.transfer.google_import.accounts.is_empty());

    // A different, non-matching code must not leak into the form.
    let mut bad = State::with_fixtures();
    bad.open_scan(crate::model::ScanTarget::AddAccount);
    bad.apply_scan_text("https://example.com/not-a-code");
    assert_eq!(bad.screen, Screen::Add);
    assert_eq!(bad.add.error, Some("add.invalid"));
}

/// The add-account scanner must tell this app's plaintext transfer code apart from
/// Google's migration code and from a single provisioning URI.
#[test]
fn add_page_distinguishes_app_transfer_google_and_single_codes() {
    let records: Vec<_> = State::with_fixtures()
        .entries
        .iter()
        .map(|e| e.plain.clone())
        .collect();
    let transfer_uri = totpvault_vault::transfer::build(&records).unwrap().batches[0].clone();

    let mut app = State::with_fixtures();
    app.open_scan(crate::model::ScanTarget::AddAccount);
    app.apply_scan_text(&transfer_uri);
    assert_eq!(app.screen, Screen::ImportTransfer);
    assert_eq!(app.transfer.import.accounts, records);
    assert_eq!(app.transfer.import.error, None);

    let mut google = State::with_fixtures();
    google.open_scan(crate::model::ScanTarget::AddAccount);
    google.apply_scan_text(GOOGLE_SAMPLE_URI);
    assert_eq!(google.screen, Screen::ImportGoogle);
    assert!(!google.transfer.google_import.accounts.is_empty());

    let mut single = State::with_fixtures();
    single.open_scan(crate::model::ScanTarget::AddAccount);
    single.apply_scan_text(
        "otpauth://totp/Example:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example",
    );
    assert_eq!(single.screen, Screen::Add);
    assert_eq!(single.add.name.text, "alice@example.com");
}

/// A targeted scan of the wrong format fails closed on its own preview, rather than
/// silently importing the other app's payload.
#[test]
fn transfer_and_google_targets_do_not_cross_import() {
    let records: Vec<_> = State::with_fixtures()
        .entries
        .iter()
        .map(|e| e.plain.clone())
        .collect();
    let transfer_uri = totpvault_vault::transfer::build(&records).unwrap().batches[0].clone();

    let mut app = State::with_fixtures();
    app.open_scan(crate::model::ScanTarget::VaultTransfer);
    app.apply_scan_text(GOOGLE_SAMPLE_URI);
    assert_eq!(app.screen, Screen::ImportTransfer);
    assert_eq!(app.transfer.import.error, Some("transfer.invalid"));

    let mut google = State::with_fixtures();
    google.open_scan(crate::model::ScanTarget::GoogleTransfer);
    google.apply_scan_text(&transfer_uri);
    assert_eq!(google.screen, Screen::ImportGoogle);
    assert_eq!(google.transfer.google_import.error, Some("google.invalid"));
}

#[test]
fn camera_hit_routes_google_targets_to_their_preview() {
    let mut a = State::with_fixtures();
    a.open_scan(crate::model::ScanTarget::GoogleTransfer);
    a.apply_scan_text(GOOGLE_SAMPLE_URI);
    assert_eq!(
        a.screen,
        Screen::ImportGoogle,
        "Google code goes to its preview"
    );
    assert!(!a.transfer.google_import.accounts.is_empty());

    // The Google target accepts migration payloads only; a single account URI fails
    // closed instead of being imported through the wrong path.
    let mut b = State::with_fixtures();
    b.open_scan(crate::model::ScanTarget::GoogleTransfer);
    b.apply_scan_text("otpauth://totp/x?secret=JBSWY3DPEB3W64TMMQ");
    assert_eq!(b.screen, Screen::ImportGoogle);
    assert_eq!(b.transfer.google_import.error, Some("google.invalid"));
    assert!(b.transfer.google_import.accounts.is_empty());
}

/// Desktop only: one press starts the automatic capture. Headless runs must never reach
/// for the portal or a screenshot tool; they explain on the add form instead.
#[test]
fn screen_scan_is_a_desktop_option_and_never_runs_headless() {
    if !crate::screen::supported() {
        return;
    }
    let mut state = State::with_fixtures();
    state.screen = Screen::Add;
    let mut r = rt(state);
    assert!(
        r.find("add/from-screen").is_some(),
        "desktop entry is visible"
    );
    tap(&mut r, "add/from-screen");
    assert_eq!(r.state.add.error, Some("scan.screen_unavailable"));
    assert_eq!(r.state.screen, Screen::Add);
}

/// Both automatic steps are visible on the form: the first shot, then the retry that moves
/// the window aside when the code was covered.
#[test]
fn the_screen_scan_shows_each_step_on_the_form() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Add;
    state.scan.phase = crate::model::ScanPhase::Capturing;
    let mut r = rt(state);
    let [_, y, _, h] = r.presented("add/screen-hint").unwrap().0;
    assert!(y > 0.0 && h > 0.0, "the capturing step is on the form");

    r.update(|s, tx| {
        s.scan.phase = crate::model::ScanPhase::Retrying;
        tx.instant();
    });
    r.frame(0.0);
    settle(&mut r);
    assert!(
        r.presented("add/screen-hint").is_some(),
        "the retry step replaces the first one"
    );
    assert_eq!(r.state.screen, Screen::Add);
}

/// A screen hit goes through the same strict parser as a camera frame, so a non-TOTP QR on
/// the desktop fails closed instead of filling the form.
#[test]
fn a_screen_hit_fills_the_add_form_and_rejects_garbage() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Add;
    state.scan.phase = crate::model::ScanPhase::Capturing;
    let mut r = rt(state);
    r.update(|s, tx| {
        s.finish_screen_scan(
            Ok("otpauth://totp/Example:alice?secret=JBSWY3DPEHPK3PXP&issuer=Example".into()),
            tx,
        )
    });
    r.frame(0.0);
    assert_eq!(r.state.screen, Screen::Add);
    assert_eq!(r.state.add.name.text, "alice");

    let mut bad = State::with_fixtures();
    bad.screen = Screen::Add;
    // A result that lands after the retry started must still be accepted.
    bad.scan.phase = crate::model::ScanPhase::Retrying;
    let mut r = rt(bad);
    r.update(|s, tx| s.finish_screen_scan(Ok("https://example.com".into()), tx));
    r.frame(0.0);
    assert_eq!(r.state.add.error, Some("add.invalid"));
    assert_eq!(r.state.screen, Screen::Add);
}

/// The same screen entry also accepts a Google Authenticator multi-account transfer code,
/// which opens the preview instead of filling the single-account form.
#[test]
fn a_screen_hit_opens_the_google_preview_for_a_migration_code() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Add;
    state.scan.phase = crate::model::ScanPhase::Capturing;
    let mut r = rt(state);
    r.update(|s, tx| s.finish_screen_scan(Ok(GOOGLE_SAMPLE_URI.into()), tx));
    r.frame(0.0);
    assert_eq!(r.state.screen, Screen::ImportGoogle);
    assert!(!r.state.transfer.google_import.accounts.is_empty());
}

/// A failed screen capture explains itself on the add form and stays there.
#[test]
fn a_failed_screen_capture_explains_itself() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Add;
    state.scan.phase = crate::model::ScanPhase::Capturing;
    let mut r = rt(state);
    r.update(|s, tx| s.finish_screen_scan(Err("scan.screen_missing"), tx));
    r.frame(0.0);
    assert_eq!(r.state.add.error, Some("scan.screen_missing"));
    assert_eq!(r.state.screen, Screen::Add);
}

#[test]
fn leaving_the_scan_screen_stops_the_capture_session() {
    let mut state = State::with_fixtures();
    state.open_scan(crate::model::ScanTarget::AddAccount);
    // Simulate the thread having started even though capture is disabled in tests.
    state
        .scan
        .stop
        .store(false, std::sync::atomic::Ordering::Relaxed);
    state.go(Screen::Codes);
    assert!(state.scan.stop.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(state.scan.phase, crate::model::ScanPhase::Idle);
}
