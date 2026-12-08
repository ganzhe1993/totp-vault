//! First-run start page and the app-open gate.
//!
//! There is no app password and no app PIN. Where the OS has an enrolled gate
//! (Windows Hello, Touch ID / Face ID, or polkit on Linux) every open goes through it; where it
//! does not, the page says so and the vault key is left to the keystore's own
//! at-rest protection. The vault key itself is held by the OS keystore, never by this UI.

use rune::{col, text, El};
use rune_kit::Kit;

use crate::i18n;
use crate::model::State;
use crate::theme::{metrics, AppTheme};
use crate::ui::{self, icons, BODY, HEADING};

fn badge(t: &AppTheme) -> El {
    // The badge needs its own fixed-height slot: a bare sized row reports less
    // height than it paints, which lets the title ride up over the icon.
    col()
        .w_full()
        .h(84.0)
        .items_center()
        .justify_center()
        .child(
            rune::row()
                .size(62.0, 62.0)
                .radius(20.0)
                .center()
                .fill(t.brand_soft)
                .child(icons::shield(32.0, t.brand)),
        )
}

fn hero(t: &AppTheme, title: &'static str) -> El {
    col()
        .w_full()
        .gap(metrics::n(3))
        .pt(metrics::n(15))
        .pb(metrics::n(8))
        .items_center()
        .child(badge(t))
        .child(text(i18n::t(title)).font(HEADING).color(t.text))
}

/// First run: create the empty, keystore-only vault. On a device with a platform
/// gate the OS must prove the user first; with no gate the button is the whole step.
pub fn create(s: &State, t: &AppTheme, _k: &Kit) -> El {
    let pending = s.gate_probe_pending();
    let available = s.platform_gate_available();
    let note = if pending {
        crate::gate::CHECKING
    } else if let Some(reason) = s.gate_refused() {
        reason
    } else if available {
        crate::gate::NOTE
    } else {
        crate::gate::NO_PLATFORM
    };
    let mut items = vec![
        hero(t, "gate.setup_title"),
        text(i18n::t(note)).font(BODY).color(t.muted).wrap(),
        text(i18n::t("gate.setup_note"))
            .font(BODY)
            .color(t.muted)
            .wrap(),
    ];
    if let Some(err) = s.gate.auth_error {
        items.push(ui::notice(t, i18n::t(err)));
    }
    ui::screen(
        s,
        "gate-setup",
        t,
        ui::header(s, t, i18n::t("app.title"), None),
        ui::body(items),
        Some(ui::footer(vec![ui::primary(
            t,
            i18n::t("gate.start"),
            "gate/start",
            !pending,
            |s: &mut State| {
                s.setup_gate();
            },
        )
        .default_button()])),
    )
}

/// Verify the gate on every launch and after every idle lock. The startup probe, not
/// this page, decides whether a verification step exists at all.
pub fn unlock(s: &State, t: &AppTheme, _k: &Kit) -> El {
    let pending = s.gate_probe_pending();
    let available = s.platform_gate_available();
    let mut items = vec![hero(t, "gate.unlock_title")];
    // The button already says what will happen; a sentence repeating it is noise.
    // Only the two states the button cannot explain get a line.
    if pending {
        items.push(
            text(i18n::t(crate::gate::CHECKING))
                .font(BODY)
                .color(t.muted)
                .wrap(),
        );
    } else if let Some(reason) = s.gate_refused() {
        items.push(text(i18n::t(reason)).font(BODY).color(t.muted).wrap());
    } else if !available {
        items.push(
            text(i18n::t(crate::gate::NO_PLATFORM))
                .font(BODY)
                .color(t.muted)
                .wrap(),
        );
    }
    if let Some(err) = s.gate.auth_error {
        items.push(ui::notice(t, i18n::t(err)));
        // A missing key or an old/corrupt vault cannot be fixed by retrying the gate.
        // Offer an explicit reset, never an automatic wipe: a transient keychain
        // failure must not destroy local-only accounts.
        if matches!(err, "gate.no_key" | "unlock.error") {
            items.push(ui::secondary(
                t,
                i18n::t("gate.clear_local"),
                "gate/clear-local",
                |s: &mut State| s.confirm_clear_data = true,
            ));
        }
    }
    let label = if available || s.gate_refused().is_some() {
        i18n::t(crate::gate::USE)
    } else {
        i18n::t("gate.unlock")
    };
    let footer = (!pending).then(|| {
        ui::footer(vec![ui::primary(
            t,
            label,
            "gate/unlock",
            s.gate_prompt_idle(),
            |s: &mut State| {
                let _ = s.unlock_with_gate();
            },
        )
        .default_button()])
    });
    ui::screen(
        s,
        "unlock",
        t,
        // No title on the unlock screen; the badge and heading below carry the page.
        ui::header(s, t, "", None),
        ui::body(items),
        footer,
    )
}
