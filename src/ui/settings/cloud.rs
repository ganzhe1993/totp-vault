use super::*;

pub fn cloud(s: &State, t: &AppTheme, k: &Kit) -> El {
    if let Some(c) = &s.net.credentials {
        let last = if s.net.last_sync_ms == 0 {
            i18n::t("cloud.never").to_string()
        } else {
            i18n::relative_time(crate::model::now_ms() - s.net.last_sync_ms)
        };
        let mut items = vec![col()
            .w_full()
            .gap(metrics::n(4))
            .padding(metrics::CARD_PAD)
            .radius(16.0)
            .fill(t.brand_soft)
            .child(
                row()
                    .w_full()
                    .gap(metrics::n(4))
                    .child(icons::check(18.0, t.brand))
                    .child(text(i18n::t("cloud.on")).font(ui::HEADING).color(t.text)),
            )];
        items.push(ui::card(t).children(vec![
            info_row(t, i18n::t("cloud.db"), &c.database_name),
            info_row(
                t,
                i18n::t("cloud.accounts"),
                &i18n::number(s.entries.iter().filter(|e| e.is_active()).count() as i64),
            ),
            info_row(t, i18n::t("cloud.last"), &last),
            info_row(
                t,
                i18n::t("cloud.devices"),
                &i18n::number(s.net.device_count as i64),
            ),
            status_row(s, t),
        ]));
        items.extend(ui::sync_notices(s, t));
        if s.net_busy() {
            items.push(progress_card(s, t));
        }
        items.push(
            row()
                .w_full()
                .gap(metrics::n(5))
                .child(
                    ui::secondary(
                        t,
                        i18n::t("cloud.remove"),
                        "cloud/remove",
                        |s: &mut State| {
                            s.confirm_remove_cred = true;
                        },
                    )
                    .grow(1.0)
                    .min_w(0.0),
                )
                .child(
                    ui::primary_tx(
                        t,
                        i18n::t("cloud.sync_now"),
                        "cloud/sync",
                        !s.net_busy(),
                        |s: &mut State, tx: &mut rune::Tx| {
                            s.request_sync(tx.clock());
                        },
                    )
                    .h(44.0)
                    .grow(1.0)
                    .min_w(0.0),
                ),
        );
        return ui::screen(
            s,
            "cloud",
            t,
            ui::header(s, t, i18n::t("cloud.title"), None),
            ui::body(items),
            None,
        );
    }

    let token = ui::labelled(
        k,
        i18n::t("cloud.token"),
        ui::input::<State, _>(
            k,
            "cloud/token",
            &s.net.cloud_token,
            |s: &mut State| &mut s.net.cloud_token,
            i18n::t("cloud.token"),
            true,
        ),
    );
    let mut items = vec![
        col()
            .w_full()
            .gap(metrics::n(5))
            .padding(metrics::n(2))
            .child(icons::cloud(32.0, t.brand))
            .child(text(i18n::t("cloud.note")).font(BODY).color(t.muted).wrap()),
        token,
    ];
    items.extend(ui::sync_notices(s, t));
    if s.net.cloud_busy {
        items.push(progress_card(s, t));
    }
    let mut footer = vec![ui::primary_tx(
        t,
        i18n::t("cloud.import"),
        "cloud/import",
        !s.net.cloud_busy && !s.net.cloud_token.text.trim().is_empty(),
        |s: &mut State, tx: &mut rune::Tx| s.request_import(tx.clock()),
    )];
    if s.confirm_remove_cred {
        footer.push(ui::secondary(
            t,
            i18n::t("common.cancel"),
            "cloud/cancel",
            |s: &mut State| s.confirm_remove_cred = false,
        ));
    }
    ui::screen(
        s,
        "cloud",
        t,
        ui::header(s, t, i18n::t("cloud.title"), None),
        ui::body(items),
        Some(ui::footer(footer)),
    )
}

/// The "what is happening right now" card. A network round trip is invisible otherwise:
/// the window looks frozen exactly when the user most needs to know it is working.
fn progress_card(s: &State, t: &AppTheme) -> El {
    const SLOW_AFTER_SECS: i64 = 12;
    let seconds = s.net_elapsed();
    let label = s.net_label();
    let mut card = col()
        .key("cloud/progress")
        .role("status")
        .label(label.clone())
        .w_full()
        .gap(metrics::n(3))
        .padding(metrics::n(6))
        .radius(12.0)
        .fill(t.brand_soft)
        .child(
            row()
                .key("cloud/progress/stage")
                .w_full()
                .gap(metrics::n(4))
                .center_y()
                .child(el().size(8.0, 8.0).radius(4.0).fill(t.brand))
                .child(
                    text(label)
                        .font(CAPTION)
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        )
        .child(
            text(i18n::f("cloud.elapsed", "value", &seconds.to_string()))
                .key("cloud/progress/elapsed")
                .font(ui::MICRO)
                .color(t.muted),
        );
    if seconds >= SLOW_AFTER_SECS {
        card = card.child(
            text(i18n::t("cloud.slow"))
                .key("cloud/progress/slow")
                .font(ui::MICRO)
                .color(t.text)
                .w_full()
                .wrap(),
        );
    }
    card
}
