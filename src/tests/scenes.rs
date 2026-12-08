use super::*;

#[test]
fn every_scene_renders() {
    for (name, scene) in SCENES {
        let mut state = State::with_fixtures();
        scene(&mut state);
        let r = rt(state);
        assert!(!r.elements().is_empty(), "scene {name} rendered nothing");
    }
    i18n::set_locale(0);
}

#[test]
fn about_copy_reads_as_a_lead_and_a_note() {
    let (state, dir) = temp_fixture(Screen::About);
    let r = rt(state);
    let [lx, ly, lw, lh] = r.presented("about/lead").expect("pitch line").0;
    let [nx, ny, nw, nh] = r.presented("about/note").expect("details").0;
    assert!(ly + lh <= ny, "the details start below the pitch line");
    assert!(nh > lh, "the details wrap past one line");
    let pad = crate::theme::metrics::PAD;
    for (x, w) in [(lx, lw), (nx, nw)] {
        assert!(
            x >= pad && x + w <= PHONE_W - pad,
            "copy leaves the text column: x={x} w={w}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The about page names the project's public home. The address the reader sees and the
/// address the browser receives are the same row, and the press opens it instead of
/// silently doing nothing.
#[test]
fn about_repository_row_opens_the_github_address() {
    let (state, dir) = temp_fixture(Screen::About);
    let mut r = rt(state);
    let label = r
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("about/repository"))
        .and_then(|e| e.label)
        .expect("the repository row carries a label");
    assert!(
        label.contains("github.com/ganzhe1993/totp-vault"),
        "the row says where it goes: {label}"
    );
    tap(&mut r, "about/repository");
    assert_eq!(
        r.take_url_requests(),
        ["https://github.com/ganzhe1993/totp-vault"],
        "the row opens the repository itself"
    );
    let _ = std::fs::remove_dir_all(dir);
}
