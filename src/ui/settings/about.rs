use super::*;

/// The public repository. The link and the address the page shows come from this one
/// constant, so the visible row cannot drift from what the browser is asked to open.
const REPOSITORY: &str = "https://github.com/ganzhe1993/totp-vault";
const ISSUES: &str = "https://github.com/ganzhe1993/totp-vault/issues";
/// The repository without its scheme: a scheme is noise in a row a user reads, and the
/// press handler already owns the full address.
const REPOSITORY_SHOWN: &str = "github.com/ganzhe1993/totp-vault";

pub fn about(s: &State, t: &AppTheme) -> El {
    // The copy is one pitch sentence followed by the details: the pitch sits under the
    // name as a subtitle, the details get a card so a long cloud-sync explanation does
    // not read as a grey wall of text against the page.
    let (lead, detail) = lead_sentence(i18n::t("about.body"));

    let hero = col()
        .w_full()
        .items_center()
        .gap(metrics::n(4))
        .pt(metrics::n(4))
        .child(
            col()
                .size(76.0, 76.0)
                .radius(22.0)
                .center()
                .fill(t.brand_soft)
                .border(1.0, t.brand.alpha(0.24))
                .child(icons::shield(40.0, t.brand)),
        )
        .child(text("TOTP Vault").font(ui::TITLE).color(t.text))
        .child(
            text(lead)
                .key("about/lead")
                .font(BODY.lh(20.0))
                .color(t.text)
                .align(Align::Center)
                .w_full()
                .wrap(),
        );

    let mut items = vec![hero];
    if !detail.is_empty() {
        let mut note = text(detail)
            .key("about/note")
            .font(BODY.lh(21.0))
            .color(t.muted)
            .w_full()
            .wrap();
        // "D1 Read/Write" is one permission, not two words to split a line on.
        if let Some(at) = detail.find("D1 Read/Write") {
            note = note.no_wrap_range(at..at + "D1 Read/Write".len());
        }
        items.push(ui::card(t).key("about/card/summary").child(note));
    }

    items.push(ui::section(t, i18n::t("about.links")).key("about/section/links"));
    items.push(ui::card(t).key("about/card/links").children(vec![
        link_row(
            t,
            "about/repository",
            i18n::t("about.repository"),
            REPOSITORY_SHOWN,
            REPOSITORY,
        ),
        ui::divider(t),
        link_row(
            t,
            "about/issues",
            i18n::t("about.issues"),
            "GitHub Issues",
            ISSUES,
        ),
    ]));

    items.push(ui::section(t, i18n::t("about.details")).key("about/section/details"));
    items.push(ui::card(t).key("about/card/details").children(vec![
        info_row(t, i18n::t("about.version"), env!("CARGO_PKG_VERSION")),
        ui::divider(t),
        info_row(t, i18n::t("about.license"), "MIT"),
    ]));

    ui::screen(
        s,
        "about",
        t,
        ui::header(s, t, i18n::t("settings.about"), None),
        ui::body(items),
        None,
    )
}

/// A row that opens a link in the platform browser. Unlike the settings rows it carries
/// the address itself as a second line, because "the repository" is only useful when the
/// reader can see where it goes.
fn link_row(t: &AppTheme, key: &str, label: &str, shown: &'static str, url: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        // A screen reader hears the address, not just the row's name.
        .label(format!("{label} {shown}"))
        .focusable(true)
        .w_full()
        .min_h(52.0)
        .gap(metrics::n(4))
        .center_y()
        .radius(10.0)
        .px(metrics::n(1))
        .hover(t.surface_2)
        .press(t.line)
        .motion(motion::SNAPPY)
        .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
            // The platform opener is the one place this page can fail: a refused or
            // failed launch must say so instead of leaving the press unanswered.
            let refused = tx
                .open_url_then(url, |s: &mut State, result, tx: &mut rune::Tx| {
                    if result.is_err() {
                        s.show_toast(i18n::t("about.open_failed"), tx.clock());
                    }
                })
                .is_err();
            if refused {
                s.show_toast(i18n::t("about.open_failed"), tx.clock());
            }
        })
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(metrics::n(1))
                .child(text(label.to_string()).font(LABEL).color(t.text).truncate())
                .child(text(shown.to_string()).font(MONO).color(t.brand).truncate()),
        )
        .child(icons::chevron(14.0, t.faint))
}

/// Splits the about copy at its first sentence end ("。", "." or the Devanagari "।"),
/// returning the lead sentence without that terminator (it is a subtitle here, not a
/// sentence) and the remaining detail text. A string without a sentence break stays
/// one lead line.
fn lead_sentence(copy: &str) -> (&str, &str) {
    let end = copy
        .char_indices()
        .find(|(_, c)| matches!(c, '。' | '.' | '।'));
    match end {
        Some((at, mark)) if at + mark.len_utf8() < copy.len() => {
            (&copy[..at], copy[at + mark.len_utf8()..].trim_start())
        }
        _ => (copy, ""),
    }
}
