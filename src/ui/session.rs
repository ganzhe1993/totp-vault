//! First-run gate setup and the app-open gate.
//!
//! No password input exists here. On a device with an enrolled face/fingerprint the
//! only way in is that platform API; on every other device it is a PIN of at least
//! a 4–12 character PIN. The vault key itself is held by the OS keystore, never by this UI.

use rune::{col, row, text, El};
use rune_kit::{Checkbox, Kit};

use crate::gate::GateKind;
use crate::i18n;
use crate::model::State;
use crate::theme::AppTheme;
use crate::ui::{self, icons, BODY, CAPTION, HEADING};

fn badge(t: &AppTheme) -> El {
    // The badge needs its own fixed-height slot: a bare sized row reports less
    // height than it paints, which lets the title ride up over the icon.
    col()
        .w_full()
        .h(84.0)
        .items_center()
        .justify_center()
        .child(
            row()
                .size(62.0, 62.0)
                .radius(20.0)
                .center()
                .fill(t.brand_soft)
                .child(icons::shield(32.0, t.brand)),
        )
}

fn pin_fields(k: &Kit, s: &State) -> Vec<El> {
    vec![
        ui::labelled(
            k,
            i18n::t("gate.pin"),
            ui::input::<State, _>(
                k,
                "gate/pin",
                &s.gate_pin,
                |s: &mut State| &mut s.gate_pin,
                i18n::t("gate.pin_hint"),
                true,
            ),
        ),
        ui::labelled(
            k,
            i18n::t("gate.confirm"),
            ui::input::<State, _>(
                k,
                "gate/confirm",
                &s.gate_confirm,
                |s: &mut State| &mut s.gate_confirm,
                i18n::t("gate.pin_hint"),
                true,
            ),
        ),
    ]
}

/// Bind a gate before any vault is opened. `first_run` also creates the vault
/// immediately after a successful binding.
fn setup(s: &State, t: &AppTheme, k: &Kit, first_run: bool) -> El {
    let mut items: Vec<El> = vec![col()
        .w_full()
        .gap(6.0)
        .pt(30.0)
        .pb(16.0)
        .items_center()
        .child(badge(t))
        .child(
            text(i18n::t("gate.setup_title"))
                .font(HEADING)
                .color(t.text),
        )
        .child(
            text(i18n::t("gate.setup_note"))
                .font(BODY)
                .color(t.muted)
                .wrap(),
        )];
    if s.platform_gate_available() {
        // No PIN is offered on a biometric device: that would be the downgrade
        // path the user explicitly asked us to remove.
        items.push(
            text(i18n::t(crate::gate::NOTE_BIOMETRIC))
                .font(BODY)
                .color(t.muted)
                .wrap(),
        );
    } else {
        items.extend(pin_fields(k, s));
    }
    if let Some(err) = s.auth_error {
        items.push(ui::notice(t, i18n::t(err)));
    }
    let submit_key = if first_run {
        "gate/start"
    } else {
        "gate/setup"
    };
    let submit_label = if first_run {
        i18n::t("gate.start")
    } else {
        i18n::t("gate.setup_submit")
    };
    // Enter confirms from inside either PIN field, as clicking the button does.
    let footer = if s.platform_gate_available() {
        vec![
            // The system prompt runs on a worker; the vault is created in `poll` when
            // the OS answers, so the button only starts the prompt.
            ui::primary(
                t,
                submit_label,
                submit_key,
                s.gate_job.is_none(),
                |s: &mut State| {
                    s.setup_biometric();
                },
            )
            .default_button(),
        ]
    } else {
        vec![
            ui::primary(t, submit_label, submit_key, true, move |s: &mut State| {
                if s.setup_pin() && first_run {
                    let _ = s.create_vault();
                }
            })
            .default_button(),
        ]
    };
    ui::screen(
        s,
        "gate-setup",
        t,
        ui::header(s, t, i18n::t("app.title"), false, None),
        ui::body(items),
        Some(ui::footer(footer)),
    )
}

/// Verify the gate on every launch and after every idle lock.
pub fn unlock(s: &State, t: &AppTheme, k: &Kit) -> El {
    if s.needs_gate_setup() {
        return setup(s, t, k, false);
    }
    let biometric = s.gate_kind() == GateKind::Biometric;
    // `remember_pin` is only the preference; `remember_ready` means the OS store
    // really holds the marker. Never promise a one-press open without it.
    let remembered = !biometric && s.remember_pin && s.remember_ready;
    // With a remembered marker the field itself carries the whole hint, so a
    // second sentence above it would only add noise.
    let subtitle = if biometric {
        Some(crate::gate::UNLOCK_NOTE_BIOMETRIC)
    } else if remembered {
        None
    } else {
        Some("gate.pin_unlock_note")
    };
    let mut hero = col()
        .w_full()
        .gap(6.0)
        .pt(30.0)
        .pb(16.0)
        .items_center()
        .child(badge(t))
        .child(
            text(i18n::t("gate.unlock_title"))
                .font(HEADING)
                .color(t.text),
        );
    if let Some(subtitle) = subtitle {
        hero = hero.child(text(i18n::t(subtitle)).font(BODY).color(t.muted).wrap());
    }
    let mut items: Vec<El> = vec![hero];
    if !biometric {
        // Unlock sits inline to the right of the PIN field; Enter in the field
        // still presses it because it stays the screen's default button.
        // The text input defaults to its natural width; make it take the leftover
        // space so the button keeps its auto width. A remembered marker turns the
        // box into a read-only hint: the PIN must not be typed over a marker that
        // already opens the vault. Unticking "remember" makes it editable again.
        let field = row()
            .w_full()
            .center_y()
            .gap(10.0)
            .child(
                ui::input::<State, _>(
                    k,
                    "gate/pin",
                    &s.gate_pin,
                    |s: &mut State| &mut s.gate_pin,
                    if remembered {
                        i18n::t("gate.pin_remembered_hint")
                    } else {
                        i18n::t("gate.pin_hint")
                    },
                    true,
                )
                .grow(1.0)
                .min_w(0.0)
                .disabled(remembered),
            )
            .child(
                ui::primary_auto(
                    t,
                    i18n::t("gate.unlock"),
                    "gate/unlock",
                    true,
                    |s: &mut State| {
                        let _ = s.unlock_with_gate();
                    },
                )
                .default_button(),
            );
        items.push(ui::labelled(k, i18n::t("gate.pin"), field));
        // Remembering the PIN keeps a marker in the OS keystore, never the PIN; the
        // box only records intent until the next successful unlock proves the PIN.
        // The shared-device warning rides on the same row, in the danger colour.
        let mut remember_row = row()
            .key("gate/remember-row")
            .w_full()
            .gap(10.0)
            .center_y()
            .child(
                Checkbox::new(s.remember_pin)
                    .label(i18n::t("gate.remember"))
                    .on_toggle(|s: &mut State| s.set_remember_pin(!s.remember_pin))
                    .build(k)
                    .key("gate/remember"),
            );
        if s.remember_pin {
            remember_row = remember_row.child(
                text(i18n::t("gate.remember_warning"))
                    .key("gate/remember-note")
                    .font(CAPTION)
                    .color(t.danger)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            );
        }
        items.push(remember_row);
    }
    if let Some(err) = s.auth_error {
        items.push(ui::notice(t, i18n::t(err)));
        // A missing key or an old/corrupt vault cannot be fixed by retrying the gate.
        // Offer an explicit reset, never an automatic wipe: a transient keychain
        // failure must not destroy local-only accounts.
        if matches!(err, "gate.no_key" | "unlock.error" | "unlock.legacy") {
            items.push(ui::secondary(
                t,
                i18n::t("gate.clear_local"),
                "gate/clear-local",
                |s: &mut State| s.confirm_clear_data = true,
            ));
        }
    }
    // Without a PIN field there is no inline row to host the button, so the
    // biometric unlock keeps its full-width footer button.
    let footer = biometric.then(|| {
        ui::footer(vec![ui::primary(
            t,
            i18n::t(crate::gate::USE_BIOMETRIC),
            "gate/unlock",
            s.gate_job.is_none(),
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
        // No title on the unlock screen; the badge and "解锁" heading below carry the page.
        ui::header(s, t, "", false, None),
        ui::body(items),
        footer,
    )
}

/// First run: bind the gate, then create an empty keystore-only vault.
pub fn create(s: &State, t: &AppTheme, k: &Kit) -> El {
    setup(s, t, k, true)
}
