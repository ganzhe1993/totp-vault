use super::*;

#[test]
fn the_scan_button_beside_the_search_opens_the_camera_screen() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "codes/scan");
    assert_eq!(r.state.screen, Screen::Scan);
    assert_eq!(r.state.scan.target, crate::model::ScanTarget::AddAccount);
}

#[test]
fn searching_filters_the_list() {
    let mut r = rt(State::with_fixtures());
    assert!(r.find("codes/search-input").is_some());
    tap(&mut r, "codes/search-input");
    r.paste("aws");
    r.frame(1.0 / 60.0);
    settle(&mut r);
    assert_eq!(r.state.visible().len(), 1);
    assert_eq!(r.state.visible()[0].plain.issuer, "AWS");
}

#[test]
fn a_provider_name_hit_outranks_an_account_name_hit() {
    let mut r = rt(State::with_fixtures());
    // GitHub's account name now contains the query, so the old alphabetical order put
    // it above AWS even though the query names AWS's provider.
    let github = r
        .state
        .entries
        .iter_mut()
        .find(|e| e.plain.issuer == "GitHub")
        .unwrap();
    github.plain.name = "aws-admin@example.com".into();
    r.state.search = rune::TextEdit::new("aws");
    settle(&mut r);
    let hits = r.state.visible();
    assert_eq!(hits.len(), 2, "both accounts match the query");
    assert_eq!(
        hits[0].plain.issuer, "AWS",
        "the provider-name hit comes first"
    );
    assert_eq!(hits[1].plain.issuer, "GitHub");
}

#[test]
fn a_query_without_matches_says_the_search_found_nothing() {
    // The locale is thread-local and the prefs file may hold another one, so pin English
    // after the state is built and before the first frame draws the copy.
    let state = State::with_fixtures();
    crate::i18n::set_locale(0);
    let mut r = rt(state);
    tap(&mut r, "codes/search-input");
    r.paste("zzzz");
    settle(&mut r);
    assert!(r.state.visible().is_empty());
    assert!(r.state.no_matches(), "the vault is filtered, not empty");
    assert!(
        r.presented("codes/empty").is_some(),
        "the empty state replaces the list"
    );
    let a11y = r.accessibility_json().to_string();
    assert!(
        a11y.contains("No matching accounts"),
        "a filtered list must not reuse the empty-vault copy: {a11y}"
    );
    assert!(
        !a11y.contains("No accounts yet"),
        "a query that matches nothing must not claim the vault has no accounts: {a11y}"
    );
}

#[test]
fn an_empty_vault_keeps_the_add_a_secret_copy_while_a_query_is_typed() {
    let state = State::with_fixtures();
    crate::i18n::set_locale(0);
    let mut r = rt(state);
    r.state.entries.clear();
    r.state.search = rune::TextEdit::new("zzzz");
    settle(&mut r);
    assert!(!r.state.no_matches());
    let a11y = r.accessibility_json().to_string();
    assert!(
        a11y.contains("No accounts yet"),
        "with nothing stored, adding a secret is still the answer: {a11y}"
    );
}

#[test]
fn the_search_clear_button_empties_the_query() {
    let mut r = rt(State::with_fixtures());
    tap(&mut r, "codes/search-input");
    r.paste("aws");
    settle(&mut r);
    assert_eq!(r.state.visible().len(), 1);
    assert!(
        r.presented("codes/search-input/trailing/action").is_some(),
        "typing must show the clear button"
    );
    tap(&mut r, "codes/search-input/trailing/action");
    assert!(
        r.state.search.text.is_empty(),
        "the clear button must empty the query"
    );
    assert!(r.state.search.focused, "clearing keeps the field focused");
    assert_eq!(r.state.visible().len(), 3, "the full list comes back");
    assert!(
        r.find("codes/search-input/trailing/action").is_none(),
        "the clear button hides once the query is empty"
    );
}

#[test]
fn tapping_a_card_copies_and_selects() {
    let key = fixture_key(0);
    let mut r = rt(State::with_fixtures());
    tap(&mut r, &format!("code/{key}"));
    assert_eq!(r.state.selected_key, Some(key));
    assert!(r.state.toast.is_some());
}

#[test]
fn swiping_a_card_reveals_delete_and_it_removes_the_account() {
    let key = fixture_key(0);
    let card = format!("code/{key}");
    let mut r = rt(State::with_fixtures());
    r.settle_all();
    let closed = r.find(&card).unwrap().0;

    swipe_left(&mut r, &card, 110.0);
    let open = r.state.swipe.clone().expect("a swipe is open");
    assert_eq!(open.key, key);
    assert_eq!(open.at, -model::Swipe::REVEAL, "it snaps to fully open");
    let drawn = r.find(&card).unwrap().0;
    assert!(
        (closed - drawn - model::Swipe::REVEAL).abs() < 0.5,
        "the card slid left by exactly the two buttons' width"
    );
    assert_eq!(r.state.entries.len(), 3, "sliding alone deletes nothing");

    tap(&mut r, &format!("{card}/delete"));
    assert!(
        r.state.entries[0].is_trashed(),
        "the revealed button moved it to the trash"
    );
    assert!(r.state.swipe.is_none(), "the row resets after deleting");
    assert_eq!(r.state.visible().len(), 2);
}

#[test]
fn swiping_a_card_reveals_edit_and_it_opens_the_editor() {
    let key = fixture_key(0);
    let card = format!("code/{key}");
    let mut r = rt(State::with_fixtures());
    swipe_left(&mut r, &card, 110.0);
    assert!(r.state.swipe.as_ref().is_some_and(|w| w.is_open()));

    tap(&mut r, &format!("{card}/edit"));
    assert_eq!(
        r.state.screen,
        Screen::Edit,
        "the revealed edit button opens the editor"
    );
    assert_eq!(r.state.edit_key.as_deref(), Some(key.as_str()));
    assert_eq!(
        r.state.add.name.text, "alex@example.com",
        "the form holds the account"
    );
    assert!(
        r.state.swipe.is_none(),
        "the row resets after opening the editor"
    );
}

#[test]
fn a_short_swipe_springs_back_and_a_tap_closes_the_open_card() {
    let card = format!("code/{}", fixture_key(0));
    let mut r = rt(State::with_fixtures());
    swipe_left(&mut r, &card, 20.0);
    assert!(r.state.swipe.is_none(), "a short pull snaps shut");

    swipe_left(&mut r, &card, 110.0);
    assert!(r.state.swipe.is_some());
    tap(&mut r, &card);
    assert!(r.state.swipe.is_none(), "tapping an open card closes it");
    assert!(r.state.toast.is_none(), "and it copies nothing");
}

#[test]
fn a_closed_card_hides_its_swipe_strip() {
    let card = format!("code/{}", fixture_key(0));
    let reveal = format!("{card}/reveal");
    let mut r = rt(State::with_fixtures());
    r.settle_all();
    let (_, opacity) = r.presented(&reveal).expect("the strip is built");
    assert_eq!(
        opacity, 0.0,
        "a shut card must not paint the strip's red edge under its corner"
    );

    swipe_left(&mut r, &card, 110.0);
    let (_, opacity) = r.presented(&reveal).expect("the strip is still built");
    assert_eq!(opacity, 1.0, "an open card shows the strip");
}

#[test]
fn the_card_menu_closes_on_a_press_outside_it() {
    let key = fixture_key(0);
    let mut r = rt(State::with_fixtures());
    tap(&mut r, &format!("code/{key}/menu"));
    assert_eq!(r.state.menu_key, Some(key));
    assert!(r.find("sheet/menu-panel").is_some());

    // Empty space under the list, far from the panel and from any card.
    r.pointer_down(20.0, 640.0);
    r.pointer_up(20.0, 640.0);
    r.frame(1.0 / 60.0);
    settle(&mut r);
    assert!(
        r.state.menu_key.is_none(),
        "a press outside dismisses the menu"
    );
    assert!(r.find("sheet/menu-panel").is_none());
}

#[test]
fn slash_focuses_search_and_escape_clears_it() {
    let mut r = rt(State::with_fixtures());
    r.key(KeyEvent {
        key: Key::Text("/".into()),
        mods: Default::default(),
    });
    r.frame(1.0 / 60.0);
    settle(&mut r);
    assert!(
        r.state.search.focused,
        "slash must focus the always-visible search field"
    );
    r.paste("git");
    settle(&mut r);
    assert_eq!(r.state.visible().len(), 1);
    r.key(KeyEvent {
        key: Key::Escape,
        mods: Default::default(),
    });
    r.frame(1.0 / 60.0);
    settle(&mut r);
    assert!(r.state.search.text.is_empty());
    assert_eq!(r.state.visible().len(), 3);
}
