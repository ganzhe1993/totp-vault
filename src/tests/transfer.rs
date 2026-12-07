use super::*;

/// The same-app branch is plaintext: full records, no container, no key prompt.
#[test]
fn same_app_transfer_is_plaintext_and_carries_every_field() {
    let mut state = State::with_fixtures();
    state.entries[0].plain.period = 60;
    state.screen = Screen::Backup;
    let mut r = rt(state);
    assert!(
        r.find("backup/qr").is_none(),
        "nothing shown before the export"
    );

    tap(&mut r, "backup/same-export");

    assert!(!r.state.transfer.qr_frames.is_empty(), "frames built");
    assert!(r.find("backup/qr").is_some(), "QR presented");
    assert!(
        r.find("backup/recovery-key").is_none(),
        "no recovery key exists"
    );
    assert!(r.find("backup/transfer").is_some());

    let frame = r.state.transfer.qr_frames[0].clone();
    let batch = totpvault_vault::transfer::parse_uri(&frame).unwrap();
    let expected: Vec<_> = r
        .state
        .entries
        .iter()
        .filter(|e| e.is_active())
        .map(|e| e.plain.clone())
        .collect();
    assert_eq!(batch.accounts, expected, "every field travels");
}

#[test]
fn transfer_frames_page_with_pointer_and_keyboard() {
    let mut state = State::with_fixtures();
    scene_backup_qr_multi(&mut state);
    let mut r = rt(state);
    assert!(r.find("backup/qr").is_some());
    assert!(
        r.state.transfer.qr_frames.len() > 1,
        "long labels split the slideshow"
    );

    tap(&mut r, "backup/qr-next");
    assert_eq!(r.state.transfer.qr_index, 1);
    tap(&mut r, "backup/qr-prev");
    assert_eq!(r.state.transfer.qr_index, 0);
    r.key(KeyEvent {
        key: Key::Right,
        mods: Default::default(),
    });
    r.frame(1.0 / 60.0);
    settle(&mut r);
    assert_eq!(r.state.transfer.qr_index, 1);
}

/// A sideways drag on the symbol turns it exactly as the ‹ › buttons do, and a short
/// nudge springs back so a press meant for a screenshot never changes the frame.
#[test]
fn dragging_the_transfer_symbol_pages_the_frames() {
    let mut state = State::with_fixtures();
    scene_backup_qr_multi(&mut state);
    let mut r = rt(state);
    assert!(r.state.transfer.qr_frames.len() > 1);

    drag_symbol(&mut r, "backup/qr", -90.0);
    assert_eq!(r.state.transfer.qr_index, 1, "leftward drag turns forward");
    assert!(
        r.state.transfer.qr_drag.is_none(),
        "the release recentres the symbol"
    );

    drag_symbol(&mut r, "backup/qr", 90.0);
    assert_eq!(r.state.transfer.qr_index, 0, "rightward drag turns back");
    assert!(r.state.transfer.qr_drag.is_none());

    drag_symbol(&mut r, "backup/qr", -20.0);
    assert_eq!(
        r.state.transfer.qr_index, 0,
        "a short drag springs back without paging"
    );
}

/// The symbol owns only the horizontal axis: a vertical finger pans the page, and its
/// release must not turn the symbol.
#[test]
fn a_vertical_touch_on_the_transfer_symbol_does_not_page_it() {
    let mut state = State::with_fixtures();
    scene_backup_qr_multi(&mut state);
    let mut r = rt(state);
    r.settle_all();
    let (x, y) = r.find("backup/qr").expect("the symbol");
    r.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    r.frame(1.0 / 60.0);
    for i in 1..=6 {
        r.touch(
            1,
            rune::TouchPhase::Moved,
            x + 4.0 * i as f32,
            y - 25.0 * i as f32,
            i as f64 * 0.01,
        );
        r.frame(1.0 / 60.0);
    }
    r.touch(1, rune::TouchPhase::Ended, x + 24.0, y - 150.0, 0.07);
    settle(&mut r);

    assert_eq!(
        r.state.transfer.qr_index, 0,
        "a vertical drag pages nothing"
    );
    assert!(r.state.transfer.qr_drag.is_none());
}

/// Nothing about the same-app code is encrypted: parsing it requires no secret.
#[test]
fn a_same_app_transfer_needs_no_key() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Backup;
    let mut r = rt(state);
    tap(&mut r, "backup/same-export");
    let frame = r.state.transfer.qr_frames[0].clone();
    let batch = totpvault_vault::transfer::parse_uri(&frame).unwrap();
    assert_eq!(batch.accounts.len(), r.state.entries.len());
    assert!(r.find("backup/key-required").is_none());
}

/// The other branch emits Google's plaintext migration format, wired through the UI.
#[test]
fn google_branch_builds_a_plaintext_migration_code() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Backup;
    let mut r = rt(state);
    tap(&mut r, "backup/google-export");
    assert!(
        r.state.transfer.google_export.qr.is_some(),
        "a Google code is presented"
    );
    assert!(r.find("backup/google").is_some());
    assert!(
        r.find("backup/qr").is_none(),
        "the other branch is not shown"
    );
    let uri = &r.state.transfer.google_export.batches[0].uri;
    let parsed = totpvault_totp::parse_migration_uri(uri).unwrap();
    assert_eq!(parsed.accounts.len(), 3);
}

/// Generating one branch's code closes the other: one symbol on screen, and only one
/// set of plaintext seeds held in state.
#[test]
fn generating_one_transfer_code_closes_the_other() {
    let mut state = State::with_fixtures();
    state.screen = Screen::Backup;
    let mut r = rt(state);
    settle(&mut r);

    tap(&mut r, "backup/same-export");
    settle(&mut r);
    assert!(r.find("backup/qr").is_some(), "the app symbol is shown");
    assert!(
        r.find("backup/google").is_none(),
        "the Google branch has no symbol"
    );

    tap(&mut r, "backup/google-export");
    settle(&mut r);
    assert!(r.find("backup/google").is_some());
    assert!(
        r.find("backup/qr").is_none(),
        "the app symbol is closed by the Google code"
    );
    assert!(
        r.state.transfer.qr_frames.is_empty(),
        "the app payload is dropped, not just hidden"
    );

    tap(&mut r, "backup/same-export");
    settle(&mut r);
    assert!(r.find("backup/qr").is_some());
    assert!(
        r.state.transfer.google_export.batches.is_empty(),
        "the Google payload is dropped, not just hidden"
    );
}

/// Every page of one export fills the same square as the card's other children, so
/// paging does not resize the symbol or move the pager.
#[test]
fn every_transfer_page_uses_the_same_square() {
    let mut state = State::with_fixtures();
    scene_backup_qr_multi(&mut state);
    let mut r = rt(state);
    r.settle_all();
    let first = r.presented("backup/qr").expect("the first symbol").0;
    assert!(
        (first[2] - first[3]).abs() < 0.5,
        "the tile is square: {first:?}"
    );
    assert!(
        first[2] > 300.0,
        "the tile fills the card, like the button above it: {first:?}"
    );

    r.state.step_transfer_qr(1);
    r.invalidate();
    r.settle_all();
    let second = r.presented("backup/qr").expect("the second symbol").0;
    assert!(
        first
            .iter()
            .zip(second.iter())
            .all(|(a, b)| (a - b).abs() < 0.5),
        "page 2 must land where page 1 was: {first:?} vs {second:?}"
    );
}

/// Importing a same-app code keeps a period Google's format cannot carry.
#[test]
fn transfer_import_preserves_period() {
    let mut state = State::with_fixtures();
    let mut records: Vec<_> = state.entries.iter().map(|e| e.plain.clone()).collect();
    records[0].period = 60;
    let uri = totpvault_vault::transfer::build(&records).unwrap().batches[0].clone();

    state.entries.clear();
    state.read_transfer(&uri);
    assert_eq!(state.transfer.import.accounts, records);
    assert_eq!(state.import_transfer_accounts(), records.len());
    let imported = state
        .entries
        .iter()
        .find(|e| e.key == totpvault_vault::v2::account_key(&records[0].secret))
        .unwrap();
    assert_eq!(imported.plain.period, 60);
}

/// Duplicate secrets inside one batch are dropped before the preview, so a repeated
/// account is not counted twice.
#[test]
fn transfer_import_drops_duplicates_in_one_batch() {
    let mut state = State::with_fixtures();
    let record = state.entries[0].plain.clone();
    let uri = totpvault_vault::transfer::build(&[record.clone(), record.clone()])
        .unwrap()
        .batches[0]
        .clone();
    state.entries.clear();
    state.read_transfer(&uri);
    assert_eq!(state.transfer.import.accounts.len(), 1);
    assert_eq!(state.transfer.import.skipped_duplicate, 1);
}

/// The secret field takes a Base32 key or a pasted otpauth URI: a URI unpacks into the
/// name/issuer fields so the user reviews what will actually be saved.
#[test]
fn pasting_a_uri_unpacks_it_into_the_add_form() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "nav/add");
    tap(&mut r, "add/secret");
    r.paste("otpauth://totp/Example:alice@example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXQ&issuer=Example");
    settle(&mut r);
    assert_eq!(r.state.add.secret.text, "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXQ");
    assert_eq!(r.state.add.name.text, "alice@example.com");
    assert_eq!(r.state.add.issuer.text, "Example");
    assert_eq!(r.state.add.error, None);
    tap(&mut r, "add/save");
    assert_eq!(r.state.screen, Screen::Codes);
    assert_eq!(r.state.entries.len(), 4);
}

/// A transfer is an account transfer: trash and permanent markers never travel in it.
#[test]
fn transfer_excludes_trash_and_purged_records() {
    let (mut state, dir) = fresh_gated_state("transfer-active-only");
    state.add.name = rune::TextEdit::new("keep@example.com");
    state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    state.add_entry().unwrap();
    state.add.name = rune::TextEdit::new("gone@example.com");
    state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
    state.add_entry().unwrap();
    state.persist().unwrap();
    let gone = state
        .entries
        .iter()
        .find(|e| e.plain.name == "gone@example.com")
        .unwrap()
        .key
        .clone();
    state.soft_delete(&gone, 0.0);
    state.purge(&gone);
    state.persist().unwrap();

    assert!(state.build_transfer_export());
    let frames = state.transfer.qr_frames.clone();
    assert_eq!(frames.len(), 1);
    let batch = totpvault_vault::transfer::parse_uri(&frames[0]).unwrap();
    assert_eq!(
        batch.accounts.len(),
        1,
        "only the active account is exported"
    );
    assert_eq!(batch.accounts[0].name, "keep@example.com");
    let _ = std::fs::remove_dir_all(dir);
}
