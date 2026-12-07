use super::*;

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
