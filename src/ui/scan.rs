//! Live camera QR screen, shared by add-account / Google transfer.
//!
//! The camera preview is a `Pixels` handle updated by the capture thread, so the view never
//! does I/O. When no camera is available (or capture is disabled in headless builds) the
//! screen shows the reason and nothing else; the image and clipboard entries live on the
//! add-account page.
//!
//! Desktop's full-screen capture entry also lives on the add-account page, not here: a phone
//! has no second screen to read, so the option is hidden there.

use rune::{col, el, row, text, El};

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

    // Either a status line or, on failure, the specific reason — never both, which
    // would repeat the same sentence twice on screen. A running capture adds neither:
    // the moving preview is the status.
    if let ScanPhase::Error(key) = s.scan.phase {
        body_items.push(ui::notice(t, i18n::t(key)));
    } else if let Some(line) = status(s, t) {
        body_items.push(line);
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
    let live = matches!(
        s.scan.phase,
        ScanPhase::Starting | ScanPhase::Live | ScanPhase::Found
    );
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

fn status(s: &State, t: &AppTheme) -> Option<El> {
    let (label, color) = match s.scan.phase {
        ScanPhase::Idle => (i18n::t("scan.idle"), t.muted),
        ScanPhase::Starting => (i18n::t("scan.starting"), t.muted),
        // A live preview needs no caption: the reticle and the moving frame already say
        // what the camera is doing, and the sentence under it only repeated that.
        ScanPhase::Live => return None,
        ScanPhase::Found => (i18n::t("scan.found"), t.brand),
        ScanPhase::Capturing => (i18n::t("scan.capturing"), t.brand),
        ScanPhase::Retrying => (i18n::t("scan.screen_retry"), t.brand),
        // The error text is rendered by the notice box below with its specific reason;
        // showing it here too would duplicate the same sentence on screen.
        ScanPhase::Error(_) => ("", t.warn),
    };
    Some(
        row()
            .key("scan/status")
            .w_full()
            .center()
            .gap(8.0)
            .child(text(label).font(ui::LABEL).color(color)),
    )
}
