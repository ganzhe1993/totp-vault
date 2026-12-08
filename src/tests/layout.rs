use super::*;

#[test]
fn codes_are_visible() {
    let r = rt(State::with_fixtures());
    assert!(r.find(&format!("code/{}", fixture_key(0))).is_some());
    assert!(r.presented("bottom-nav").is_some());
    assert!(r.find(&format!("code/{}", fixture_key(2))).is_some());
}

#[test]
fn codes_search_field_keeps_top_spacing() {
    let r = rt(State::with_fixtures());
    let [_, y, _, h] = r.presented("codes/search-input").unwrap().0;
    assert!(
        y >= crate::theme::metrics::PAD,
        "search field sits too close to the top edge: y={y}"
    );
    assert!(y + h < PHONE_H - r.state.bottom_bar_h());
}

/// The vault list uses one inset for every gap around the search row: above the field,
/// below it before the first card, and on both sides.
#[test]
fn codes_list_uses_one_inset_around_the_search_row() {
    let r = rt(State::with_fixtures());
    let pad = crate::theme::metrics::PAD;
    let [field_x, field_y, field_w, field_h] = r.presented("codes/search-input").unwrap().0;
    let [card_x, card_y, card_w, _] = r
        .presented(&format!("code/{}", fixture_key(0)))
        .expect("the first card")
        .0;
    assert_eq!(field_x, pad, "field starts one inset from the left edge");
    let [scan_x, _, scan_w, _] = r.presented("codes/scan").expect("scan button").0;
    assert_eq!(
        field_x + field_w + 10.0,
        scan_x,
        "field and scan keep their 10 pt gap"
    );
    assert_eq!(
        scan_x + scan_w,
        PHONE_W - pad,
        "scan button ends one inset in"
    );
    assert_eq!(card_x, pad, "card starts one inset from the left edge");
    assert_eq!(
        card_x + card_w,
        PHONE_W - pad,
        "card ends one inset from the right edge"
    );
    assert_eq!(
        card_y - (field_y + field_h),
        pad,
        "the first card follows the field by exactly one inset"
    );
    let mut cards: Vec<(f32, f32)> = (0..3)
        .map(|i| {
            let [_, y, _, h] = r
                .presented(&format!("code/{}", fixture_key(i)))
                .expect("a fixture card")
                .0;
            (y, h)
        })
        .collect();
    cards.sort_by(|a, b| a.0.total_cmp(&b.0));
    for pair in cards.windows(2) {
        assert_eq!(
            pair[1].0 - (pair[0].0 + pair[0].1),
            pad,
            "cards follow each other by the same inset"
        );
    }
}

/// The scroll viewport stops one inset above the bottom navigation — the same inset the
/// search row keeps around the field — so a card the list cuts off never touches the bar.
#[test]
fn codes_list_stops_one_inset_above_the_bottom_nav() {
    let r = rt(State::with_fixtures());
    let pad = crate::theme::metrics::PAD;
    let [field_x, field_y, _, field_h] = r.presented("codes/search-input").unwrap().0;
    let [_, body_y, _, body_h] = r.presented("body").unwrap().0;
    let [_, nav_y, nav_w, nav_h] = r.presented("bottom-nav").unwrap().0;
    assert_eq!(
        field_x, pad,
        "the search field keeps the page inset on the left"
    );
    assert_eq!(
        field_y + field_h + pad,
        body_y,
        "the list starts one inset below the search field"
    );
    assert_eq!(
        body_y + body_h + pad,
        nav_y,
        "the list stops one inset above the bottom nav"
    );
    assert_eq!(nav_w, PHONE_W);
    let [_, _, _, screen_h] = r.presented("screen/codes").unwrap().0;
    assert_eq!(
        nav_y + nav_h,
        screen_h,
        "the bar still reaches the window's bottom edge"
    );
}

#[test]
fn window_titlebar_band_keeps_the_phone_content_below_it() {
    let (state, dir) = temp_fixture(Screen::Codes);
    let mut r = rt(state);
    // Headless runs have no native controls; the band only exists where Rune draws the
    // window's frame in place of the native titlebar.
    assert!(r.find("window/titlebar").is_none());
    let mut insets = rune::ChromeInsets::default();
    insets.height = TITLEBAR_H;
    insets.trailing = 41.0; // GNOME's close button
    r.set_chrome_insets(insets);
    settle(&mut r);
    let [x, y, w, h] = r.presented("window/titlebar").unwrap().0;
    assert_eq!((x, y, w, h), (0.0, 0.0, PHONE_W, TITLEBAR_H));
    let [_, content_y, _, content_h] = r.presented("screen/codes").unwrap().0;
    assert_eq!(content_y, TITLEBAR_H);
    assert_eq!(content_h, PHONE_H);
    // The title stops before the caption buttons Rune draws over the band's trailing edge.
    let [tx, _, tw, _] = r.presented("window/titlebar/title").unwrap().0;
    assert!(
        tx + tw <= PHONE_W - insets.trailing,
        "title runs under the close button"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn layout_settings_are_hidden_on_desktop_and_shown_on_mobile() {
    let (mut state, dir) = temp_fixture(Screen::Settings);
    state.mobile = false;
    let mut r = rt(state);
    assert!(
        r.find("header").is_none(),
        "settings page must not show a title bar"
    );
    for key in [
        "settings/layout/phone-top/slider",
        "settings/layout/bottom-h/slider",
        "settings/layout/bottom-y/slider",
        "settings/layout/bottom-h/minus",
        "settings/layout/bottom-h/plus",
    ] {
        assert!(
            r.find(key).is_none(),
            "desktop must not expose the phone layout block: {key}"
        );
    }
    r.state.mobile = true;
    settle(&mut r);
    for key in [
        "settings/layout/phone-top/slider",
        "settings/layout/bottom-h/slider",
        "settings/layout/bottom-y/slider",
        "settings/layout/bottom-h/plus",
    ] {
        assert!(r.find(key).is_some(), "missing mobile layout control {key}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The status-bar band is phone-only. A desktop window has a titlebar instead, so
/// the row must not appear there; a mobile host gets both the row and the default gap.
#[test]
fn phone_top_setting_is_only_shown_on_mobile() {
    let (state, dir) = temp_fixture(Screen::Settings);
    let mut r = rt(state);
    assert!(
        r.find("settings/layout/phone-top/slider").is_none(),
        "desktop has no system status bar to clear"
    );
    r.state.mobile = true;
    settle(&mut r);
    assert!(r.find("settings/layout/phone-top/slider").is_some());
    assert_eq!(
        r.state.prefs.phone_top_pad,
        crate::prefs::DEFAULT_PHONE_TOP_PAD
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn phone_top_inset_follows_the_mobile_setting() {
    let (mut state, dir) = temp_fixture(Screen::Codes);
    state.mobile = true;
    let mut r = rt(state);
    let expected = crate::prefs::DEFAULT_PHONE_TOP_PAD as f32;
    // The page fills the status-bar band; its content carries the inset as padding.
    let [_, screen_y, _, _] = r.presented("screen/codes").unwrap().0;
    assert_eq!(screen_y, 0.0);
    let [_, bar_y, _, _] = r.presented("codes/search-bar").unwrap().0;
    assert_eq!(bar_y, expected, "page content starts below the inset");

    // iOS reports a safe area taller than the 50 pt default. It must not pin the
    // value: shrinking the setting has to move the content back towards the top.
    r.set_safe_area([59.0, 0.0, 34.0, 0.0]);
    r.state.prefs.phone_top_pad = 30;
    settle(&mut r);
    assert_eq!(r.presented("codes/search-bar").unwrap().0[1], 30.0);
    r.state.prefs.phone_top_pad = 120;
    settle(&mut r);
    assert_eq!(r.presented("codes/search-bar").unwrap().0[1], 120.0);

    // The floor is 20 pt, not 0. The settings page has no fixed header, so the inset is
    // its first scrollable row and the first section starts one page padding below it.
    r.state.set_phone_top_pad(0);
    r.state.screen = Screen::Settings;
    settle(&mut r);
    assert_eq!(
        r.presented("settings/security").unwrap().0[1],
        20.0 + crate::theme::metrics::PAD
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The settings page has no fixed header, so its status band must not be a dead
/// strip: scrolling carries the first section up under it, the way content does
/// under a transparent status bar.
#[test]
fn settings_scrolls_under_the_status_band() {
    let (mut state, dir) = temp_fixture(Screen::Settings);
    state.mobile = true;
    let mut r = rt(state);
    let inset = r.state.phone_top_inset();
    let rest = r
        .presented("settings/security")
        .expect("the first section")
        .0[1];
    assert_eq!(rest, inset + crate::theme::metrics::PAD);

    r.update(|_, tx| tx.scroll_to_y("settings/body", 80.0));
    for _ in 0..30 {
        r.frame(1.0 / 60.0);
    }
    r.settle_all();
    let scrolled = r
        .presented("settings/security")
        .expect("still drawn under the band")
        .0[1];
    assert!(
        scrolled < inset,
        "the section slides under the status band: {scrolled} is not above {inset}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn phone_top_pad_clamps_and_persists() {
    let (mut state, dir) = temp_fixture(Screen::Settings);
    let path = state.prefs_path.clone();
    state.set_phone_top_pad(999);
    assert_eq!(state.prefs.phone_top_pad, crate::prefs::PHONE_TOP_PAD_MAX);
    assert_eq!(
        crate::prefs::load_from(&path).unwrap().phone_top_pad,
        crate::prefs::PHONE_TOP_PAD_MAX
    );
    state.set_phone_top_pad(-4);
    assert_eq!(state.prefs.phone_top_pad, crate::prefs::PHONE_TOP_PAD_MIN);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_bottom_card_keeps_gap_above_nav() {
    let (mut state, dir) = temp_fixture(Screen::Settings);
    // A phone shows the layout block, so the list is taller than its viewport and the
    // last card really reaches the end of the scroll.
    state.mobile = true;
    let mut r = rt(state);
    r.update(|_, tx| tx.scroll_to_bottom_instant("settings/body"));
    r.frame(0.0);
    settle(&mut r);
    let [_, card_y, _, card_h] = r.presented("settings/card/local-data").unwrap().0;
    let [_, nav_y, _, _] = r.presented("bottom-nav").unwrap().0;
    let gap = nav_y - (card_y + card_h);
    assert!(
        (gap - crate::ui::BODY_GAP).abs() < 0.5,
        "last card is {gap:.1}pt from the bottom nav; expected one {:.0}pt inset",
        crate::ui::BODY_GAP
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Settings' subpages are separate screens, so the list is destroyed when one opens.
/// Coming back must land on the row it was left at, not at the top of the page.
#[test]
fn returning_from_a_settings_subpage_keeps_the_scroll_position() {
    // A phone shows the layout block, so the page is taller than the window; on
    // desktop everything fits and there is no position to lose.
    let (mut state, dir) = temp_fixture(Screen::Settings);
    state.mobile = true;
    let mut r = rt(state);
    let rest = r.presented("settings/backup").expect("backup card").0[1];
    r.update(|_, tx| tx.scroll_to_bottom_instant("settings/body"));
    settle(&mut r);
    let before = r.presented("settings/backup").expect("backup card").0[1];
    assert!(
        before < rest - 60.0,
        "the list did not scroll before opening About: {before} (rest {rest})"
    );

    tap(&mut r, "settings/about");
    assert_eq!(
        r.state.screen,
        Screen::About,
        "About must open from its row"
    );
    tap(&mut r, "header/back");
    assert_eq!(r.state.screen, Screen::Settings);

    let after = r.presented("settings/backup").expect("backup card").0[1];
    assert!(
        (after - before).abs() < 1.0,
        "back from About must restore the Settings scroll: {after} != {before}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Settings is a bottom-bar tab: leaving it for the code list and coming back is a new
/// visit, so the list starts at the top. Only a subpage of Settings returns to the row
/// it was opened from.
#[test]
fn entering_settings_from_the_nav_starts_at_the_top() {
    let (mut state, dir) = temp_fixture(Screen::Codes);
    state.mobile = true;
    let mut r = rt(state);
    tap(&mut r, "nav/settings");
    assert_eq!(r.state.screen, Screen::Settings);
    settle(&mut r);
    let inset = r.state.phone_top_inset();
    assert_eq!(
        r.presented("settings/security").expect("first section").0[1],
        inset + crate::theme::metrics::PAD,
        "the first visit starts at the top"
    );
    let rest = r.presented("settings/backup").expect("backup card").0[1];
    r.update(|_, tx| tx.scroll_to_bottom_instant("settings/body"));
    settle(&mut r);
    assert!(
        r.presented("settings/backup").expect("backup card").0[1] < rest - 60.0,
        "the list did not scroll before leaving Settings"
    );

    tap(&mut r, "nav/codes");
    assert_eq!(r.state.screen, Screen::Codes);
    tap(&mut r, "nav/settings");
    assert_eq!(r.state.screen, Screen::Settings);
    settle(&mut r);
    let top = r.presented("settings/backup").expect("backup card").0[1];
    assert!(
        (top - rest).abs() < 1.0,
        "entering Settings from the nav must start at the top: {top} != {rest}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn layout_slider_steps_and_persists() {
    let (mut state, dir) = temp_fixture(Screen::Settings);
    state.mobile = true;
    let prefs_path = state.prefs_path.clone();
    let mut r = rt(state);
    // The mobile block sits below the fold; a tall viewport keeps every control
    // inside the window so the pointer can reach it.
    r.set_viewport((PHONE_W, 2000.0), 2.0);
    settle(&mut r);
    let bottom_before = r.state.prefs.bottom_bar_h;
    tap(&mut r, "settings/layout/bottom-h/minus");
    assert_eq!(r.state.prefs.bottom_bar_h, bottom_before - 1);
    r.update(|_, tx| tx.focus("settings/layout/bottom-h/slider", true));
    r.frame(0.0);
    settle(&mut r);
    r.key(KeyEvent {
        key: Key::Right,
        mods: Default::default(),
    });
    r.frame(1.0 / 60.0);
    settle(&mut r);
    assert_eq!(
        r.state.prefs.bottom_bar_h, bottom_before,
        "keyboard step must move the slider one point"
    );
    let saved = crate::prefs::load_from(&prefs_path).unwrap();
    assert_eq!(saved.bottom_bar_h, bottom_before);

    tap(&mut r, "nav/codes");
    let [_, _, _, search_h] = r.presented("codes/search-bar").unwrap().0;
    // The search band is the field plus its own inset on both sides; the bottom bar
    // setting must not change it.
    assert_eq!(
        search_h,
        crate::theme::metrics::FIELD_H + 2.0 * crate::theme::metrics::PAD
    );
    let [_, _, _, nav_h] = r.presented("bottom-nav").unwrap().0;
    assert_eq!(nav_h, bottom_before as f32);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bottom_content_offset_shifts_visible_content() {
    let (mut state, dir) = temp_fixture(Screen::Codes);
    state.mobile = true;
    let mut r = rt(state);
    r.set_viewport((PHONE_W, 2000.0), 2.0);
    settle(&mut r);
    let top_y = r.presented("codes/search-input").unwrap().0[1];
    let bottom_y = r.presented("bottom-nav/content").unwrap().0[1];

    tap(&mut r, "nav/settings");
    tap(&mut r, "settings/layout/bottom-y/minus");
    tap(&mut r, "nav/codes");

    assert_eq!(r.state.prefs.top_content_y, 0);
    assert_eq!(r.state.prefs.bottom_content_y, -1);
    let shifted_top = r.presented("codes/search-input").unwrap().0[1];
    let shifted_bottom = r.presented("bottom-nav/content").unwrap().0[1];
    assert_eq!(shifted_top, top_y, "top bar has no configurable offset");
    assert_eq!(
        shifted_bottom,
        bottom_y - 1.0,
        "bottom content did not follow its offset"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Pseudo-localisation wraps every English string in `[!! … !!]` (~30% wider). A
/// layout that clips a German or French translation fails here, in CI, instead of
/// on someone's phone.
#[test]
fn pseudo_localised_text_does_not_overflow_its_container() {
    let dir = temp_dir("pseudo-overflow");
    let _pseudo = crate::i18n::pseudo::enable();
    for &(name, scene) in SCENES {
        let mut state = State::with_fixtures_at(dir.join(format!("{name}.json")));
        scene(&mut state);
        let mut r = rt(state);
        settle(&mut r);
        let elements = r.elements();
        let mut rects = std::collections::HashMap::new();
        for element in &elements {
            rects.insert(element.path.as_str(), element.rect);
        }
        for element in elements.iter().filter(|e| e.text.is_some()) {
            let Some((parent, _)) = element.path.rsplit_once('/') else {
                continue;
            };
            let Some(container) = rects.get(parent) else {
                continue;
            };
            let right = element.rect[0] + element.rect[2];
            let limit = container[0] + container[2] + 0.5;
            assert!(
                right <= limit,
                "{name}: `{}` overflows its container ({right:.1} > {limit:.1})",
                element.text.as_deref().unwrap_or("")
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
