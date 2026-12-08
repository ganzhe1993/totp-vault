//! Settings, cloud sync, backup/recovery and the about page.

use rune::tok::motion;
use rune::{col, el, row, text, Align, Color, Drag, El, ImageFilter, Phase};
use rune_kit::{Kit, Select, SelectAppearance, Slider};

use crate::i18n;
use crate::model::{QrDrag, ScanTarget, Screen, State, SyncState, ThemeChoice};
use crate::theme::{metrics, AppTheme};
use crate::ui::{self, icons, BODY, CAPTION, HEADING, LABEL, MONO};

mod about;
mod backup;
mod cloud;
mod page;
mod transfer;

pub use about::about;
pub use backup::backup;
pub use cloud::cloud;
pub use page::settings;
pub use transfer::{import_google, import_transfer};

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
        .gap(metrics::n(4))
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
                .gap(metrics::n(4))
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

fn theme_name(choice: ThemeChoice) -> &'static str {
    match choice {
        ThemeChoice::Light => "settings.light",
        ThemeChoice::Dark => "settings.dark",
        ThemeChoice::System => "settings.system",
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

fn info_row(t: &AppTheme, label: &str, value: &str) -> El {
    row()
        .w_full()
        .min_h(38.0)
        .center_y()
        .child(text(label.to_string()).font(LABEL).color(t.muted).grow(1.0))
        .child(text(value.to_string()).font(MONO).color(t.text).truncate())
}

fn status_row(s: &State, t: &AppTheme) -> El {
    let color: Color = match s.net.sync {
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
                .gap(metrics::n(3))
                .child(el().size(7.0, 7.0).radius(4.0).fill(color))
                .child(text(i18n::t(s.sync_label())).font(CAPTION).color(color)),
        )
}
