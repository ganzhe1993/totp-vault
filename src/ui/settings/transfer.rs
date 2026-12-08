use super::*;

/// Import accounts from a Google Authenticator transfer QR. The scanned payload is a
/// preview; nothing is written until the user confirms. Desktop has no camera, so the
/// screenshot arrives through the clipboard just like the TQ1 restore frames do.
pub fn import_google(s: &State, t: &AppTheme, _k: &Kit) -> El {
    let g = &s.transfer.google_import;
    let mut items: Vec<El> = vec![
        col()
            .w_full()
            .gap(metrics::n(4))
            .padding(metrics::n(2))
            .child(icons::qr(30.0, t.brand))
            .child(
                text(i18n::t("google.title"))
                    .font(ui::HEADING)
                    .color(t.text),
            )
            .child(
                text(i18n::t("google.body"))
                    .font(BODY)
                    .color(t.muted)
                    .wrap(),
            ),
        ui::notice(t, i18n::t("google.warning")),
        paste_google(t),
    ];
    if let Some(err) = g.error {
        items.push(ui::notice(t, i18n::t(err)));
    }
    if !g.accounts.is_empty() || g.skipped() > 0 {
        let summary = if g.batch_size > 0 {
            i18n::f(
                "google.batch",
                "value",
                &format!("{} / {}", g.batch_index.min(g.batch_size), g.batch_size),
            )
        } else {
            String::new()
        };
        let mut card = col()
            .key("google/preview")
            .w_full()
            .gap(metrics::n(4))
            .padding(metrics::CARD_PAD)
            .radius(14.0)
            .fill(t.surface)
            .border(1.0, t.line)
            .child(
                text(i18n::plural!("google.found", g.accounts.len()))
                    .font(LABEL)
                    .color(t.text)
                    .w_full()
                    .wrap(),
            );
        if !summary.is_empty() {
            card = card.child(text(summary).font(CAPTION).color(t.muted).w_full().wrap());
        }
        if g.skipped() > 0 {
            card = card.child(
                text(i18n::plural!("google.skipped", g.skipped()))
                    .font(CAPTION)
                    .color(t.warn)
                    .w_full()
                    .wrap(),
            );
        }
        for a in &g.accounts {
            let label = if a.issuer.is_empty() {
                a.name.clone()
            } else {
                format!("{} · {}", a.name, a.issuer)
            };
            card = card.child(text(label).font(CAPTION).color(t.muted).w_full().truncate());
        }
        items.push(card);
    }
    let ready = !g.accounts.is_empty() && s.vault.is_some();
    let footer = vec![ui::primary_tx(
        t,
        i18n::t("google.confirm"),
        "google/import",
        ready,
        |s: &mut State, tx: &mut rune::Tx| {
            let n = s.import_google_accounts();
            if n == 0 {
                s.transfer.google_import.error = Some("google.invalid");
                return;
            }
            if let Err(e) = s.persist() {
                crate::diag::error("google/import", &e);
                s.transfer.google_import.error = Some("google.failed");
                return;
            }
            s.show_toast(i18n::plural!("google.done", n), tx.clock());
            s.go(Screen::Codes);
        },
    )];
    ui::screen(
        s,
        "google-import",
        t,
        ui::header(s, t, i18n::t("google.title"), None),
        ui::body(items),
        Some(ui::footer(footer)),
    )
}

/// Import accounts from this app's plaintext transfer QR. The payload carries complete
/// records, so the preview can show exactly what will be written — no key, no guessing.
pub fn import_transfer(s: &State, t: &AppTheme) -> El {
    let tr = &s.transfer.import;
    let mut items: Vec<El> = vec![
        col()
            .w_full()
            .gap(metrics::n(4))
            .padding(metrics::n(2))
            .child(icons::qr(30.0, t.brand))
            .child(
                text(i18n::t("transfer.title"))
                    .font(ui::HEADING)
                    .color(t.text),
            )
            .child(
                text(i18n::t("transfer.body"))
                    .font(BODY)
                    .color(t.muted)
                    .wrap(),
            ),
        ui::notice(t, i18n::t("transfer.warning")),
        paste_transfer(t),
    ];
    if let Some(err) = tr.error {
        items.push(ui::notice(t, i18n::t(err)));
    }
    if !tr.accounts.is_empty() || tr.skipped_duplicate > 0 {
        let summary = if tr.batch_size > 0 {
            i18n::f(
                "transfer.batch",
                "value",
                &format!("{} / {}", tr.batch_index.min(tr.batch_size), tr.batch_size),
            )
        } else {
            String::new()
        };
        let mut card = col()
            .key("transfer/preview")
            .w_full()
            .gap(metrics::n(4))
            .padding(metrics::CARD_PAD)
            .radius(14.0)
            .fill(t.surface)
            .border(1.0, t.line)
            .child(
                text(i18n::plural!("transfer.found", tr.accounts.len()))
                    .font(LABEL)
                    .color(t.text)
                    .w_full()
                    .wrap(),
            );
        if !summary.is_empty() {
            card = card.child(text(summary).font(CAPTION).color(t.muted).w_full().wrap());
        }
        if tr.skipped_duplicate > 0 {
            card = card.child(
                text(i18n::plural!("transfer.skipped", tr.skipped_duplicate))
                    .font(CAPTION)
                    .color(t.warn)
                    .w_full()
                    .wrap(),
            );
        }
        for a in &tr.accounts {
            let label = if a.issuer.is_empty() {
                a.name.clone()
            } else {
                format!("{} · {}", a.name, a.issuer)
            };
            card = card.child(text(label).font(CAPTION).color(t.muted).w_full().truncate());
        }
        items.push(card);
    }
    let ready = !tr.accounts.is_empty() && s.vault.is_some();
    let footer = vec![ui::primary_tx(
        t,
        i18n::t("transfer.confirm"),
        "transfer/import",
        ready,
        |s: &mut State, tx: &mut rune::Tx| {
            let n = s.import_transfer_accounts();
            if n == 0 {
                s.transfer.import.error = Some("transfer.invalid");
                return;
            }
            if let Err(e) = s.persist() {
                crate::diag::error("transfer/import", &e);
                s.transfer.import.error = Some("transfer.failed");
                return;
            }
            s.show_toast(i18n::plural!("transfer.done", n), tx.clock());
            s.go(Screen::Codes);
        },
    )];
    ui::screen(
        s,
        "transfer-import",
        t,
        ui::header(s, t, i18n::t("transfer.title"), None),
        ui::body(items),
        Some(ui::footer(footer)),
    )
}

fn paste_transfer(t: &AppTheme) -> El {
    row()
        .key("transfer/paste")
        .role("button")
        .label(i18n::t("transfer.paste"))
        .focusable(true)
        .w_full()
        .h(46.0)
        .radius(14.0)
        .center()
        .fill(t.surface)
        .border(1.0, t.line_strong)
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.open_scan(ScanTarget::VaultTransfer))
        .child(text(i18n::t("transfer.paste")).font(LABEL).color(t.text))
}

fn paste_google(t: &AppTheme) -> El {
    row()
        .key("google/paste")
        .role("button")
        .label(i18n::t("google.paste"))
        .focusable(true)
        .w_full()
        .h(46.0)
        .radius(14.0)
        .center()
        .fill(t.surface)
        .border(1.0, t.line_strong)
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.open_scan(ScanTarget::GoogleTransfer))
        .child(text(i18n::t("google.paste")).font(LABEL).color(t.text))
}
