use super::*;

pub fn about(s: &State, t: &AppTheme) -> El {
    // The copy is one pitch sentence followed by the details; drawing the pitch
    // as its own line keeps the page from reading as a single grey block.
    let (lead, detail) = lead_sentence(i18n::t("about.body"));
    let mut blurb = col().w_full().gap(metrics::n(5)).items_center().child(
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
        ui::header(s, t, i18n::t("settings.about"), None),
        ui::body(vec![col()
            .w_full()
            .gap(metrics::n(6))
            .pt(metrics::n(10))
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
