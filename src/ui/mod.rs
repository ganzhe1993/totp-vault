//! Shared drawing: chrome, cards, buttons, fields, sheets and small icons.

use rune::tok::motion;
use rune::{
    canvas_with, col, el, row, text, Align, Color, Drag, El, Phase, Shape, TextCase, TextStyle,
    Transition,
};
use rune_kit::{Field, Kit, TextInput};

use crate::model::State;
use crate::theme::{metrics, AppTheme};

pub mod codes;
pub mod icons;
pub mod scan;
pub mod session;
pub mod settings;

pub const TITLE: TextStyle = TextStyle::new(22.0, 600.0);
pub const HEADING: TextStyle = TextStyle::new(16.0, 600.0);
pub const BODY: TextStyle = TextStyle::new(14.0, 450.0);
pub const LABEL: TextStyle = TextStyle::new(13.0, 550.0);
pub const CAPTION: TextStyle = TextStyle::new(12.0, 450.0);
pub const MICRO: TextStyle = TextStyle::new(10.5, 600.0);
pub const CODE: TextStyle = TextStyle::new(27.0, 620.0).mono();
pub const MONO: TextStyle = TextStyle::new(12.5, 450.0).mono();

pub fn section(t: &AppTheme, label: impl Into<String>) -> El {
    text(label.into())
        .font(MICRO)
        .color(t.faint)
        .w_full()
        .text_case(TextCase::Uppercase)
}

pub fn header(s: &State, t: &AppTheme, title: impl Into<String>, trailing: Option<El>) -> El {
    // The bar itself keeps its layout height; only its content is shifted, so a
    // vertical tweak cannot push the scrollable body out of place.
    let mut content = row()
        .key("header/content")
        .w_full()
        .h_full()
        .center_y()
        .gap(metrics::n(3))
        .px(metrics::PAD)
        .offset(0.0, s.top_content_y());
    if s.screen.has_back() {
        content = content.child(icon_button(
            t,
            icons::back(18.0, t.text),
            "header/back",
            crate::i18n::t("common.back"),
            |s: &mut State| s.back(),
        ));
    } else {
        content = content.child(el().w(6.0));
    }
    let title = title.into();
    if !title.is_empty() {
        content = content.child(text(title).font(HEADING).color(t.text).grow(1.0).truncate());
    } else {
        // No title: keep a growing filler so a trailing element stays right-aligned.
        content = content.child(el().grow(1.0));
    }
    if let Some(trailing) = trailing {
        content = content.child(trailing);
    }
    row().key("header").w_full().h(s.top_bar_h()).child(content)
}

pub fn icon_button<F>(t: &AppTheme, icon: El, key: &str, label: impl Into<String>, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label(label.into())
        .focusable(true)
        .size(34.0, 34.0)
        .radius(17.0)
        .center()
        // A rest fill keeps the arrow readable against the page in both themes; hover
        // lifts it one step instead of introducing the background on approach.
        .fill(t.surface_2)
        .border(1.0, t.line)
        .hover(lighten(t.surface_2, t.dark))
        .press(t.line_strong)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(icon)
}

/// The gap between a page's sections, shared by `body` and `status_body` so their
/// top spacing stays the same. It matches `metrics::PAD` so a page reads as one grid.
pub(crate) const BODY_GAP: f32 = metrics::PAD;

fn body_with(key: &str, children: Vec<El>, pad: f32, padding_top: f32, gap: f32) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(Default::default())
        // The list's empty space is the tap target that puts a swiped card back.
        .on_background_press(|s: &mut State| s.swipe = None)
        .gap(gap)
        .padding(pad)
        .pb(0.0)
        .pt(padding_top)
        .children(children)
}

fn with_bottom_space(children: impl IntoIterator<Item = El>, gap: f32) -> Vec<El> {
    // A scroll viewport's bottom padding is not part of its scrollable extent:
    // scrolled to the end, the last card would sit flush against the footer below it.
    // Put the breathing room in the content instead, where scrolling cannot eat it.
    // A page that ends in the bottom navigation does not need this: the bar carries an
    // inset of its own and the viewport stops there (see `codes::nav`).
    let mut children: Vec<El> = children.into_iter().collect();
    children.push(el().key("body/bottom-space").w_full().h(gap).a11y_hidden());
    children
}

pub fn body(children: impl IntoIterator<Item = El>) -> El {
    body_with(
        "body",
        with_bottom_space(children, BODY_GAP),
        metrics::PAD,
        metrics::PAD,
        BODY_GAP,
    )
}

/// A page body that starts flush under a fixed header: the header already carries the
/// gap below itself, so the body must not add a second one (the vault list). The bottom
/// navigation below it carries its own inset, so the list stops one inset above the bar
/// exactly as it starts one inset below the search row.
pub fn body_flush(children: impl IntoIterator<Item = El>) -> El {
    body_with(
        "body",
        children.into_iter().collect(),
        metrics::PAD,
        0.0,
        BODY_GAP,
    )
}

/// The body of a page without a fixed header (Settings). The viewport reaches the top of
/// the window and the status-bar inset is its first content row, so scrolling slides the
/// sections under a transparent status band instead of clipping them at a dead strip.
/// On desktop the inset is zero and the first section lands exactly where `body` puts it.
pub fn status_body(s: &State, children: impl IntoIterator<Item = El>) -> El {
    // Settings ends in the bottom navigation, which owns the inset itself.
    let mut children: Vec<El> = children.into_iter().collect();
    // The first gap is part of the page's breathing room: the spacer only carries the
    // rest of the inset plus one PAD, minus the section gap that follows it.
    let inset = if s.mobile { s.phone_top_inset() } else { 0.0 };
    children.insert(
        0,
        el().key("body/status-space")
            .w_full()
            .h(inset + metrics::PAD - BODY_GAP)
            .a11y_hidden(),
    );
    let mut body = body_with("settings/body", children, metrics::PAD, 0.0, BODY_GAP);
    // There is no fixed header to paint the band on a phone, so a section scrolling up
    // must not run under the clock at full strength. The fade spans exactly the inset the
    // user set (the status-bar band): the page colour at the top edge, clear content
    // below it. At rest nothing is hidden, so no fade is drawn; desktop keeps its
    // titlebar and gets none.
    if s.mobile {
        body = body.scroll_edge_fade(s.phone_top_inset().max(20.0));
    }
    // Settings' subpages are separate screens, so this viewport is destroyed when one
    // opens. Remember where it stood and put the list back when it mounts again: a back
    // press belongs on the row it came from, not at the top of the page.
    let saved = s.settings_scroll.clone();
    body.on_scroll_offset(move |at: rune::ScrollPos| {
        saved.set(at.offset[1]);
    })
    .on_mount(|s: &mut State, tx: &mut rune::Tx| {
        let y = s.settings_scroll.get();
        if y > 0.0 {
            tx.scroll_to_instant("settings/body", 0.0, y);
        }
    })
}

pub fn footer(children: impl IntoIterator<Item = El>) -> El {
    col()
        .key("footer")
        .w_full()
        .gap(metrics::n(4))
        .px(metrics::PAD)
        .pb(metrics::n(35))
        .pt(metrics::n(4))
        .children(children)
}

pub fn card(t: &AppTheme) -> El {
    col()
        .w_full()
        .gap(metrics::n(5))
        .padding(metrics::n(8))
        .radius(metrics::CARD_RADIUS)
        .fill(t.surface)
        .border(1.0, t.line)
}

pub fn divider(t: &AppTheme) -> El {
    el().w_full().h(1.0).fill(t.line)
}

pub fn primary<F>(t: &AppTheme, label: impl Into<String>, key: &str, enabled: bool, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    let label = label.into();
    let base = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(enabled)
        .w_full()
        .h(50.0)
        .radius(15.0)
        .center()
        .motion(motion::SNAPPY)
        .child(
            text(label)
                .font(LABEL)
                .color(if enabled { t.on_brand } else { t.faint })
                .truncate(),
        );
    if enabled {
        base.fill(t.brand)
            .hover(lighten(t.brand, t.dark))
            .press_scale(0.985)
            .on_press(on)
    } else {
        base.fill(t.surface_2).border(1.0, t.line)
    }
}
pub fn primary_tx<F>(t: &AppTheme, label: impl Into<String>, key: &str, enabled: bool, on: F) -> El
where
    F: Fn(&mut State, &mut rune::Tx) + 'static,
{
    let label = label.into();
    let base = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(enabled)
        .w_full()
        .h(50.0)
        .radius(15.0)
        .center()
        .motion(motion::SNAPPY)
        .child(
            text(label)
                .font(LABEL)
                .color(if enabled { t.on_brand } else { t.faint })
                .truncate(),
        );
    if enabled {
        base.fill(t.brand)
            .hover(lighten(t.brand, t.dark))
            .press_scale(0.985)
            .on_press_tx(on)
    } else {
        base.fill(t.surface_2).border(1.0, t.line)
    }
}

pub fn secondary<F>(t: &AppTheme, label: impl Into<String>, key: &str, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    let label = label.into();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(44.0)
        .radius(14.0)
        .center()
        .fill(t.surface)
        .border(1.0, t.line_strong)
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(label).font(LABEL).color(t.text).truncate())
}

/// [`secondary`] for a handler that needs `Tx` (clipboard, file dialog, copy), with an
/// optional leading icon.
pub fn secondary_tx<F>(
    t: &AppTheme,
    icon: Option<El>,
    label: impl Into<String>,
    key: &str,
    on: F,
) -> El
where
    F: Fn(&mut State, &mut rune::Tx) + 'static,
{
    let label = label.into();
    let mut content = row().gap(metrics::n(4)).center_y();
    if let Some(icon) = icon {
        content = content.child(icon);
    }
    content = content.child(text(label.clone()).font(LABEL).color(t.text).truncate());
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(44.0)
        .radius(14.0)
        .center()
        .fill(t.surface)
        .border(1.0, t.line_strong)
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press_tx(on)
        .child(content)
}

pub fn danger<F>(t: &AppTheme, label: impl Into<String>, key: &str, on: F) -> El
where
    F: Fn(&mut State) + 'static,
{
    let label = label.into();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(44.0)
        .radius(14.0)
        .center()
        .fill(t.danger_soft)
        .hover(t.danger.alpha(0.2))
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(label).font(LABEL).color(t.danger).truncate())
}

/// Like danger, but for a handler that needs Tx (a failed write shows its toast).
pub fn danger_tx<F>(t: &AppTheme, label: impl Into<String>, key: &str, on: F) -> El
where
    F: Fn(&mut State, &mut rune::Tx) + 'static,
{
    let label = label.into();
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .h(44.0)
        .radius(14.0)
        .center()
        .fill(t.danger_soft)
        .hover(t.danger.alpha(0.2))
        .motion(motion::SNAPPY)
        .on_press_tx(on)
        .child(text(label).font(LABEL).color(t.danger).truncate())
}

pub fn nav_row<F>(
    t: &AppTheme,
    key: &str,
    title: impl Into<String>,
    value: Option<String>,
    on: F,
) -> El
where
    F: Fn(&mut State) + 'static,
{
    let title = title.into();
    let mut right = row().gap(metrics::n(3)).center_y();
    if let Some(value) = value {
        right = right.child(text(value).font(CAPTION).color(t.muted).truncate());
    }
    right = right.child(icons::chevron(14.0, t.faint));
    row()
        .key(key)
        .role("button")
        .label(title.clone())
        .focusable(true)
        .w_full()
        .min_h(46.0)
        .gap(metrics::n(5))
        .center_y()
        .radius(10.0)
        .px(metrics::n(1))
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press(on)
        .child(text(title).font(BODY).color(t.text).grow(1.0).truncate())
        .child(right)
}

pub fn input<S, F>(
    k: &Kit,
    key: &str,
    edit: &rune::TextEdit,
    field: F,
    placeholder: &str,
    secure: bool,
) -> El
where
    S: 'static,
    F: for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + Clone + 'static,
{
    let mut input = TextInput::new(edit)
        .placeholder(placeholder)
        .width(None)
        .height(metrics::FIELD_H)
        .on_edit(field);
    if secure {
        input = input.secure();
    }
    input.build(k).key(key)
}

pub fn labelled(k: &Kit, label: impl Into<String>, control: El) -> El {
    Field::new().label(label).control(control).build(k)
}

/// A calm in-progress line: neutral surface, brand text. Unlike [`notice`], a job that is
/// still working should not look like a warning.
pub fn status(t: &AppTheme, message: impl Into<String>) -> El {
    row()
        .w_full()
        .gap(metrics::n(4))
        .padding(metrics::n(6))
        .radius(12.0)
        .fill(t.surface)
        .border(1.0, t.line)
        .child(
            text(message.into())
                .font(CAPTION)
                .color(t.brand)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

pub fn notice(t: &AppTheme, message: impl Into<String>) -> El {
    row()
        .w_full()
        .gap(metrics::n(4))
        .padding(metrics::n(6))
        .radius(12.0)
        .fill(t.warn_soft)
        .child(
            // `wrap_anywhere`, not `wrap`: a notice can carry a token with no spaces in
            // it (a url, a path, a fingerprint), and word wrapping lets that run straight
            // out of the card.
            text(message.into())
                .font(CAPTION)
                .color(t.text)
                .grow(1.0)
                .min_w(0.0)
                .w_full()
                .wrap_anywhere(),
        )
}

/// The sync banner stack: the state line, then the reason in the app's own words.
/// A raw transport error never reaches the screen — it is English library text with the
/// API url inside, and the worker already wrote it, redacted, to the log.
pub fn sync_notices(s: &State, t: &AppTheme) -> Vec<El> {
    let mut items = Vec::new();
    if let Some(message) = s.net.sync_message {
        items.push(notice(t, crate::i18n::t(message)));
    }
    if let Some(key) = s.net.sync_error {
        items.push(notice(t, crate::i18n::t(key)));
    }
    if let Some(detail) = &s.net.error_detail {
        items.push(notice(t, detail.clone()));
    }
    items
}

pub fn empty(t: &AppTheme, glyph: El, title: impl Into<String>, body: impl Into<String>) -> El {
    col()
        .w_full()
        .gap(metrics::n(5))
        .padding(metrics::n(14))
        .items_center()
        .child(
            el().size(58.0, 58.0)
                .radius(29.0)
                .center()
                .fill(t.surface_2)
                .child(glyph),
        )
        .child(
            text(title.into())
                .font(HEADING)
                .color(t.text)
                .align(Align::Center),
        )
        .child(
            text(body.into())
                .font(BODY)
                .color(t.muted)
                .w_full()
                .wrap()
                .align(Align::Center),
        )
}

pub fn toast(t: &AppTheme, message: &str, undo: bool) -> El {
    let mut pill = row()
        .key("toast")
        .role("status")
        .label(message.to_string())
        .h(40.0)
        .max_w(340.0)
        .px(metrics::n(7))
        .gap(metrics::n(5))
        .radius(20.0)
        .center()
        .fill(if t.dark { t.surface_2 } else { t.text })
        .border(1.0, t.line_strong)
        .shadow(10.0, 22.0, t.shadow)
        .child(
            text(message.to_string())
                .font(LABEL)
                .color(if t.dark { t.text } else { Color::WHITE })
                .truncate(),
        );
    if undo {
        pill = pill.child(
            row()
                .key("toast/undo")
                .role("button")
                .label(crate::i18n::t("undo.action"))
                .focusable(true)
                .px(metrics::n(4))
                .py(metrics::n(2))
                .radius(10.0)
                .fill(t.brand)
                .on_press_tx(|s: &mut State, tx: &mut rune::Tx| {
                    if let Some(id) = s.undo_key.take() {
                        if s.restore(&id) {
                            s.persist_or_report(Some(tx.clock()));
                        }
                    }
                })
                .child(
                    text(crate::i18n::t("undo.action"))
                        .font(CAPTION)
                        .color(t.on_brand),
                ),
        );
    }
    pill
}

/// Modal sheet, shared by the confirm dialogs. It floats centred in the window both ways
/// (a CSS `place-items: center` scrim) and spans 90% of the window width — the Rune take
/// on `width: 90vw`, matching the modal sheets in `view.rs`.
pub fn sheet<F>(
    t: &AppTheme,
    vw: f32,
    title: impl Into<String>,
    body: impl Into<String>,
    actions: Vec<El>,
    on_dismiss: F,
) -> El
where
    F: Fn(&mut State) + Clone + 'static,
{
    let dismiss = on_dismiss.clone();
    col()
        .key("sheet")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_center()
        .items_center()
        .fill(Color::BLACK.alpha(0.45))
        .on_press(move |s: &mut State| dismiss(s))
        .child(
            col()
                .key("sheet/panel")
                .w(vw * 0.9)
                .gap(metrics::n(6))
                .padding(metrics::n(10))
                .pb(metrics::n(12))
                .radius(24.0)
                .fill(t.surface)
                .border(1.0, t.line)
                .shadow(-8.0, 40.0, t.shadow)
                .child(
                    text(title.into())
                        .font(HEADING)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .child(text(body.into()).font(BODY).color(t.muted).w_full().wrap())
                .child(el().h(4.0))
                .children(actions),
        )
}

/// How far right a page drag travels before its release counts as the back button. A
/// short nudge springs back, as a card's swipe does; the gesture is never a tap.
pub const BACK_SWIPE_MIN: f32 = 64.0;

/// Wrap a screen that has a back button so a left-to-right drag anywhere on it returns,
/// exactly as that button does. Sideways is the gesture's axis, so the page under it still
/// pans vertically and a card's own swipe keeps its press.
///
/// The state decides which screens to wrap ([`crate::model::Screen::has_back`]), so the gesture exists
/// exactly where the button is drawn. Touch and mouse both work: a finger is claimed once it
/// leaves the touch slop, a mouse once it travels past the drag threshold.
pub fn back_swipe(screen: El) -> El {
    col()
        .key("back-swipe")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .touch_drag_axis(true)
        .claims_drag_axis(true)
        .on_drag(|s: &mut State, d: &mut Drag, _tx: &mut rune::Tx| {
            // Only a release that travelled far enough to the right returns: a pull that
            // comes back, a leftward swipe or a cancelled gesture does nothing.
            if d.phase == Phase::Up && !d.cancelled() && d.dx >= BACK_SWIPE_MIN && d.dx > d.dy.abs()
            {
                s.back();
            }
        })
        .child(screen)
}

fn page(name: &'static str, t: &AppTheme, header: Option<El>, body: El, footer: Option<El>) -> El {
    let mut root = col()
        .key(format!("screen/{name}"))
        .w_full()
        // The window titlebar band (when the platform has one) takes the first points of the
        // window; the screen fills what is left so its 390×844 content keeps its height.
        .grow(1.0)
        .min_h(0.0)
        .fill(t.bg)
        .transition(Transition::opacity());
    if let Some(header) = header {
        root = root.child(header);
    }
    root = root.child(body);
    if let Some(footer) = footer {
        root = root.child(footer);
    }
    root
}

pub fn screen(
    s: &State,
    name: &'static str,
    t: &AppTheme,
    header: El,
    body: El,
    footer: Option<El>,
) -> El {
    // iOS/Android run edge-to-edge under the status bar. A page with a fixed header insets
    // the whole page: the header holds the band, so nothing scrolls into it. The value is
    // the absolute phone-top setting, not the platform safe area.
    page(name, t, Some(header), body, footer).pt(if s.mobile { s.phone_top_inset() } else { 0.0 })
}

/// A page with no fixed header (Settings): its body carries the status-bar inset itself
/// (see [`status_body`]), so the page itself takes no top padding and content scrolls
/// under the status band rather than being clipped below a dead strip.
pub fn screen_under_status(name: &'static str, t: &AppTheme, body: El, footer: Option<El>) -> El {
    page(name, t, None, body, footer)
}

pub fn lighten(c: Color, dark: bool) -> Color {
    let [l, a, b, alpha] = c.to_oklab();
    let step = if dark { 0.06 } else { -0.05 };
    Color::from_oklab([(l + step).clamp(0.0, 1.0), a, b, alpha])
}

/// A countdown arc: `remaining / period` of a circle.
pub fn countdown_ring(remaining: f32, total: f32, size: f32, color: Color, track: Color) -> El {
    let fraction = (remaining / total.max(1.0)).clamp(0.0, 1.0);
    let n = 48usize;
    let all: Vec<[f32; 2]> = (0..=n)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / n as f32;
            [
                size / 2.0 + (size * 0.38) * a.cos(),
                size / 2.0 + (size * 0.38) * a.sin(),
            ]
        })
        .collect();
    let end = ((fraction * n as f32).round() as usize).min(n);
    let active = all[..=end].to_vec();
    canvas_with(move |_, _| {
        let mut shape =
            Shape::new().stroke_with(all.clone(), false, 2.6, rune::LineCap::Round, track);
        if end > 0 {
            shape = shape.stroke_with(active.clone(), false, 2.6, rune::LineCap::Round, color);
        }
        shape
    })
    .size(size, size)
    .a11y_hidden()
}
