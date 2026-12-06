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
    if !s.requires_immediate_lock() {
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
        ui::nav_row(
            t,
            "settings/gate",
            i18n::t("settings.gate"),
            Some(i18n::t(s.gate_kind().label()).into()),
            |s: &mut State| s.open_pin_sheet(),
        ),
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
        items.push(ui::section(t, i18n::t("settings.layout")));
        items.push(ui::card(t).children(layout));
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
                        .font(MONO)
                        .color(t.muted)
                        .w(52.0)
                        .align(Align::End)
                        .truncate(),
                ),
        )
}

fn step_button<F>(t: &AppTheme, key: String, glyph: &str, label: String, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w(44.0)
        .h(44.0)
        .center()
        .radius(12.0)
        .fill(t.surface)
        .border(1.0, t.line)
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(glyph.to_string()).font(BODY).color(t.text))
}

fn lang_system_button(t: &AppTheme, selected: bool) -> El {
    lang_chip(
        t,
        "settings/lang/system",
        i18n::t("settings.language_system"),
        selected,
        |s: &mut State| s.use_system_locale(),
    )
}

fn lang_button(t: &AppTheme, index: usize, name: &str, selected: bool) -> El {
    lang_chip(
        t,
        &format!("settings/lang/{index}"),
        name,
        selected,
        move |s: &mut State| s.set_locale(index),
    )
}

fn lang_chip<F>(t: &AppTheme, key: &str, label: &str, selected: bool, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    let mut chip = row()
        .key(key)
        .role("radio")
        .label(label.to_string())
        .checked(selected)
        .focusable(true)
        .h(40.0)
        .grow(1.0)
        .center()
        .radius(10.0)
        .border(1.0, if selected { t.brand } else { t.line })
        .fill(if selected { t.surface_2 } else { t.surface })
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(
            text(label.to_string())
                .font(CAPTION)
                .color(if selected { t.brand } else { t.text })
                .truncate(),
        );
    chip
}

fn lock_labels() -> Vec<String> {
    crate::prefs::AUTO_LOCK_CHOICES
        .iter()
        .map(|minutes| {
            if *minutes == 0 {
                i18n::t("settings.lock_never").to_string()
            } else {
                i18n::f("settings.lock_minutes", "value", &minutes.to_string())
            }
        })
        .collect()
}

fn lock_label(minutes: u32, labels: &[String]) -> String {
    crate::prefs::AUTO_LOCK_CHOICES
        .iter()
        .position(|choice| *choice == minutes)
        .and_then(|index| labels.get(index).cloned())
        .unwrap_or_else(|| i18n::t("settings.lock_never").to_string())
}

fn theme_name(theme: u8) -> &'static str {
    match theme {
        1 => "settings.light",
        2 => "settings.dark",
        _ => "settings.system",
    }
}

fn trash_count_text(count: usize) -> Option<String> {
    (count > 0).then(|| i18n::number(count as i64))
}