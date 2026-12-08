use super::*;

pub fn codes(s: &State, t: &AppTheme, k: &Kit, now: i64) -> El {
    // The kit's clear button paints a hover fill, which sat flush against the field's border.
    // This copy has no background: clearing the query removes it at once, and that vanishing
    // icon is the interaction's feedback. The negative margin centres the glyph 8 points in,
    // matching the leading search icon.
    let clear = row()
        .key("action")
        .role("button")
        .label(i18n::t("codes.clear_search"))
        .size(28.0, 28.0)
        .center()
        .mr(-metrics::n(3))
        .on_press(|s: &mut State| s.search.clear())
        .child(
            icon(k.glyph.clear, 16.0)
                .color(k.c.icon_muted)
                .a11y_hidden()
                .role("presentation"),
        );
    let mut search = TextInput::new(&s.search)
        .placeholder(i18n::t("codes.search"))
        .width(None)
        .height(metrics::FIELD_H)
        .leading_icon(k.glyph.search)
        .on_edit(|s: &mut State| &mut s.search)
        .on_key(|s: &mut State, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape && !s.search.text.is_empty() {
                s.search = TextEdit::new("");
                tx.blur();
                true
            } else {
                false
            }
        });
    if !s.search.text.is_empty() {
        search = search.trailing(clear);
    }
    // The title bar is gone: the top of this screen is the search field itself. The
    // field keeps the page inset above and below it, and the row sizes itself around
    // it so those two spaces stay equal.
    let head = row()
        .key("codes/search-bar")
        .w_full()
        .px(metrics::PAD)
        .py(metrics::PAD)
        .gap(metrics::n(5))
        .child(
            // The field fills what the scan button leaves; without the wrapper its
            // `width: 100%` would fight the sibling for the row's width.
            col().grow(1.0).min_w(0.0).child(
                search
                    .build(k)
                    .key("codes/search-input")
                    .offset(0.0, s.top_content_y()),
            ),
        )
        .child(
            // Same camera screen the add page opens; a scanned code lands on the form.
            row()
                .key("codes/scan")
                .role("button")
                .label(i18n::t("codes.scan"))
                .focusable(true)
                .size(44.0, 44.0)
                .radius(k.radius.md)
                .center()
                .fill(t.surface)
                .border(1.0, t.line)
                .hover(t.surface_2)
                .press_scale(0.96)
                .on_press(|s: &mut State| s.open_scan(ScanTarget::AddAccount))
                .child(icons::scan(20.0, t.muted)),
        );
    let visible = s.visible();
    let mut items: Vec<El> = Vec::new();
    if visible.is_empty() {
        // A query that hides every card is not an empty vault: telling someone to add a
        // secret they already have is worse than saying the search found nothing.
        let empty = if s.no_matches() {
            ui::empty(
                t,
                icon(k.glyph.search, 24.0).color(t.faint),
                i18n::t("codes.no_matches"),
                i18n::t("codes.no_matches_body"),
            )
        } else {
            ui::empty(
                t,
                icons::shield(26.0, t.faint),
                i18n::t("codes.empty"),
                i18n::t("codes.empty_body"),
            )
        };
        items.push(empty.key("codes/empty"));
    }
    for e in visible {
        items.push(card(s, t, k, e, now));
    }
    ui::screen(s, "codes", t, head, ui::body_flush(items), Some(nav(s, t)))
}

fn card(s: &State, t: &AppTheme, k: &Kit, e: &Entry, now: i64) -> El {
    let account = e.plain.account();
    let (code, left) = account
        .as_ref()
        .ok()
        .and_then(|a| totpvault_totp::code(a, now / 1000).ok())
        .unwrap_or((String::new(), 0));
    let shown = if code.len() == 6 {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.clone()
    };
    // The issuer is the card's identity, as on the phone's authenticator lists; the account
    // name is the secondary detail. An account without an issuer keeps its name as the title.
    let issuer = e.plain.issuer.trim();
    let (title, subtitle) = if issuer.is_empty() {
        (e.plain.name.clone(), None)
    } else {
        (issuer.to_string(), Some(e.plain.name.clone()))
    };
    let spoken = subtitle
        .as_ref()
        .map_or_else(|| title.clone(), |name| format!("{title}, {name}"));
    let label = format!(
        "{}, {}, {}",
        spoken,
        shown,
        i18n::plural!("codes.remaining", left)
    );
    let period = e.plain.period.max(1) as f32;
    let key = format!("code/{}", e.key);
    // A swiped card is drawn open by its own offset; the buttons it uncovers edit and delete.
    let at = s
        .swipe
        .as_ref()
        .filter(|w| w.key == e.key)
        .map_or(0.0, |w| w.at);

    let id_press = e.key.clone();
    let id_drag = e.key.clone();
    let id_edit = e.key.clone();
    let id_delete = e.key.clone();
    let id_menu = e.key.clone();
    let backup = s.backup_color(e, t);
    let card = row()
        .key(key.clone())
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .min_h(86.0)
        .gap(metrics::n(5))
        .padding(metrics::CARD_PAD)
        .pr(metrics::n(9))
        .radius(k.radius.md)
        .fill(t.surface)
        .border(1.0, t.line)
        .hover(t.surface_2)
        .press(t.line)
        .motion(rune::tok::motion::SNAPPY)
        // Sideways is the card's swipe; up and down belong to the list. Without this a
        // finger on a card starts a drag in every direction and the page cannot scroll.
        .touch_drag_axis(true)
        .claims_drag_axis(true)
        .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
            // An open card closes on a tap instead of copying: the swipe is the nearer gesture.
            if s.swipe
                .as_ref()
                .is_some_and(|w| w.key == id_press && w.is_open())
            {
                s.swipe = None;
                return;
            }
            s.swipe = None;
            s.selected_key = Some(id_press.clone());
            let code = code.clone();
            tx.copy_secret(code, std::time::Duration::from_secs(15));
            s.show_toast(i18n::t("codes.copied"), tx.clock());
        })
        .on_drag(
            move |s: &mut State, d: &mut rune::Drag, _tx: &mut rune::Tx| match d.phase {
                rune::Phase::Down => {
                    d.data = s
                        .swipe
                        .as_ref()
                        .filter(|w| w.key == id_drag)
                        .map_or(0.0, |w| w.at);
                    s.menu_key = None;
                    s.swipe = Some(Swipe {
                        key: id_drag.clone(),
                        at: d.data,
                    });
                }
                rune::Phase::Move => {
                    let at = (d.data + d.dx).clamp(-Swipe::REVEAL, 0.0);
                    s.swipe = Some(Swipe {
                        key: id_drag.clone(),
                        at,
                    });
                }
                rune::Phase::Up => {
                    let at = if d.cancelled() { 0.0 } else { d.data + d.dx };
                    s.swipe = (at < -Swipe::REVEAL * 0.5).then(|| Swipe {
                        key: id_drag.clone(),
                        at: -Swipe::REVEAL,
                    });
                }
            },
        )
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(metrics::n(4))
                .child(
                    row()
                        .w_full()
                        .gap(metrics::n(4))
                        .center_y()
                        .child(
                            row()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(metrics::n(3))
                                .center_y()
                                .child(text(title).font(ui::HEADING).color(t.text).truncate())
                                .child(el().size(5.0, 5.0).radius(3.0).fill(backup).a11y_hidden())
                                .children(subtitle.map(|name| {
                                    text(name)
                                        .font(CAPTION)
                                        .color(t.muted)
                                        .truncate()
                                        .max_w(150.0)
                                })),
                        )
                        .child(
                            row()
                                .key(format!("{key}/menu"))
                                .role("button")
                                .label(format!("{} {}", i18n::t("edit.title"), e.plain.name))
                                .focusable(true)
                                .size(28.0, 28.0)
                                .radius(8.0)
                                .center()
                                .hover(t.surface_2)
                                .on_press(move |s: &mut State| {
                                    s.swipe = None;
                                    s.menu_key = if s.menu_key.as_deref() == Some(id_menu.as_str())
                                    {
                                        None
                                    } else {
                                        Some(id_menu.clone())
                                    };
                                })
                                .child(icons::dots(16.0, t.faint)),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(metrics::n(4))
                        .center_y()
                        .child(text(shown).font(CODE).color(t.text).grow(1.0))
                        .child(ui::countdown_ring(
                            left as f32,
                            period,
                            34.0,
                            t.brand,
                            t.line,
                        )),
                ),
        );

    // The revealed strip sits under the card, so it is only pressed where the card has slid away.
    // While the card is shut it is covered completely, and painting it anyway lets the delete
    // button's red edge show through the card's anti-aliased corner as a stray red border.
    let strip = row()
        .key(format!("{key}/reveal"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_end()
        .opacity(if at < 0.0 { 1.0 } else { 0.0 })
        .child(
            row()
                .key(format!("{key}/edit"))
                .role("button")
                .label(format!("{} {}", i18n::t("common.edit"), e.plain.name))
                .focusable(true)
                .w(Swipe::BUTTON)
                .h_full()
                .gap(metrics::n(3))
                .center()
                .fill(t.brand_soft)
                .hover(ui::lighten(t.brand_soft, t.dark))
                .press_scale(0.98)
                .on_press(move |s: &mut State| begin_edit(s, &id_edit))
                .child(icons::pencil(15.0, t.text))
                .child(
                    text(i18n::t("common.edit"))
                        .font(CAPTION)
                        .color(t.text)
                        .truncate(),
                ),
        )
        .child(
            row()
                .key(format!("{key}/delete"))
                .role("button")
                .label(i18n::t("common.delete"))
                .w(Swipe::BUTTON)
                .h_full()
                .gap(metrics::n(3))
                .center()
                .fill(t.danger)
                .hover(ui::lighten(t.danger, t.dark))
                .press_scale(0.98)
                .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
                    s.swipe = None;
                    s.soft_delete(&id_delete, tx.clock());
                    s.persist_or_report(Some(tx.clock()));
                })
                .child(icons::trash(15.0, t.on_brand))
                .child(
                    text(i18n::t("common.delete"))
                        .font(CAPTION)
                        .color(t.on_brand)
                        .truncate(),
                ),
        );

    col()
        .key(format!("{key}/shell"))
        .w_full()
        .clip_rounded(k.radius.md)
        .child(strip)
        .child(card.offset(at, 0.0))
}

fn menu_action<F>(t: &AppTheme, key: &str, label: &str, on: F) -> El
where
    F: Fn(&mut State, &mut rune::Tx) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .w(180.0)
        .min_h(36.0)
        .px(metrics::n(5))
        .radius(8.0)
        .center_y()
        .hover(t.surface_2)
        .on_press_tx(on)
        .child(text(label.to_string()).font(LABEL).color(t.text).truncate())
}

/// A card's menu, hung under its `⋯` button. It lives at the root of the view so the scrim
/// behind it can cover the whole window: a press anywhere else closes it.
pub fn menu(t: &AppTheme, key: &str) -> El {
    let open_edit = {
        let id = key.to_string();
        move |s: &mut State, _tx: &mut rune::Tx| begin_edit(s, &id)
    };
    let ask_uri = {
        let id = key.to_string();
        move |s: &mut State, _tx: &mut rune::Tx| {
            s.confirm_uri = Some(id.clone());
            s.menu_key = None;
        }
    };
    let delete = {
        let id = key.to_string();
        move |s: &mut State, tx: &mut rune::Tx| {
            s.soft_delete(&id, tx.clock());
            s.persist_or_report(Some(tx.clock()));
        }
    };
    col()
        .key("sheet/menu-panel")
        .gap(metrics::n(1))
        .padding(metrics::n(4))
        .radius(14.0)
        .fill(t.surface)
        .border(1.0, t.line_strong)
        .shadow(6.0, 18.0, t.shadow)
        // Swallow presses on the panel's own padding so they don't reach the scrim.
        .on_background_press(|_: &mut State| {})
        .child(menu_action(
            t,
            "code/edit",
            i18n::t("edit.title"),
            open_edit,
        ))
        .child(menu_action(
            t,
            "code/uri",
            i18n::t("codes.copy_uri"),
            ask_uri,
        ))
        .child(menu_action(
            t,
            "code/delete",
            i18n::t("common.delete"),
            delete,
        ))
        .anchored(
            format!("code/{key}/menu"),
            rune::Side::Bottom,
            rune::Align::End,
            6.0,
        )
}
