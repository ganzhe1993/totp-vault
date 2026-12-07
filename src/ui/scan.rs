//! Live camera QR screen, shared by add-account / Google transfer.
//!
//! The camera preview is a `Pixels` handle updated by the capture thread, so the view never
//! does I/O. When no camera is available (or capture is disabled in headless builds) the
//! screen shows the reason and nothing else; the image and clipboard entries live on the
//! add-account page.
//!
//! Desktop's full-screen capture entry also lives on the add-account page, not here: a phone
//! has no second screen to read, so the option is hidden there.

use rune::{col, el, El};

use crate::i18n;
use crate::model::{ScanPhase, ScanTarget, State};
use crate::theme::AppTheme;
use crate::ui;

pub fn scan(s: &State, t: &AppTheme) -> El {
    let title = match s.scan.target {
        ScanTarget::AddAccount => i18n::t("scan.title_add"),
        ScanTarget::GoogleTransfer => i18n::t("scan.title_google"),
        ScanTarget::VaultTransfer => i18n::t("scan.title_transfer"),
    };

    let mut body_items: Vec<El> = vec![preview(s, t)];

    // Only a failure gets a line. The preview is the progress: a caption for a starting or
    // running capture, or for a read the screen is about to leave, only narrated what the
    // moving frame already showed.
    if let ScanPhase::Error(key) = s.scan.phase {
        body_items.push(ui::notice(t, i18n::t(key)));
    }

    ui::screen(
        s,
        "scan",
        t,
        ui::header(s, t, title, None),
        ui::body(body_items),
        None,
    )
}

/// Preview panel: the live pixels when capturing, otherwise a calm placeholder carrying an
/// icon. The corner reticle is drawn on top so it frames whatever the camera shows.
fn preview(s: &State, t: &AppTheme) -> El {
    // `Starting` is not live yet: the handle has no frame, so the panel would be an empty
    // rectangle. The placeholder icon says the camera is coming up until pixels arrive.
    let live = matches!(s.scan.phase, ScanPhase::Live | ScanPhase::Found);
    let panel = el()
        .key("scan/preview")
        .role("img")
        .w_full()
        .h(300.0)
        .radius(16.0)
        .fill(t.surface)
        .border(1.0, t.line_strong)
        .clip_rounded(16.0);

    if live {
        panel.child(
            el().key("scan/preview-frame")
                .w_full()
                .h_full()
                .pixels_fit(&s.scan.preview, rune::SurfaceFit::Fill),
        )
    } else {
        panel.child(
            col()
                .key("scan/preview-empty")
                .w_full()
                .h_full()
                .center()
                .child(crate::ui::icons::scan(64.0, t.faint)),
        )
    }
}
