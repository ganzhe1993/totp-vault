//! Codes list, add/edit forms, recycle bin and the bottom navigation.

use rune::{col, el, icon, row, text, El, Key, KeyEvent, TextEdit, Tx};
use rune_kit::{Field, Kit, TextInput};

use crate::i18n;
use crate::model::{Entry, ScanPhase, ScanTarget, Screen, State, Swipe};
use crate::theme::{metrics, AppTheme};
use crate::ui::{self, icons, CAPTION, CODE, LABEL};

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
        .mr(-6.0)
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
        .height(44.0)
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
    // The title bar is gone: the top of this screen is the search field itself.
    // Keep a full PAD of breathing room above it instead of letting it hug the window edge.
    let head = row()
        .key("codes/search-bar")
        .w_full()
        .h(s.top_bar_h() + metrics::PAD)
        .px(metrics::PAD)
        .pt(metrics::PAD)
        .center_y()
        .child(
            search
                .build(k)
                .key("codes/search-input")
                .offset(0.0, s.top_content_y()),
        );
    let visible = s.visible();
    let mut items: Vec<El> = Vec::new();
    if visible.is_empty() {
        items.push(ui::empty(
            t,
            icons::shield(26.0, t.faint),
            i18n::t("codes.empty"),
            i18n::t("codes.empty_body"),
        ));
    }
    for e in visible {
        items.push(card(s, t, k, e, now));
    }
    ui::screen(s, "codes", t, head, ui::body(items), Some(nav(s, t)))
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
        .gap(10.0)
        .padding(14.0)
        .pr(18.0)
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
                .gap(8.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            row()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(6.0)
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
                        .gap(8.0)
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
                .gap(6.0)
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
                .gap(6.0)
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

/// Opens the editor for `key`, filling the form with the account's current values.
fn begin_edit(s: &mut State, key: &str) {
    s.selected_key = Some(key.to_string());
    s.edit_key = Some(key.to_string());
    if let Some(e) = s.entries.iter().find(|e| e.key == key) {
        s.add.fill(&e.plain);
    }
    s.go(Screen::Edit);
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
        .px(10.0)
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
        .gap(2.0)
        .padding(8.0)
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

pub fn nav(s: &State, t: &AppTheme) -> El {
    let active = s.screen;
    let mut content = row()
        .key("bottom-nav/content")
        .w_full()
        .h_full()
        .px(18.0)
        .gap(10.0)
        .center_y()
        .offset(0.0, s.bottom_content_y());
    content = content.child(nav_item(
        t,
        "nav/codes",
        i18n::t("nav.codes"),
        icons::shield(
            20.0,
            if active == Screen::Codes {
                t.brand
            } else {
                t.muted
            },
        ),
        |s: &mut State| s.screen = Screen::Codes,
    ));
    content = content.child(
        row()
            .key("nav/add")
            .role("button")
            .label(i18n::t("codes.add"))
            .focusable(true)
            .size(42.0, 42.0)
            .radius(21.0)
            .center()
            .fill(t.brand)
            .hover(ui::lighten(t.brand, t.dark))
            .press_scale(0.96)
            .on_press(|s: &mut State| {
                s.add = crate::model::AddForm::default();
                s.go(Screen::Add);
            })
            .child(icons::plus(20.0, t.on_brand)),
    );
    content = content.child(nav_item(
        t,
        "nav/settings",
        i18n::t("nav.settings"),
        icons::gear(
            20.0,
            if active == Screen::Settings {
                t.brand
            } else {
                t.muted
            },
        ),
        |s: &mut State| s.go(Screen::Settings),
    ));
    row()
        .key("bottom-nav")
        .w_full()
        .h(s.bottom_bar_h())
        .fill(t.surface)
        .border(1.0, t.line)
        .child(content)
}

fn nav_item<F>(t: &AppTheme, key: &str, label: &str, icon: El, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    col()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .grow(1.0)
        .h_full()
        .gap(3.0)
        .center()
        .on_press(on)
        .child(icon)
        .child(text(label.to_string()).font(CAPTION).color(t.muted))
}

pub fn add(s: &State, t: &AppTheme, k: &Kit, editing: bool) -> El {
    let header = ui::header(
        s,
        t,
        if editing {
            i18n::t("edit.title")
        } else {
            i18n::t("add.title")
        },
        true,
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
        .height(44.0)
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
            .gap(8.0)
            .pt(8.0)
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
                    s.screen = Screen::Codes;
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

fn choice<F>(t: &AppTheme, label: &str, active: bool, key: &str, on: F) -> El
where
    F: Fn(&mut State, &mut rune::Tx) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .grow(1.0)
        .h(38.0)
        .center()
        .radius(11.0)
        .fill(if active { t.brand_soft } else { t.surface_2 })
        .border(1.0, if active { t.brand } else { t.line })
        .hover(t.line)
        .on_press_tx(on)
        .child(
            text(label.to_string())
                .font(LABEL)
                .color(if active { t.brand } else { t.text }),
        )
}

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
                .gap(10.0)
                .padding(14.0)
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
                        .gap(8.0)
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
                                        s.screen = Screen::Codes;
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
        ui::header(s, t, i18n::t("trash.title"), true, None),
        ui::body(items),
        None,
    )
}
