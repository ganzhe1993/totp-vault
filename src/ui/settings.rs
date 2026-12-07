//! Settings, cloud sync, backup/recovery and the about page.

use rune::tok::motion;
use rune::{col, el, row, text, Align, Color, Drag, El, ImageFilter, Phase};
use rune_kit::{Kit, Select, SelectAppearance, Slider};

use crate::i18n;
use crate::model::{QrDrag, ScanTarget, Screen, State, SyncState};
use crate::theme::AppTheme;
use crate::ui::{self, icons, BODY, CAPTION, HEADING, LABEL, MONO};

pub fn settings(s: &State, t: &AppTheme, k: &Kit, layer: &mut Vec<El>) -> El {
    let trash_count = s.trashed().len();
    // A mobile biometric gate fixes the policy to "immediately" and has no control
    // to offer: the whole auto-lock row is hidden rather than shown read-only.
    let mut security = Vec::new();
    // Without a platform gate there is nothing to re-verify after an idle lock;
    // offering a timer would only promise a gate that does not exist.
    if !s.requires_immediate_lock() && s.platform_gate_available() {
        let labels = lock_labels();
        let current = lock_label(s.auto_lock_min, &labels);
        let choices = labels.clone();
        let lock_picker = Select::new("settings/lock", &labels)
            .label(i18n::t("settings.lock"))
            .current(Some(&current))
            .open(s.lock_open)
            .on_toggle(|s: &mut State| s.lock_open = !s.lock_open)
            .on_close(|s: &mut State| s.lock_open = false)
            .on_choose(move |s: &mut State, value: &str, tx: &mut rune::Tx| {
                if let Some(i) = choices.iter().position(|label| label == value) {
                    s.set_auto_lock_min(crate::prefs::AUTO_LOCK_CHOICES[i], tx.clock());
                }
                s.lock_open = false;
            })
            .appearance(SelectAppearance::Field)
            .width(150.0)
            .menu_width(220.0)
            .build(k, layer);
        security.push(
            row()
                .key("settings/lock-row")
                .w_full()
                .min_h(46.0)
                .gap(10.0)
                .center_y()
                .px(2.0)
                .child(
                    text(i18n::t("settings.lock"))
                        .font(BODY)
                        .color(t.text)
                        .grow(1.0)
                        .truncate(),
                )
                .child(lock_picker),
        );
    }
    security.extend([
        ui::nav_row(
            t,
            "settings/language",
            i18n::t("settings.language"),
            Some(if s.prefs.locale_manual {
                crate::i18n::NAMES[s.locale].to_string()
            } else {
                format!(
                    "{} · {}",
                    i18n::t("settings.language_system"),
                    crate::i18n::NAMES[s.locale]
                )
            }),
            |s: &mut State| s.lang_open = !s.lang_open,
        ),
        ui::nav_row(
            t,
            "settings/theme",
            i18n::t("settings.theme"),
            Some(i18n::t(theme_name(s.theme_override)).into()),
            |s: &mut State| s.cycle_theme(),
        ),
        {
            let gate_value = if s.gate_probe_pending() {
                i18n::t("gate.checking").to_string()
            } else if s.platform_gate_available() {
                i18n::t(crate::gate::LABEL).to_string()
            } else {
                i18n::t("settings.gate_os_store").to_string()
            };
            row()
                .key("settings/gate")
                .w_full()
                .min_h(46.0)
                .gap(10.0)
                .center_y()
                .px(2.0)
                .child(
                    text(i18n::t("settings.gate"))
                        .font(BODY)
                        .color(t.text)
                        .grow(1.0)
                        .truncate(),
                )
                .child(text(gate_value).font(CAPTION).color(t.muted).truncate())
        },
    ]);
    if s.lang_open {
        let mut picker = col()
            .key("settings/lang-picker")
            .role("radiogroup")
            .w_full()
            .gap(8.0)
            .child(lang_system_button(t, !s.prefs.locale_manual));
        let mut base = 0usize;
        for chunk in i18n::NAMES.chunks(3) {
            let mut line = row()
                .key(format!("settings/lang-row/{base}"))
                .w_full()
                .gap(8.0);
            for (i, name) in chunk.iter().enumerate() {
                line = line.child(lang_button(
                    t,
                    base + i,
                    name,
                    s.prefs.locale_manual && s.locale == base + i,
                ));
            }
            picker = picker.child(line);
            base += chunk.len();
        }
        security.push(picker);
    }
    let mut items = vec![
        ui::section(t, i18n::t("settings.security")).key("settings/security"),
        ui::card(t).children(security),
        ui::section(t, i18n::t("settings.cloud")),
        ui::card(t).children(vec![ui::nav_row(
            t,
            "settings/cloud",
            i18n::t("settings.cloud"),
            Some(
                if s.credentials.is_some() {
                    i18n::t("cloud.on")
                } else {
                    i18n::t("cloud.off")
                }
                .into(),
            ),
            |s: &mut State| s.open_cloud(),
        )]),
        ui::section(t, i18n::t("settings.backup")),
        ui::card(t).key("settings/card/backup").children(vec![
            ui::nav_row(
                t,
                "settings/trash",
                i18n::t("settings.trash"),
                trash_count_text(trash_count),
                |s: &mut State| s.go(Screen::Trash),
            ),
            ui::nav_row(
                t,
                "settings/backup",
                i18n::t("settings.backup"),
                None,
                |s: &mut State| s.go(Screen::Backup),
            ),
            ui::nav_row(
                t,
                "settings/about",
                i18n::t("settings.about"),
                None,
                |s: &mut State| s.go(Screen::About),
            ),
        ]),
        ui::section(t, i18n::t("settings.local_data")),
        ui::card(t).key("settings/card/local-data").children(vec![
            text(i18n::t("settings.clear_data_hint"))
                .font(CAPTION)
                .color(t.muted)
                .w_full()
                .wrap(),
            ui::danger(
                t,
                i18n::t("settings.clear_data"),
                "settings/clear-data",
                |s: &mut State| s.confirm_clear_data = true,
            ),
        ]),
    ];
    if s.mobile {
        // A phone has a status bar to clear and a bottom bar to tune; a desktop window
        // owns a titlebar and has no business exposing these device measurements.
        let layout = vec![
            px_row(
                t,
                k,
                "settings/layout/phone-top",
                i18n::t("settings.phone_top"),
                s.prefs.phone_top_pad,
                crate::prefs::PHONE_TOP_PAD_MIN,
                crate::prefs::PHONE_TOP_PAD_MAX,
                |s: &State| s.prefs.phone_top_pad,
                State::set_phone_top_pad,
            ),
            ui::divider(t),
            px_row(
                t,
                k,
                "settings/layout/bottom-h",
                i18n::t("settings.bottom_h"),
                s.prefs.bottom_bar_h,
                crate::prefs::BOTTOM_BAR_H_MIN,
                crate::prefs::BOTTOM_BAR_H_MAX,
                |s: &State| s.prefs.bottom_bar_h,
                State::set_bottom_bar_h,
            ),
            ui::divider(t),
            px_row(
                t,
                k,
                "settings/layout/bottom-y",
                i18n::t("settings.bottom_y"),
                s.prefs.bottom_content_y,
                crate::prefs::BOTTOM_CONTENT_Y_MIN,
                crate::prefs::BOTTOM_CONTENT_Y_MAX,
                |s: &State| s.prefs.bottom_content_y,
                State::set_bottom_content_y,
            ),
        ];
        // Keep the block where it has always sat on a phone: right after Security,
        // before Cloud sync.
        items.insert(2, ui::card(t).children(layout));
        items.insert(2, ui::section(t, i18n::t("settings.layout")));
    }
    if let Some(msg) = s.sync_message {
        items.push(ui::notice(t, i18n::t(msg)));
    }
    if let Some(detail) = &s.error_detail {
        items.push(ui::notice(
            t,
            format!("{}: {}", i18n::t("cloud.detail"), detail),
        ));
    }
    // The settings screen has no title bar, so there is no fixed band to hold the status
    // bar: the list itself carries the inset and scrolls under it (see `status_body`).
    ui::screen_under_status(
        "settings",
        t,
        ui::status_body(s, items),
        Some(ui::codes::nav(s, t)),
    )
}

#[allow(clippy::too_many_arguments)] // one row spec: label, range, getter, setter
fn px_row<G, F>(
    t: &AppTheme,
    k: &Kit,
    key: &str,
    label: &str,
    value: i32,
    min: i32,
    max: i32,
    get: G,
    set: F,
) -> El
where
    G: Fn(&State) -> i32 + Copy + 'static,
    F: Fn(&mut State, i32) + Clone + 'static,
{
    let dec = set.clone();
    let dec_get = get;
    let inc = set.clone();
    let inc_get = get;
    let change = set.clone();
    col()
        .key(key)
        .w_full()
        .gap(8.0)
        .child(
            text(label.to_string())
                .font(BODY)
                .color(t.text)
                .w_full()
                .truncate(),
        )
        .child(
            row()
                .key(format!("{key}/controls"))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(step_button(
                    t,
                    format!("{key}/minus"),
                    "−",
                    format!("{label} −"),
                    move |s: &mut State| {
                        let next = (dec_get(s) - 1).clamp(min, max);
                        dec(s, next);
                    },
                ))
                .child(
                    Slider::new(format!("{key}/slider"), value as f32)
                        .range(min as f32..=max as f32)
                        .step(1.0)
                        .label(label.to_string())
                        .hide_label()
                        .value_text(format!("{value}px"))
                        .width(170.0)
                        .on_change(move |s: &mut State, next, _done| {
                            change(s, (next.round() as i32).clamp(min, max));
                        })
                        .build(k),
                )
                .child(step_button(
                    t,
                    format!("{key}/plus"),
                    "+",
                    format!("{label} +"),
                    move |s: &mut State| {
                        let next = (inc_get(s) + 1).clamp(min, max);
                        inc(s, next);
                    },
                ))
                .child(
                    text(format!("{value}px"))
                        .key(format!("{key}/value"))
                        .font(CAPTION)
                        .color(t.muted)
                        .w(46.0)
                        .align(Align::End),
                ),
        )
}

fn step_button<F>(
    t: &AppTheme,
    key: impl Into<String>,
    glyph: &str,
    label: impl Into<String>,
    on: F,
) -> El
where
    F: Fn(&mut State) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(9.0)
        .center()
        .fill(t.surface_2)
        .border(1.0, t.line_strong)
        .hover(t.surface)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(glyph.to_string()).font(CAPTION).color(t.text))
}

fn trash_count_text(n: usize) -> Option<String> {
    if n == 0 {
        None
    } else {
        Some(i18n::number(n as i64))
    }
}

fn lock_labels() -> Vec<String> {
    crate::prefs::AUTO_LOCK_CHOICES
        .iter()
        .map(|&min| {
            if min == 0 {
                i18n::t("settings.lock_never").to_string()
            } else {
                i18n::f("settings.lock_minutes", "value", &min.to_string())
            }
        })
        .collect()
}

fn lock_label(min: u32, labels: &[String]) -> String {
    let index = crate::prefs::AUTO_LOCK_CHOICES
        .iter()
        .position(|&m| m == min)
        .unwrap_or(2);
    labels[index].clone()
}

fn theme_name(o: u8) -> &'static str {
    match o {
        1 => "settings.light",
        2 => "settings.dark",
        _ => "settings.system",
    }
}

fn lang_button(t: &AppTheme, index: usize, label: &str, selected: bool) -> El {
    row()
        .key(format!("settings/lang/{index}"))
        .role("radio")
        .label(label.to_string())
        .checked(selected)
        .focusable(true)
        .grow(1.0)
        .h(40.0)
        .radius(12.0)
        .center()
        .fill(if selected { t.brand_soft } else { t.surface_2 })
        .border(1.0, if selected { t.brand } else { t.line })
        .on_press(move |s: &mut State| {
            s.set_locale(index);
            s.lang_open = false;
        })
        .child(
            text(label.to_string())
                .font(LABEL)
                .color(if selected { t.brand } else { t.text }),
        )
}

/// "Follow the OS" is a language option too: picking a language by hand used to be a
/// one-way door, with no way back to automatic detection.
fn lang_system_button(t: &AppTheme, selected: bool) -> El {
    row()
        .key("settings/lang/system")
        .role("radio")
        .label(i18n::t("settings.language_system"))
        .checked(selected)
        .focusable(true)
        .w_full()
        .h(40.0)
        .radius(12.0)
        .center()
        .fill(if selected { t.brand_soft } else { t.surface_2 })
        .border(1.0, if selected { t.brand } else { t.line })
        .on_press(|s: &mut State| {
            s.use_system_locale();
            s.lang_open = false;
        })
        .child(
            text(i18n::t("settings.language_system"))
                .font(LABEL)
                .color(if selected { t.brand } else { t.text }),
        )
}

pub fn cloud(s: &State, t: &AppTheme, k: &Kit) -> El {
    if let Some(c) = &s.credentials {
        let last = if s.last_sync_ms == 0 {
            i18n::t("cloud.never").to_string()
        } else {
            i18n::relative_time(crate::model::now_ms() - s.last_sync_ms)
        };
        let mut items = vec![col()
            .w_full()
            .gap(8.0)
            .padding(14.0)
            .radius(16.0)
            .fill(t.brand_soft)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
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
                &i18n::number(s.device_count as i64),
            ),
            status_row(s, t),
        ]));
        if let Some(msg) = s.sync_message {
            items.push(ui::notice(t, i18n::t(msg)));
        }
        if let Some(detail) = &s.error_detail {
            items.push(ui::notice(
                t,
                format!("{}: {}", i18n::t("cloud.detail"), detail),
            ));
        }
        if s.net_busy() {
            items.push(progress_card(s, t));
        }
        items.push(
            row()
                .w_full()
                .gap(10.0)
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
            ui::header(s, t, i18n::t("cloud.title"), true, None),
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
            &s.cloud_token,
            |s: &mut State| &mut s.cloud_token,
            i18n::t("cloud.token"),
            true,
        ),
    );
    let mut items = vec![
        col()
            .w_full()
            .gap(10.0)
            .padding(4.0)
            .child(icons::cloud(32.0, t.brand))
            .child(text(i18n::t("cloud.note")).font(BODY).color(t.muted).wrap()),
        token,
    ];
    if let Some(err) = s.sync_error {
        items.push(ui::notice(t, i18n::t(err)));
    }
    if let Some(detail) = &s.error_detail {
        items.push(ui::notice(
            t,
            format!("{}: {}", i18n::t("cloud.detail"), detail),
        ));
    }
    if s.cloud_busy {
        items.push(progress_card(s, t));
    }
    let mut footer = vec![ui::primary_tx(
        t,
        i18n::t("cloud.import"),
        "cloud/import",
        !s.cloud_busy && !s.cloud_token.text.trim().is_empty(),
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
        ui::header(s, t, i18n::t("cloud.title"), true, None),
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
        .gap(6.0)
        .padding(12.0)
        .radius(12.0)
        .fill(t.brand_soft)
        .child(
            row()
                .key("cloud/progress/stage")
                .w_full()
                .gap(8.0)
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

fn info_row(t: &AppTheme, label: &str, value: &str) -> El {
    row()
        .w_full()
        .min_h(38.0)
        .center_y()
        .child(text(label.to_string()).font(LABEL).color(t.muted).grow(1.0))
        .child(text(value.to_string()).font(MONO).color(t.text).truncate())
}

fn status_row(s: &State, t: &AppTheme) -> El {
    let color: Color = match s.sync {
        SyncState::Idle => t.ok,
        SyncState::Pending(_) | SyncState::Running => t.warn,
        SyncState::Blocked | SyncState::Conflict(_) => t.danger,
    };
    row()
        .w_full()
        .min_h(38.0)
        .center_y()
        .child(
            text(i18n::t("cloud.status"))
                .font(LABEL)
                .color(t.muted)
                .grow(1.0),
        )
        .child(
            row()
                .gap(6.0)
                .child(el().size(7.0, 7.0).radius(4.0).fill(color))
                .child(text(i18n::t(s.sync_label())).font(CAPTION).color(color)),
        )
}

pub fn backup(s: &State, t: &AppTheme) -> El {
    let mut items: Vec<El> = Vec::new();
    if let Some(msg) = s.sync_message {
        items.push(ui::notice(t, i18n::t(msg)));
    }
    let can_export = !s.entries.is_empty();

    // Branch 1: another installation of this app. Each symbol carries complete records.
    let mut same = ui::card(t)
        .key("backup/same")
        // 14 pt keeps the card padding off the full-width symbol.
        .padding(14.0)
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
    if s.transfer_qr.is_some() {
        same = same.child(transfer_card(s, t));
    }
    items.push(same);
    if s.transfer_qr.is_some() && s.transfer_skipped > 0 {
        items.push(ui::notice(
            t,
            i18n::plural!("backup.skipped", s.transfer_skipped),
        ));
    }

    // Branch 2: Google Authenticator-compatible migration codes.
    let mut google = ui::card(t)
        .key("backup/google-method")
        .padding(14.0)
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
    if s.google_export.qr.is_some() {
        google = google.child(google_card(s, t));
    }
    items.push(google);
    if let Some(err) = s.google_export.error {
        items.push(ui::notice(t, i18n::t(err)));
    } else if s.google_export.qr.is_some() && s.google_export.skipped() > 0 {
        items.push(ui::notice(
            t,
            i18n::plural!("backup.skipped", s.google_export.skipped()),
        ));
    }

    ui::screen(
        s,
        "backup",
        t,
        ui::header(s, t, i18n::t("backup.title"), true, None),
        // Slightly tighter than the default body padding: a card reads as a block,
        // so the full 18 pt below the 50 pt header looks like a gap.
        ui::body(items).pt(12.0),
        None,
    )
}

/// The same-app transfer: one plaintext symbol per batch, paged by hand because the
/// other device captures each frame as a screenshot. Auto-rotation would make that
/// capture a reflex test.
fn transfer_card(s: &State, t: &AppTheme) -> El {
    let Some(px) = &s.transfer_qr else {
        return col();
    };
    let dx = s
        .qr_drag
        .filter(|d| d.key == "backup/qr")
        .map_or(0.0, |d| d.dx);
    let mut card = col().key("backup/transfer").w_full().gap(10.0).child(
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
                            s.qr_drag = Some(QrDrag {
                                key: "backup/qr",
                                dx: 0.0,
                            });
                        }
                        Phase::Move => {
                            s.qr_drag = Some(QrDrag {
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
                            s.qr_drag = None;
                        }
                    },
                ),
        ),
    );
    if s.transfer_qr_frames.len() > 1 {
        card = card.child(qr_nav_row(
            t,
            "backup",
            s.transfer_qr_index,
            s.transfer_qr_frames.len(),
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
            i18n::plural!("backup.exported", s.transfer_exported),
            i18n::plural!("backup.qr_count", s.transfer_qr_frames.len()),
        ))
        .key("backup/qr-stats")
        .font(CAPTION)
        .color(t.text),
    )
}

/// Google Authenticator-compatible branch. Same plaintext warning, different format.
fn google_card(s: &State, t: &AppTheme) -> El {
    let Some(px) = &s.google_export.qr else {
        return col();
    };
    let dx = s
        .qr_drag
        .filter(|d| d.key == "backup/google-qr")
        .map_or(0.0, |d| d.dx);
    let mut card = col().key("backup/google").w_full().gap(10.0).child(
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
                            s.qr_drag = Some(QrDrag {
                                key: "backup/google-qr",
                                dx: 0.0,
                            });
                        }
                        Phase::Move => {
                            s.qr_drag = Some(QrDrag {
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
                            s.qr_drag = None;
                        }
                    },
                ),
        ),
    );
    if s.google_export.batches.len() > 1 {
        card = card.child(qr_nav_row(
            t,
            "backup/google",
            s.google_export.index,
            s.google_export.batches.len(),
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
            i18n::plural!("backup.exported", s.google_export.exported),
            i18n::plural!("backup.qr_count", s.google_export.batches.len()),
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
        .gap(10.0)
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
        .px(14.0)
        .radius(10.0)
        .center()
        .fill(t.surface_2)
        .border(1.0, t.line_strong)
        .hover(t.surface)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(label.to_string()).font(LABEL).color(t.text))
}

/// Import accounts from a Google Authenticator transfer QR. The scanned payload is a
/// preview; nothing is written until the user confirms. Desktop has no camera, so the
/// screenshot arrives through the clipboard just like the TQ1 restore frames do.
pub fn import_google(s: &State, t: &AppTheme, _k: &Kit) -> El {
    let g = &s.google_import;
    let mut items: Vec<El> = vec![
        col()
            .w_full()
            .gap(8.0)
            .padding(4.0)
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
            .gap(8.0)
            .padding(14.0)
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
                s.google_import.error = Some("google.invalid");
                return;
            }
            if let Err(e) = s.persist() {
                crate::diag::error("google/import", &e);
                s.google_import.error = Some("google.failed");
                return;
            }
            s.show_toast(i18n::plural!("google.done", n), tx.clock());
            s.screen = Screen::Codes;
        },
    )];
    ui::screen(
        s,
        "google-import",
        t,
        ui::header(s, t, i18n::t("google.title"), true, None),
        ui::body(items),
        Some(ui::footer(footer)),
    )
}

/// Import accounts from this app's plaintext transfer QR. The payload carries complete
/// records, so the preview can show exactly what will be written — no key, no guessing.
pub fn import_transfer(s: &State, t: &AppTheme) -> El {
    let tr = &s.transfer_import;
    let mut items: Vec<El> = vec![
        col()
            .w_full()
            .gap(8.0)
            .padding(4.0)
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
            .gap(8.0)
            .padding(14.0)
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
                s.transfer_import.error = Some("transfer.invalid");
                return;
            }
            if let Err(e) = s.persist() {
                crate::diag::error("transfer/import", &e);
                s.transfer_import.error = Some("transfer.failed");
                return;
            }
            s.show_toast(i18n::plural!("transfer.done", n), tx.clock());
            s.screen = Screen::Codes;
        },
    )];
    ui::screen(
        s,
        "transfer-import",
        t,
        ui::header(s, t, i18n::t("transfer.title"), true, None),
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

pub fn about(s: &State, t: &AppTheme) -> El {
    // The copy is one pitch sentence followed by the details; drawing the pitch
    // as its own line keeps the page from reading as a single grey block.
    let (lead, detail) = lead_sentence(i18n::t("about.body"));
    let mut blurb = col().w_full().gap(10.0).items_center().px(4.0).child(
        text(lead)
            .key("about/lead")
            .font(BODY)
            .color(t.text)
            .align(Align::Center)
            .wrap(),
    );
    if !detail.is_empty() {
        let mut note = text(detail)
            .key("about/note")
            .font(BODY.lh(20.0))
            .color(t.muted)
            .align(Align::Start)
            .wrap();
        // "D1 Read/Write" is one permission, not two words to split a line on.
        if let Some(at) = detail.find("D1 Read/Write") {
            note = note.no_wrap_range(at..at + "D1 Read/Write".len());
        }
        blurb = blurb.child(note);
    }
    ui::screen(
        s,
        "about",
        t,
        ui::header(s, t, i18n::t("settings.about"), true, None),
        ui::body(vec![col()
            .w_full()
            .gap(12.0)
            .pt(20.0)
            .items_center()
            .child(icons::shield(44.0, t.brand))
            .child(text("TOTP Vault 1.0").font(ui::TITLE).color(t.text))
            .child(blurb)]),
        None,
    )
}

/// Splits the about copy at its first sentence end ("。" or "."), returning
/// the lead sentence without that terminator (it is a heading here, not a
/// sentence) and the remaining detail text. A string without a sentence break
/// stays one lead line.
fn lead_sentence(copy: &str) -> (&str, &str) {
    let end = copy.char_indices().find(|(_, c)| matches!(c, '。' | '.'));
    match end {
        Some((at, mark)) if at + mark.len_utf8() < copy.len() => {
            (&copy[..at], copy[at + mark.len_utf8()..].trim_start())
        }
        _ => (copy, ""),
    }
}
