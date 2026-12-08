use super::*;

pub fn add(s: &State, t: &AppTheme, k: &Kit, editing: bool) -> El {
    let header = ui::header(
        s,
        t,
        if editing {
            i18n::t("edit.title")
        } else {
            i18n::t("add.title")
        },
        None,
    );
    // A missing name is not a bad secret: say so under the field that is actually empty.
    let name_required = s.add.error == Some("add.name_required");
    let error = s
        .add
        .error
        .filter(|key| *key != "add.name_required")
        .map(i18n::t);
    let save_key = if editing { "edit/save" } else { "add/save" };
    // The first field takes a Base32 key or a pasted otpauth URI: a URI unpacks itself into
    // the name/issuer fields the moment it parses, so the form shows what will be saved.
    // While editing, the key is the account's identity and must not change: the field is
    // disabled, so it takes no focus, caret or selection, skips Tab and dims itself. Pressing
    // it and getting nothing is the cue. Re-adding an account with a different key is the add
    // flow's job, not the editor's.
    let secret_input = TextInput::new(&s.add.secret)
        .placeholder(i18n::t("add.secret"))
        .width(None)
        .height(metrics::FIELD_H)
        .on_edit(|s: &mut State| &mut s.add.secret);
    let secret_input = if editing {
        secret_input.disabled(true)
    } else {
        secret_input.on_change(|s: &mut State, _tx: &mut Tx| {
            s.add.absorb_uri();
        })
    };
    let secret = Field::new()
        .label(i18n::t("add.secret"))
        .control(secret_input.build(k).key("add/secret"))
        .build(k);
    let name = ui::labelled(
        k,
        i18n::t("add.name"),
        ui::input::<State, _>(
            k,
            "add/name",
            &s.add.name,
            |s: &mut State| &mut s.add.name,
            i18n::t("add.name"),
            false,
        ),
    );
    let issuer = ui::labelled(
        k,
        i18n::t("add.issuer"),
        ui::input::<State, _>(
            k,
            "add/issuer",
            &s.add.issuer,
            |s: &mut State| &mut s.add.issuer,
            i18n::t("add.issuer"),
            false,
        ),
    );
    let mut items = vec![secret, issuer, name];
    if name_required {
        items.push(ui::notice(t, i18n::t("add.name_required")).key("add/notice"));
    }
    if let Some(err) = error {
        items.push(ui::notice(t, err).key("add/notice"));
    }
    // The screen scan runs off-thread and may move the window out of the way. Keep its step
    // on the form so the wait has a visible reason and the retry never looks like a restart.
    let screen_step = match s.scan.phase {
        ScanPhase::Capturing => Some("scan.capturing"),
        ScanPhase::Retrying => Some("scan.screen_retry"),
        _ => None,
    };
    if let Some(key) = screen_step {
        items.push(ui::status(t, i18n::t(key)).key("add/screen-hint"));
    }
    if !editing {
        let mut import = col()
            .w_full()
            .gap(metrics::n(4))
            .pt(metrics::n(4))
            .child(ui::section(t, i18n::t("add.import_section")));
        // Desktop only: a screenshot lands on the clipboard. On a phone the screenshot goes
        // to the photo library and "choose an image file" is the expected path, so this
        // button would mostly answer "no QR image on the clipboard".
        if !s.mobile {
            import = import.child(ui::secondary_tx(
                t,
                Some(icons::clipboard(18.0, t.muted)),
                i18n::t("add.from_clipboard"),
                "add/from-clipboard",
                |_s: &mut State, tx: &mut rune::Tx| {
                    tx.read_clipboard(|s: &mut State, content, tx| {
                        let Some(png) = content.image().map(|img| img.png().to_vec()) else {
                            s.add.error = Some("scan.qr_missing");
                            tx.instant();
                            return;
                        };
                        s.request_add_image(png);
                        tx.instant();
                    });
                },
            ));
        }
        import = import.child(ui::secondary_tx(
            t,
            Some(icons::picture(18.0, t.muted)),
            i18n::t("add.from_file"),
            "add/from-file",
            |_s: &mut State, tx: &mut rune::Tx| {
                let options = rune::FileDialogOptions {
                    title: i18n::t("add.from_file").to_string(),
                    ..Default::default()
                }
                .filter(i18n::t("add.images"), &["png", "jpg", "jpeg"]);
                tx.pick_file(options, |s: &mut State, result, tx| match result {
                    Ok(Some(handle)) => {
                        s.request_add_image_file(handle);
                        tx.instant();
                    }
                    Ok(None) => {}
                    Err(_) => {
                        s.add.error = Some("add.image_dialog");
                        tx.instant();
                    }
                });
            },
        ));
        // Desktop only: phones have no other display to capture, so the option is hidden
        // there. The handler accepts both a single-account URI and a Google migration code.
        if crate::screen::supported() {
            import = import.child(ui::secondary_tx(
                t,
                Some(icons::screen(18.0, t.muted)),
                i18n::t("scan.from_screen"),
                "add/from-screen",
                |s: &mut State, tx: &mut rune::Tx| {
                    // One press runs the whole flow: capture, decode, fill. No picker and no
                    // second confirmation.
                    s.request_screen_scan();
                    tx.instant();
                },
            ));
        }
        import = import.child(ui::secondary_tx(
            t,
            Some(icons::camera(18.0, t.muted)),
            i18n::t("add.scan"),
            "add/qr",
            |s: &mut State, _tx: &mut rune::Tx| s.open_scan(ScanTarget::AddAccount),
        ));
        items.push(import);
    }
    let footer_items: Vec<El> = if editing {
        vec![
            ui::primary(
                t,
                i18n::t("common.save"),
                save_key,
                true,
                |s: &mut State| {
                    s.save_edit();
                },
            ),
            ui::danger_tx(
                t,
                i18n::t("common.delete"),
                "edit/delete",
                |s: &mut State, tx: &mut rune::Tx| {
                    if let Some(id) = s.edit_key.clone() {
                        s.soft_delete(&id, tx.clock());
                        s.persist_or_report(Some(tx.clock()));
                    }
                    s.go(Screen::Codes);
                },
            ),
        ]
    } else {
        vec![ui::primary_tx(
            t,
            i18n::t("common.save"),
            save_key,
            true,
            |s: &mut State, tx: &mut rune::Tx| {
                if let Err(e) = s.add_entry() {
                    s.add.error = Some(e);
                } else {
                    s.persist_or_report(Some(tx.clock()));
                }
            },
        )]
    };
    ui::screen(
        s,
        "add",
        t,
        header,
        ui::body(items),
        Some(ui::footer(footer_items)),
    )
}
