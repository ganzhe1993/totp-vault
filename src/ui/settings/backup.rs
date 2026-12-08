use super::*;

pub fn backup(s: &State, t: &AppTheme) -> El {
    let mut items: Vec<El> = Vec::new();
    if let Some(msg) = s.net.sync_message {
        items.push(ui::notice(t, i18n::t(msg)));
    }
    let can_export = !s.entries.is_empty();

    // Branch 1: another installation of this app. Each symbol carries complete records.
    let mut same = ui::card(t)
        .key("backup/same")
        // A tighter card padding keeps the frame off the full-width symbol.
        .padding(metrics::CARD_PAD)
        .child(
            text(i18n::t("backup.same_title"))
                .font(HEADING)
                .color(t.text),
        )
        .child(
            text(i18n::t("backup.same_body"))
                .font(BODY)
                .color(t.muted)
                .w_full()
                .wrap(),
        )
        .child(if can_export {
            ui::secondary_tx(
                t,
                None,
                i18n::t("backup.same_export"),
                "backup/same-export",
                |s: &mut State, tx: &mut rune::Tx| s.request_transfer(tx),
            )
        } else {
            ui::primary_tx(
                t,
                i18n::t("backup.same_export"),
                "backup/same-export",
                false,
                |s: &mut State, tx: &mut rune::Tx| s.request_transfer(tx),
            )
        });
    if s.transfer.qr.is_some() {
        same = same.child(transfer_card(s, t));
    }
    items.push(same);
    if s.transfer.qr.is_some() && s.transfer.skipped > 0 {
        items.push(ui::notice(
            t,
            i18n::plural!("backup.skipped", s.transfer.skipped),
        ));
    }

    // Branch 2: Google Authenticator-compatible migration codes.
    let mut google = ui::card(t)
        .key("backup/google-method")
        .padding(metrics::CARD_PAD)
        .child(
            text(i18n::t("backup.google_title"))
                .font(HEADING)
                .color(t.text),
        )
        .child(
            text(i18n::t("backup.google_body"))
                .font(BODY)
                .color(t.muted)
                .w_full()
                .wrap(),
        )
        .child(if can_export {
            ui::secondary_tx(
                t,
                None,
                i18n::t("backup.google_export"),
                "backup/google-export",
                |s: &mut State, tx: &mut rune::Tx| s.request_google_export(tx),
            )
        } else {
            ui::primary_tx(
                t,
                i18n::t("backup.google_export"),
                "backup/google-export",
                false,
                |s: &mut State, tx: &mut rune::Tx| s.request_google_export(tx),
            )
        });
    if s.transfer.google_export.qr.is_some() {
        google = google.child(google_card(s, t));
    }
    items.push(google);
    if let Some(err) = s.transfer.google_export.error {
        items.push(ui::notice(t, i18n::t(err)));
    } else if s.transfer.google_export.qr.is_some() && s.transfer.google_export.skipped() > 0 {
        items.push(ui::notice(
            t,
            i18n::plural!("backup.skipped", s.transfer.google_export.skipped()),
        ));
    }

    ui::screen(
        s,
        "backup",
        t,
        ui::header(s, t, i18n::t("backup.title"), None),
        ui::body(items),
        None,
    )
}

/// The same-app transfer: one plaintext symbol per batch, paged by hand because the
/// other device captures each frame as a screenshot. Auto-rotation would make that
/// capture a reflex test.
fn transfer_card(s: &State, t: &AppTheme) -> El {
    let Some(px) = &s.transfer.qr else {
        return col();
    };
    let dx = s
        .transfer
        .qr_drag
        .filter(|d| d.key == "backup/qr")
        .map_or(0.0, |d| d.dx);
    let mut card = col()
        .key("backup/transfer")
        .w_full()
        .gap(metrics::n(5))
        .child(
            row().w_full().justify_center().child(
                // QR needs an absolute white background and black modules for scanner
                // contrast; this is a functional requirement of the symbol, not decoration.
                el().key("backup/qr")
                    .role("img")
                    .label(i18n::t("backup.qr_label"))
                    // Batches differ in payload size, so their natural bitmaps differ; one
                    // square the width of the card's other children keeps every page (and the
                    // pager under it) in the same place while the user flips through them.
                    .w_full()
                    .aspect_ratio(1.0)
                    .radius(8.0)
                    .fill(Color::WHITE)
                    .pixels(px)
                    .image_filter(ImageFilter::Nearest)
                    .offset(dx, 0.0)
                    .touch_drag_axis(true)
                    .on_drag(
                        |s: &mut State, d: &mut Drag, _tx: &mut rune::Tx| match d.phase {
                            Phase::Down => {
                                d.data = 0.0;
                                s.transfer.qr_drag = Some(QrDrag {
                                    key: "backup/qr",
                                    dx: 0.0,
                                });
                            }
                            Phase::Move => {
                                s.transfer.qr_drag = Some(QrDrag {
                                    key: "backup/qr",
                                    dx: d.data + d.dx,
                                });
                            }
                            Phase::Up => {
                                let dx = if d.cancelled() { 0.0 } else { d.data + d.dx };
                                if dx <= -40.0 {
                                    s.step_transfer_qr(1);
                                } else if dx >= 40.0 {
                                    s.step_transfer_qr(-1);
                                }
                                s.transfer.qr_drag = None;
                            }
                        },
                    ),
            ),
        );
    if s.transfer.qr_frames.len() > 1 {
        card = card.child(qr_nav_row(
            t,
            "backup",
            s.transfer.qr_index,
            s.transfer.qr_frames.len(),
            |s: &mut State| s.step_transfer_qr(-1),
            |s: &mut State| s.step_transfer_qr(1),
        ));
    }
    card.child(
        text(i18n::t("backup.qr_hint"))
            .key("backup/qr-hint")
            .font(CAPTION)
            .color(t.muted)
            .w_full()
            .wrap(),
    )
    .child(
        text(format!(
            "{} · {}",
            i18n::plural!("backup.exported", s.transfer.exported),
            i18n::plural!("backup.qr_count", s.transfer.qr_frames.len()),
        ))
        .key("backup/qr-stats")
        .font(CAPTION)
        .color(t.text),
    )
}

/// Google Authenticator-compatible branch. Same plaintext warning, different format.
fn google_card(s: &State, t: &AppTheme) -> El {
    let Some(px) = &s.transfer.google_export.qr else {
        return col();
    };
    let dx = s
        .transfer
        .qr_drag
        .filter(|d| d.key == "backup/google-qr")
        .map_or(0.0, |d| d.dx);
    let mut card = col()
        .key("backup/google")
        .w_full()
        .gap(metrics::n(5))
        .child(
            row().w_full().justify_center().child(
                el().key("backup/google-qr")
                    .role("img")
                    .label(i18n::t("backup.qr_label"))
                    // Same card-width square as the app transfer, for the same reason.
                    .w_full()
                    .aspect_ratio(1.0)
                    .radius(8.0)
                    .fill(Color::WHITE)
                    .pixels(px)
                    .image_filter(ImageFilter::Nearest)
                    .offset(dx, 0.0)
                    .touch_drag_axis(true)
                    .on_drag(
                        |s: &mut State, d: &mut Drag, _tx: &mut rune::Tx| match d.phase {
                            Phase::Down => {
                                d.data = 0.0;
                                s.transfer.qr_drag = Some(QrDrag {
                                    key: "backup/google-qr",
                                    dx: 0.0,
                                });
                            }
                            Phase::Move => {
                                s.transfer.qr_drag = Some(QrDrag {
                                    key: "backup/google-qr",
                                    dx: d.data + d.dx,
                                });
                            }
                            Phase::Up => {
                                let dx = if d.cancelled() { 0.0 } else { d.data + d.dx };
                                if dx <= -40.0 {
                                    s.step_google_export_qr(1);
                                } else if dx >= 40.0 {
                                    s.step_google_export_qr(-1);
                                }
                                s.transfer.qr_drag = None;
                            }
                        },
                    ),
            ),
        );
    if s.transfer.google_export.batches.len() > 1 {
        card = card.child(qr_nav_row(
            t,
            "backup/google",
            s.transfer.google_export.index,
            s.transfer.google_export.batches.len(),
            |s: &mut State| s.step_google_export_qr(-1),
            |s: &mut State| s.step_google_export_qr(1),
        ));
    }
    card.child(
        text(i18n::t("backup.google_hint"))
            .key("backup/google-hint")
            .font(CAPTION)
            .color(t.muted)
            .w_full()
            .wrap(),
    )
    .child(
        text(format!(
            "{} · {}",
            i18n::plural!("backup.exported", s.transfer.google_export.exported),
            i18n::plural!("backup.qr_count", s.transfer.google_export.batches.len()),
        ))
        .key("backup/google-stats")
        .font(CAPTION)
        .color(t.text),
    )
}

fn qr_nav_row(
    t: &AppTheme,
    prefix: &str,
    index: usize,
    total: usize,
    on_prev: impl Fn(&mut State) + 'static,
    on_next: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(format!("{prefix}/qr-nav"))
        .w_full()
        .gap(metrics::n(5))
        .center()
        .child(qr_nav(t, "‹", &format!("{prefix}/qr-prev"), on_prev))
        .child(
            text(format!("{} / {}", index + 1, total))
                .key(format!("{prefix}/qr-page"))
                .font(LABEL)
                .color(t.text),
        )
        .child(qr_nav(t, "›", &format!("{prefix}/qr-next"), on_next))
}

fn qr_nav(t: &AppTheme, label: &str, key: &str, on: impl Fn(&mut State) + 'static) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(38.0)
        .px(metrics::n(7))
        .radius(10.0)
        .center()
        .fill(t.surface_2)
        .border(1.0, t.line_strong)
        .hover(t.surface)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(label.to_string()).font(LABEL).color(t.text))
}
