use super::*;

impl State {
    /// Persist settings after a user change. Failure is visible in the UI and
    /// the log rather than silently losing the change on the next launch.
    pub fn save_prefs(&mut self) {
        if let Err(e) = crate::prefs::save_to(&self.prefs_path, &self.prefs) {
            crate::diag::error("prefs/save", &e);
            self.net.error_detail = Some(crate::i18n::t("settings.save_failed").to_string());
        }
    }

    /// Write the active auto-lock value into state and the persisted copy. Both are
    /// always set together, so one place owns the pair.
    fn store_auto_lock(&mut self, minutes: u32) {
        self.auto_lock_min = minutes;
        self.prefs.auto_lock_min = minutes;
    }

    pub fn set_auto_lock_min(&mut self, minutes: u32, clock: f64) {
        // Biometric unlock on a phone has one permitted policy. Refuse the picker's
        // value instead of trusting that the control was not drawn.
        let minutes = if self.requires_immediate_lock() {
            crate::prefs::AUTO_LOCK_IMMEDIATE
        } else {
            minutes
        };
        self.store_auto_lock(minutes);
        // Changing the timeout restarts the idle window; don't lock the user out
        // immediately after they pick a shorter interval.
        self.touch(clock);
        self.save_prefs();
    }

    /// True when this device must lock the moment the app leaves the foreground.
    /// A mobile biometric gate is the only such case: it is the platform the user
    /// can pick up and hand over, so an idle timer is not enough.
    pub fn requires_immediate_lock(&self) -> bool {
        // A refused gate (locked out, OS error) still exists: forgetting it here would
        // drop the immediate lock and let a phone sit unlocked on the code list.
        self.mobile && self.platform_gate_present()
    }

    /// Store the forced policy without writing a file. Called while a state is
    /// constructed (scenes and tests may use a path they do not own) and when the
    /// startup probe lands; the real app persists it in `on_ready`.
    pub(crate) fn enforce_lock_policy(&mut self) {
        if self.requires_immediate_lock() {
            self.store_auto_lock(crate::prefs::AUTO_LOCK_IMMEDIATE);
            // The row is about to disappear; do not leave an open picker behind it.
            self.lock_open = false;
        } else if self.auto_lock_min == crate::prefs::AUTO_LOCK_IMMEDIATE {
            // A gate that is no longer biometric has a normal picker again;
            // never leave it showing a value that is not in the list.
            self.store_auto_lock(crate::prefs::DEFAULT_AUTO_LOCK_MIN);
        }
    }

    /// Lock because the window left the screen (mobile background, not idle time).
    /// Returns true only when this transition changed visible state.
    pub fn lock_on_leaving_foreground(&mut self, clock: f64) -> bool {
        if !self.requires_immediate_lock() {
            return false;
        }
        // The next focus gain runs the sensor. Arming even when the vault was
        // already locked means a dismissed prompt does not turn the following
        // return into a tap.
        self.gate.auto_unlock_pending = true;
        if self.vault.is_none() {
            return false;
        }
        self.lock();
        self.last_interaction = clock;
        true
    }

    /// Consume the one-shot foreground unlock. Called on a focus gain, once the
    /// app is active again: LocalAuthentication refuses a prompt raised while
    /// the app is still inactive, and the focus callback is that boundary. The
    /// same boundary serves a desktop idle lock that happened while another app
    /// was in front.
    pub fn resume_gate_unlock(&mut self) -> bool {
        if !self.gate.auto_unlock_pending {
            return false;
        }
        self.gate.auto_unlock_pending = false;
        self.try_gate_unlock()
    }

    /// Lock after the idle timer expired. Unlike a manual lock, the unlock page is
    /// the result of the app sitting idle, so a biometric gate raises the OS prompt
    /// without a tap, like the OS lock screen. Only while the window has focus: a
    /// prompt owned by an inactive window would pull the user out of another app,
    /// so that case is armed for the next focus gain instead.
    pub(crate) fn lock_after_idle(&mut self, clock: f64) {
        self.lock();
        self.last_interaction = clock;
        if !self.platform_gate_available() {
            return;
        }
        if self.gate.window_focused {
            self.try_gate_unlock();
        } else {
            self.gate.auto_unlock_pending = true;
        }
    }

    /// Adopt the OS language until a language is picked by hand. `prefs.locale_manual`
    /// is what makes the hand-picked one stick on every later launch.
    pub fn follow_system_locale(&mut self) {
        if self.prefs.locale_manual {
            return;
        }
        let detected = crate::i18n::detect();
        self.locale = detected;
        self.prefs.locale = detected;
        crate::i18n::set_locale(detected);
    }

    pub fn set_locale(&mut self, index: usize) {
        self.locale = index.min(crate::i18n::NAMES.len() - 1);
        self.prefs.locale = self.locale;
        self.prefs.locale_manual = true;
        crate::i18n::set_locale(self.locale);
        self.save_prefs();
    }

    /// Let the OS language take over again after a hand-picked one. Later launches
    /// keep following the system until a language is picked by hand once more.
    pub fn use_system_locale(&mut self) {
        self.prefs.locale_manual = false;
        self.follow_system_locale();
        self.save_prefs();
    }

    pub fn cycle_theme(&mut self) {
        self.theme = match self.theme {
            ThemeChoice::System => ThemeChoice::Light,
            ThemeChoice::Light => ThemeChoice::Dark,
            ThemeChoice::Dark => ThemeChoice::System,
        };
        self.prefs.theme_override = self.theme;
        self.save_prefs();
    }

    /// Space between the system status bar and the app content on iOS/Android.
    /// The setting is absolute so shrinking it moves the content back up; the
    /// preference layer clamps it to 20..=200 pt.
    pub fn phone_top_inset(&self) -> f32 {
        self.prefs.phone_top_pad as f32
    }

    pub fn set_phone_top_pad(&mut self, px: i32) {
        self.prefs.phone_top_pad = px.clamp(
            crate::prefs::PHONE_TOP_PAD_MIN,
            crate::prefs::PHONE_TOP_PAD_MAX,
        );
        self.save_prefs();
    }

    /// Bar geometry is plain UI preference: no secret material, saved with the
    /// other non-secret settings. Values are clamped here as well as on load.
    pub fn set_bottom_bar_h(&mut self, px: i32) {
        self.prefs.bottom_bar_h = px.clamp(
            crate::prefs::BOTTOM_BAR_H_MIN,
            crate::prefs::BOTTOM_BAR_H_MAX,
        );
        self.save_prefs();
    }

    pub fn set_bottom_content_y(&mut self, px: i32) {
        self.prefs.bottom_content_y = px.clamp(
            crate::prefs::BOTTOM_CONTENT_Y_MIN,
            crate::prefs::BOTTOM_CONTENT_Y_MAX,
        );
        self.save_prefs();
    }

    pub fn top_bar_h(&self) -> f32 {
        self.prefs.top_bar_h as f32
    }

    pub fn top_content_y(&self) -> f32 {
        self.prefs.top_content_y as f32
    }

    pub fn bottom_bar_h(&self) -> f32 {
        self.prefs.bottom_bar_h as f32
    }

    pub fn bottom_content_y(&self) -> f32 {
        self.prefs.bottom_content_y as f32
    }
}
