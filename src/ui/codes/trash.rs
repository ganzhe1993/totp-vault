use super::*;

pub fn trash(s: &State, t: &AppTheme, now: i64) -> El {
    let mut items: Vec<El> = Vec::new();
    let trashed = s.trashed();
    if trashed.is_empty() {
        items.push(ui::empty(
            t,
            icons::trash(26.0, t.faint),
            i18n::t("trash.title"),
            i18n::t("trash.empty"),
        ));
    }
    for e in trashed {
        let key = format!("trash/{}", e.key);
        let days = e.days_left(now);
        let can = e.can_restore(now);
        let note = if can {
            i18n::plural!("trash.days", days)
        } else {
            i18n::t("trash.expired").to_string()
        };
        items.push(
            col()
                .key(key.clone())
                .w_full()
                .gap(metrics::n(5))
                .padding(metrics::CARD_PAD)
                .radius(16.0)
                .fill(t.surface)
                .border(1.0, t.line)
                .child(
                    text(format!("{} / {}", e.plain.issuer, e.plain.name))
                        .font(ui::HEADING)
                        .color(t.text)
                        .truncate(),
                )
                .child(text(note).font(CAPTION).color(if days <= 7 && can {
                    t.warn
                } else {
                    t.muted
                }))
                .child(
                    row()
                        .w_full()
                        .gap(metrics::n(4))
                        .child(choice(
                            t,
                            i18n::t("trash.restore"),
                            can,
                            &format!("{key}/restore"),
                            {
                                let id = e.key.clone();
                                move |s: &mut State, tx: &mut rune::Tx| {
                                    if s.restore(&id) {
                                        s.persist_or_report(Some(tx.clock()));
                                        s.go(Screen::Codes);
                                        // The toast's deadline runs on the window clock.
                                        s.show_toast(i18n::t("trash.restore"), tx.clock());
                                    }
                                }
                            },
                        ))
                        .child(choice(
                            t,
                            i18n::t("trash.purge"),
                            true,
                            &format!("{key}/purge"),
                            {
                                let id = e.key.clone();
                                move |s: &mut State, _tx: &mut rune::Tx| {
                                    s.confirm_purge = Some(id.clone());
                                }
                            },
                        )),
                ),
        );
    }
    ui::screen(
        s,
        "trash",
        t,
        ui::header(s, t, i18n::t("trash.title"), None),
        ui::body(items),
        None,
    )
}
