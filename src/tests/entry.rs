use super::*;

#[test]
fn add_flow_creates_a_valid_account() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "nav/add");
    assert_eq!(r.state.screen, Screen::Add);
    r.state.add.name = rune::TextEdit::new("new@example.com");
    r.state.add.issuer = rune::TextEdit::new("Example");
    r.state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXQ");
    settle(&mut r);
    tap(&mut r, "add/save");
    assert_eq!(r.state.screen, Screen::Codes);
    assert_eq!(r.state.entries.len(), 4);
}

#[test]
fn add_without_a_name_reports_the_missing_name() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "nav/add");
    // Valid 32-byte Base32 key: the secret is fine, only the name is missing.
    r.state.add.secret =
        rune::TextEdit::new("2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q");
    settle(&mut r);
    tap(&mut r, "add/save");
    assert_eq!(r.state.screen, Screen::Add);
    assert_eq!(r.state.add.error, Some("add.name_required"));
    assert_eq!(r.state.entries.len(), 3, "nothing was added");
    let name = r.presented("add/name").unwrap().0;
    let issuer = r.presented("add/issuer").unwrap().0;
    let notice = r.presented("add/notice").expect("the notice is shown").0;
    assert!(
        issuer[1] < name[1],
        "the issuer row comes first, as on the codes list"
    );
    assert!(notice[1] > name[1] + name[3] - 1.0, "under the name field");
}

const IMAGE_URI: &str =
    "otpauth://totp/Example:alice%40example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example";

/// A screenshot on the clipboard decodes off the UI thread and fills the form; a clipboard
/// without an image reports that in the form's own notice instead of silently doing nothing.
#[test]
fn clipboard_image_fills_the_add_form() {
    let image = rune::ClipboardImage::from_png(qr_png(IMAGE_URI)).unwrap();
    let board = rune::clipboard::memory();
    board.set_content(rune::ClipboardContent::new("").with_image(image));

    let mut r = rt(State::with_fixtures());
    r.use_clipboard(&board);
    tap(&mut r, "nav/add");
    tap(&mut r, "add/from-clipboard");
    for _ in 0..120 {
        r.frame(1.0 / 60.0);
        if !r.state.add.secret.text.is_empty() {
            break;
        }
    }
    assert_eq!(r.state.screen, Screen::Add);
    assert_eq!(r.state.add.name.text, "alice@example.com");
    assert_eq!(r.state.add.issuer.text, "Example");
    assert_eq!(r.state.add.secret.text, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    assert_eq!(r.state.add.error, None);

    let text_only = rune::clipboard::memory();
    text_only.set_text("no image here");
    let mut r = rt(State::with_fixtures());
    r.use_clipboard(&text_only);
    tap(&mut r, "nav/add");
    tap(&mut r, "add/from-clipboard");
    for _ in 0..60 {
        r.frame(1.0 / 60.0);
        if r.state.add.error.is_some() {
            break;
        }
    }
    assert_eq!(r.state.screen, Screen::Add, "the form stays put");
    assert_eq!(r.state.add.error, Some("scan.qr_missing"));
}

/// Picking an image file goes through the file dialog and the same decoder, so a chosen
/// screenshot works where no camera exists.
#[test]
fn picked_image_file_fills_the_add_form() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "nav/add");
    tap(&mut r, "add/from-file");
    assert!(
        r.file_dialog_handles(),
        "the picker must allow platform-neutral handles"
    );
    r.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
        "qr.png",
        qr_png(IMAGE_URI),
    )))
    .unwrap();
    for _ in 0..120 {
        r.frame(1.0 / 60.0);
        if !r.state.add.secret.text.is_empty() {
            break;
        }
    }
    assert_eq!(r.state.add.name.text, "alice@example.com");
    assert_eq!(r.state.add.secret.text, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
}

#[test]
fn duplicate_secret_gets_its_own_notice() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "nav/add");
    r.state.add.name = rune::TextEdit::new("GitHub copy");
    r.state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    settle(&mut r);
    tap(&mut r, "add/save");
    assert_eq!(r.state.screen, Screen::Add);
    assert_eq!(r.state.add.error, Some("add.duplicate"));
    assert_eq!(r.state.entries.len(), 3, "nothing was added");
}

/// The secret is the record identity: adding one that is in the trash brings the
/// same record back instead of minting a second one with its own id.
#[test]
fn readding_a_trashed_secret_restores_the_same_record() {
    let mut state = State::with_fixtures();
    let key = fixture_key(1);
    state.soft_delete(&key, 0.0);
    let before = state.entries.len();
    state.add.name = rune::TextEdit::new("AWS again");
    state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
    assert_eq!(state.add_entry(), Ok(()));
    assert_eq!(state.entries.len(), before, "one secret is one record");
    let restored = state.entries.iter().find(|e| e.key == key).unwrap();
    assert!(restored.is_active());
    assert!(restored.dirty);
    assert_eq!(restored.plain.name, "AWS again");
}

/// A QR/photo import is authoritative: a duplicate secret overwrites the existing
/// account instead of stopping on the duplicate notice.
#[test]
fn a_scanned_duplicate_overwrites_the_existing_account() {
    let mut state = State::with_fixtures();
    let key = fixture_key(0);
    let before = state.entries.len();
    let imported = totpvault_vault::v2::PlainRecord {
        name: "GitHub imported".into(),
        issuer: "Imported".into(),
        secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
        digits: 8,
        period: 30,
        algorithm: "SHA1".into(),
    };
    state.add.fill(&imported);
    // What `apply_add_qr` records when the payload came from a code.
    state.add.scanned_secret = Some(imported.secret.clone());
    assert_eq!(state.add_entry(), Ok(()));
    assert_eq!(
        state.entries.len(),
        before,
        "an import updates, it does not append"
    );
    let updated = state.entries.iter().find(|e| e.key == key).unwrap();
    assert_eq!(updated.plain.name, "GitHub imported");
    assert_eq!(updated.plain.digits, 8);
    assert!(updated.dirty);
}

#[test]
fn an_added_account_is_keyed_by_its_secret() {
    let mut state = State::with_fixtures();
    state.add.name = rune::TextEdit::new("new@example.com");
    state.add.secret = rune::TextEdit::new("MFRGGZDFMZTWQ2LKMFRGGZDFMZTWQ2LK");
    assert_eq!(state.add_entry(), Err("add.duplicate"));
    state.add.secret =
        rune::TextEdit::new("2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q");
    assert_eq!(state.add_entry(), Ok(()));
    let added = state.entries.last().unwrap();
    assert_eq!(
        added.key,
        totpvault_vault::v2::account_key(
            "2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q"
        )
    );
}

#[test]
fn delete_goes_to_trash_and_undo_restores() {
    let mut r = rt(State::with_fixtures());
    let key = fixture_key(1);
    r.state.soft_delete(&key, 0.0);
    settle(&mut r);
    assert_eq!(r.state.visible().len(), 2);
    assert_eq!(r.state.trashed().len(), 1);
    tap(&mut r, "toast/undo");
    assert_eq!(r.state.trashed().len(), 0);
    assert_eq!(r.state.visible().len(), 3);
}

/// The toast a restore shows expires on the window clock. Stamped with the wall
/// clock its deadline was decades away and it stayed on screen forever.
#[test]
fn the_restore_toast_expires() {
    let mut r = rt(State::with_fixtures());
    let key = fixture_key(1);
    r.state.soft_delete(&key, 0.0);
    r.state.screen = Screen::Trash;
    settle(&mut r);
    tap(&mut r, &format!("trash/{key}/restore"));
    assert_eq!(r.state.screen, Screen::Codes);
    assert!(r.state.toast.is_some(), "restoring announces itself");

    for _ in 0..300 {
        r.frame(1.0 / 60.0);
    }
    assert!(r.state.toast.is_none(), "the toast goes away on its own");
}

/// The edit form's key is the account's identity: it is disabled, so a press takes no
/// focus or caret and a paste cannot change it.
#[test]
fn the_edit_key_takes_no_focus_or_paste() {
    let mut state = State::with_fixtures();
    scene_edit(&mut state);
    let before = state.add.secret.text.clone();
    let mut r = rt(state);
    tap(&mut r, "add/secret");
    r.paste("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
    settle(&mut r);
    assert!(
        !r.state.add.secret.focused,
        "the disabled key takes no focus"
    );
    assert_eq!(r.state.add.secret.text, before);
}
