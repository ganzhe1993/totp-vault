use super::*;

/// A locked vault opens again only after the OS verified the user, and the
/// same gate opens it on the next launch.
#[test]
fn the_platform_gate_opens_the_next_launch() {
    let (mut state, dir) = fresh_gated_state("gate-unlock");
    let key_store = state.key_store.clone();
    state.lock();
    let mut r = rt(state);
    settle(&mut r);
    assert!(
        r.state.unlock_with_gate(),
        "a gated device starts the OS prompt"
    );
    assert!(r.state.finish_gate_job(Ok(())));
    assert!(r.state.vault.is_some());

    let mut restarted = State::new_at(dir.join("prefs.json"));
    restarted.vault_path = r.state.vault_path.clone();
    restarted.key_store = key_store;
    restarted.gate.platform = model::PlatformGate::Present;
    assert!(
        open_with_os(&mut restarted),
        "the gate opens it next launch"
    );
    assert_eq!(restarted.screen, Screen::Codes);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn auto_lock_picker_can_select_never() {
    let dir = temp_dir("lock-picker");
    let vault_path = dir.join("vault.dat");
    let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
    let mut state = State::with_fixtures_at(dir.join("prefs.json"));
    state.vault_path = vault_path;
    state.vault = Some(vault);
    state.screen = Screen::Settings;
    state.gate.platform = model::PlatformGate::Present;
    let mut r = rt(state);
    assert!(r.find("settings/lock-trigger").is_some());
    tap(&mut r, "settings/lock-trigger");
    assert!(r.state.lock_open);
    assert!(
        r.find("option0").is_some(),
        "listbox options were not mounted"
    );
    tap(&mut r, "option0"); // "Never"
    assert_eq!(r.state.auto_lock_min, 0);
    assert!(!r.state.lock_open);
    r.state.last_interaction = 0.0;
    r.frame(3601.0);
    settle(&mut r);
    assert_ne!(
        r.state.screen,
        Screen::Unlock,
        "never-lock must not lock an idle vault"
    );
    assert!(r.state.vault.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_lock_picker_applies_selected_minutes() {
    let dir = temp_dir("lock-minutes");
    let mut state = State::with_fixtures_at(dir.join("prefs.json"));
    state.screen = Screen::Settings;
    state.gate.platform = model::PlatformGate::Present;
    let mut r = rt(state);
    tap(&mut r, "settings/lock-trigger");
    assert!(r.find("option6").is_some());
    tap(&mut r, "option6"); // 30 minutes
    assert_eq!(r.state.auto_lock_min, 30);
    assert!(!r.state.lock_open);
    assert!(r.presented("settings/lock-trigger").is_some());
}

#[test]
fn settings_survive_a_restart() {
    let dir = temp_dir("prefs-restart");
    let path = dir.join("prefs.json");
    {
        let mut state = State::new_at(path.clone());
        state.set_auto_lock_min(0, 10.0);
        state.set_locale(1);
        state.cycle_theme();
        assert!(path.exists(), "settings must be written to disk");
    }
    let restarted = State::new_at(path);
    assert_eq!(
        restarted.auto_lock_min, 0,
        "never-lock must survive restart"
    );
    assert_eq!(restarted.locale, 1);
    assert_eq!(restarted.theme, crate::prefs::ThemeChoice::Light);
    assert_eq!(
        restarted.device_id.len(),
        36,
        "sync device id must be stable"
    );
    crate::i18n::set_locale(0);
}

/// A hand-picked language outranks the system language on every later launch; only
/// an install where nobody picked (no prefs file, or the data was cleared) follows
/// the OS.
#[test]
fn a_hand_picked_language_is_never_replaced_by_the_system() {
    let dir = temp_dir("locale-manual");
    let path = dir.join("prefs.json");
    {
        let mut state = State::new_at(path.clone());
        state.set_locale(6);
        assert!(state.prefs.locale_manual);
    }
    let mut restarted = State::new_at(path);
    assert_eq!(
        restarted.locale, 6,
        "a picked language survives the restart"
    );
    restarted.follow_system_locale();
    assert_eq!(
        restarted.locale, 6,
        "follow-the-system must not override a picked language"
    );
    crate::i18n::set_locale(0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn language_picker_lists_all_supported_locales() {
    let dir = temp_dir("lang-picker");
    let mut state = State::with_fixtures_at(dir.join("prefs.json"));
    state.screen = Screen::Settings;
    state.lang_open = true;
    let mut r = rt(state);
    for i in 0..crate::i18n::NAMES.len() {
        assert!(
            r.find(&format!("settings/lang/{i}")).is_some(),
            "missing language button {i}"
        );
    }
    assert!(
        r.find("settings/lang/8").is_some(),
        "the ninth language is Traditional Chinese"
    );
    assert!(r.find("settings/lang/system").is_some());
    tap(&mut r, "settings/lang/8");
    assert_eq!(r.state.locale, 8);
    assert_eq!(crate::i18n::tag(8), "zh-Hant");
    assert!(!r.state.lang_open, "picker closes after choosing");
    assert!(r.state.prefs.locale_manual);

    // Hand-picking a language is no longer a one-way door.
    tap(&mut r, "settings/language");
    tap(&mut r, "settings/lang/system");
    assert!(!r.state.prefs.locale_manual);
    assert_eq!(r.state.locale, crate::i18n::detect());
    assert!(!r.state.lang_open);
    crate::i18n::set_locale(0);
    let _ = std::fs::remove_dir_all(dir);
}

/// First run creates the vault behind the platform gate, and nothing app-owned
/// holds a secret of its own.
#[test]
fn a_fresh_device_creates_the_vault_behind_the_platform_gate() {
    let dir = temp_dir("gate-create");
    let prefs = dir.join("prefs.json");
    let mut state = State::new_at(prefs.clone());
    state.vault_path = dir.join("vault.dat");
    state.creating = true;
    state.screen = Screen::Unlock;
    state.key_store = Arc::new(MemoryKeyStore::default());
    state.gate.platform = model::PlatformGate::Present;

    let mut r = rt(state);
    assert!(r.find("gate/start").is_some(), "the start page is up");
    assert!(r.find("gate/pin").is_none(), "there is no PIN field");
    assert!(
        r.find("create/password").is_none(),
        "there is no password field anywhere"
    );
    // The button only starts the OS prompt; the verdict lands in poll.
    assert!(r.state.setup_gate());
    assert_eq!(r.state.gate.job, Some(model::GateJob::Setup));
    assert!(r.state.finish_gate_job(Ok(())));

    assert_eq!(r.state.screen, Screen::Codes);
    assert!(r.state.vault.is_some());
    assert!(!dir.join("gate.json").exists(), "no app-owned gate file");
    assert!(
        !dir.join("device.key").exists(),
        "no app-owned key file is left behind"
    );
    let vault_path = r.state.vault_path.clone();
    let key_store = r.state.key_store.clone();

    let mut restarted = State::new_at(prefs);
    restarted.vault_path = vault_path;
    restarted.key_store = key_store;
    restarted.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut restarted), "the OS gate opens it again");
    assert_eq!(restarted.screen, Screen::Codes);
    let _ = std::fs::remove_dir_all(dir);
}

/// Locking hides the codes; getting them back always goes through the gate.
#[test]
fn a_locked_vault_requires_the_platform_gate_again() {
    let (state, dir) = fresh_gated_state("gate-lock");
    let mut r = rt(state);
    r.state.lock();
    settle(&mut r);
    assert!(r.find("gate/unlock").is_some());
    assert!(r.find("unlock/password").is_none());
    assert!(r.state.unlock_with_gate());
    assert!(r.state.finish_gate_job(Ok(())));
    assert!(r.state.vault.is_some(), "the verified gate unlocks");
    let _ = std::fs::remove_dir_all(dir);
}

/// A biometric gate must not make the user press "Verify" again after the idle
/// timer locked the vault: the unlock page itself owes one system prompt.
#[test]
fn idle_auto_lock_raises_the_platform_prompt() {
    let (mut state, dir) = fresh_gated_state("auto-gate");
    state.auto_lock_min = 1;
    state.last_interaction = 0.0;
    state.gate.window_focused = true;
    let mut r = rt(state);
    // Exactly the limit: one frame, one poll at the deadline, no follow-up poll
    // that could take the test stub's verdict and clear the job before we look.
    r.frame(60.0);
    assert!(r.state.vault.is_none(), "the idle timer locked the vault");
    assert_eq!(r.state.screen, Screen::Unlock);
    assert_eq!(
        r.state.gate.job,
        Some(model::GateJob::Unlock),
        "the OS prompt is raised while the unlock page is drawn"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The same idle lock, while another app is in front, must not pull the user out
/// of it: the prompt waits for the focus gain that brings the window back.
#[test]
fn idle_auto_lock_waits_for_focus_before_prompting() {
    let (mut state, dir) = fresh_gated_state("auto-gate-blur");
    state.auto_lock_min = 1;
    state.last_interaction = 0.0;
    state.gate.window_focused = false;
    let mut r = rt(state);
    r.frame(60.0);
    assert!(r.state.vault.is_none(), "the idle timer locked the vault");
    assert!(
        r.state.gate.job.is_none(),
        "no prompt while another app is in front"
    );
    assert!(r.state.gate.auto_unlock_pending);
    // The focus callback consumes the arm through this exact call.
    assert!(r.state.resume_gate_unlock());
    assert_eq!(r.state.gate.job, Some(model::GateJob::Unlock));
    assert!(!r.state.gate.auto_unlock_pending);
    let _ = std::fs::remove_dir_all(dir);
}

/// A probe that could not run is not "this device has no gate": the vault stays closed.
/// The old `bool` collapsed `Failed`/`LockedOut` into `false` and opened from the keystore.
#[test]
fn a_probe_that_cannot_run_keeps_the_vault_closed() {
    let (mut state, dir) = fresh_gated_state("gate-probe-failed");
    state.lock();
    state.gate.platform = model::PlatformGate::Unknown;
    assert!(state.land_gate_probe(Err(rune::UserPresenceError::Failed(
        "sensor unavailable".into()
    ))));
    assert_eq!(
        state.gate.platform,
        model::PlatformGate::Refused(crate::gate::FAILED)
    );
    assert_eq!(state.gate_refused(), Some(crate::gate::FAILED));
    assert!(
        state.vault.is_none(),
        "a failed probe must not release the keystore key"
    );
    assert_eq!(state.screen, Screen::Unlock);
    let _ = std::fs::remove_dir_all(dir);
}

/// A locked-out sensor is a gate that refuses, not a device without one.
#[test]
fn a_locked_out_probe_fails_closed() {
    let (mut state, dir) = fresh_gated_state("gate-probe-locked");
    state.lock();
    state.gate.platform = model::PlatformGate::Unknown;
    assert!(state.land_gate_probe(Err(rune::UserPresenceError::LockedOut)));
    assert_eq!(
        state.gate.platform,
        model::PlatformGate::Refused(crate::gate::LOCKED_OUT)
    );
    assert!(state.vault.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// A device with nothing enrolled has no gate step: the keystore's at-rest protection
/// opens it, and the UI says so.
#[test]
fn a_device_with_nothing_enrolled_opens_from_the_keystore() {
    let (mut state, dir) = fresh_gated_state("gate-probe-absent");
    state.lock();
    state.gate.platform = model::PlatformGate::Unknown;
    assert!(state.land_gate_probe(Err(rune::UserPresenceError::NotEnrolled)));
    assert_eq!(state.gate.platform, model::PlatformGate::Absent);
    assert!(state.vault.is_some(), "no gate means the keystore opens it");
    let _ = std::fs::remove_dir_all(dir);
}

/// Closing the system sheet is not an authentication failure: no notice, no log line,
/// and the vault stays locked.
#[test]
fn a_cancelled_verification_is_silent() {
    let (mut state, dir) = fresh_gated_state("gate-cancelled");
    state.lock();
    state.gate.platform = model::PlatformGate::Present;
    assert!(state.start_gate_prompt(model::GateJob::Unlock));
    let generation = state.gate.generation;
    assert!(state.finish_gate_answer(generation, Err(rune::UserPresenceError::Cancelled)));
    assert!(state.gate.job.is_none());
    assert!(
        state.gate.auth_error.is_none(),
        "a dismissed prompt must not read as a failed unlock"
    );
    assert!(state.vault.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// A verdict from a prompt a lock abandoned can never release the key: the generation
/// fence is what makes the lock authoritative.
#[test]
fn a_stale_verdict_cannot_unlock_after_a_lock() {
    let (mut state, dir) = fresh_gated_state("gate-stale");
    assert!(state.start_gate_prompt(model::GateJob::Unlock));
    let generation = state.gate.generation;
    state.lock();
    assert!(
        !state.finish_gate_answer(generation, Ok(())),
        "the answer belongs to the prompt the lock abandoned"
    );
    assert!(state.vault.is_none());
    assert_eq!(state.screen, Screen::Unlock);
    let _ = std::fs::remove_dir_all(dir);
}

/// Running out of retries is a refusal, not a fallback to the keystore.
#[test]
fn a_locked_out_verification_fails_closed() {
    let (mut state, dir) = fresh_gated_state("gate-locked-verify");
    state.lock();
    state.gate.platform = model::PlatformGate::Present;
    assert!(state.start_gate_prompt(model::GateJob::Unlock));
    let generation = state.gate.generation;
    assert!(state.finish_gate_answer(generation, Err(rune::UserPresenceError::LockedOut)));
    assert_eq!(state.gate.auth_error, Some(crate::gate::LOCKED_OUT));
    assert!(state.vault.is_none());
    let _ = std::fs::remove_dir_all(dir);
}
