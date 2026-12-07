use rune::{UserPresenceError, UserPresenceResult};

use super::*;

impl State {
    /// `true` once the startup probe found an enrolled platform gate. Views read
    /// this cached answer instead of asking the platform during a paint.
    pub fn platform_gate_available(&self) -> bool {
        self.gate.platform == PlatformGate::Present
    }

    /// Whether a platform gate exists at all, even one that currently refuses to verify.
    /// The auto-lock policy follows this: a locked-out sensor is still a gate, and the
    /// device must not fall back to "no gate, no idle timer".
    pub fn platform_gate_present(&self) -> bool {
        matches!(
            self.gate.platform,
            PlatformGate::Present | PlatformGate::Refused(_)
        )
    }

    /// The probe has not answered yet. Gate screens say "checking" instead of guessing
    /// which way the device will open.
    pub fn gate_probe_pending(&self) -> bool {
        self.gate.platform == PlatformGate::Unknown
    }

    /// Why the platform gate refuses to verify, when it does (`LockedOut`/`Failed`).
    /// The gate screens show this instead of the "no gate" note.
    pub fn gate_refused(&self) -> Option<&'static str> {
        match self.gate.platform {
            PlatformGate::Refused(key) => Some(key),
            _ => None,
        }
    }

    /// No system prompt is up, so the unlock/create button may start one.
    pub fn gate_prompt_idle(&self) -> bool {
        self.gate.job.is_none()
    }

    /// Ask a worker whether this device has an enrolled platform gate. Called from
    /// `on_ready`; the answer lands through `poll` and decides how the app opens.
    ///
    /// Android has no availability probe in Rune v1: enrollment is learned by asking
    /// `Tx::request_user_presence` once. It starts as `Present` (the prompt *is* the probe)
    /// and a `NotEnrolled`/`Unavailable` answer demotes the device to `Absent`.
    pub fn start_gate_probe(&mut self) {
        #[cfg(target_os = "android")]
        {
            self.land_gate_probe(Ok(()));
        }
        #[cfg(not(target_os = "android"))]
        self.gate
            .probe
            .request((), |()| crate::gate::platform_available());
    }

    /// Land the availability probe and act on it. A gated device raises the OS prompt;
    /// a device with no gate opens straight from the keystore, because the keystore's
    /// own at-rest protection is all the boundary that device has. A gate that refuses
    /// (`LockedOut`/`Failed`) does neither: it fails closed.
    pub fn take_gate_probe(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.gate.probe.take() else {
            return false;
        };
        let changed = self.land_gate_probe(result);
        if changed {
            tx.instant();
        }
        changed
    }

    /// Apply a probe result. Split from `take_gate_probe` so tests and the Android path
    /// can land one without a worker.
    pub(crate) fn land_gate_probe(&mut self, result: UserPresenceResult) -> bool {
        let next = match result {
            Ok(()) => PlatformGate::Present,
            Err(UserPresenceError::NotEnrolled | UserPresenceError::Unavailable) => {
                PlatformGate::Absent
            }
            Err(UserPresenceError::LockedOut) => PlatformGate::Refused(crate::gate::LOCKED_OUT),
            // A probe that could not run is an error, not a device without a gate: the
            // old bool collapsed these and silently opened from the keystore.
            Err(UserPresenceError::Cancelled | UserPresenceError::Failed(_)) => {
                PlatformGate::Refused(crate::gate::FAILED)
            }
            // `UserPresenceError` is `#[non_exhaustive]`.
            Err(_) => PlatformGate::Refused(crate::gate::FAILED),
        };
        if self.gate.platform == next {
            return false;
        }
        self.gate.platform = next;
        self.enforce_lock_policy();
        if !self.creating && self.vault.is_none() && self.vault_path.exists() {
            match next {
                PlatformGate::Present => {
                    self.start_gate_prompt(GateJob::Unlock);
                }
                PlatformGate::Absent => {
                    let _ = self.unlock_from_keystore();
                }
                // Refused stays closed; the screen shows why and the button retries.
                PlatformGate::Refused(_) | PlatformGate::Unknown => {}
            }
        }
        true
    }

    /// Start the OS prompt for `job` on a worker (Android: queue it for `poll`, which hands
    /// it to Rune's presence API). Returns false when a prompt is already up (a double
    /// click must not raise two sheets).
    pub(crate) fn start_gate_prompt(&mut self, job: GateJob) -> bool {
        if self.gate.job.is_some() {
            return false;
        }
        self.gate.generation = self.gate.generation.wrapping_add(1);
        let generation = self.gate.generation;
        self.gate.job = Some(job);
        self.gate.auth_error = None;
        #[cfg(target_os = "android")]
        {
            self.gate.wanted = Some(generation);
        }
        #[cfg(not(target_os = "android"))]
        {
            // Tests drive the verdict through `finish_gate_job`; spawning the real OS
            // prompt would make them depend on the machine (and could show a sheet).
            #[cfg(test)]
            let _ = generation;
            #[cfg(not(test))]
            {
                self.gate.cancel = crate::gate::CancelToken::default();
                let cancel = self.gate.cancel.clone();
                let parent = self.gate.parent;
                self.gate.verdict.request(
                    (generation, parent, cancel),
                    |(generation, parent, cancel)| {
                        (generation, crate::gate::platform_verify(parent, &cancel))
                    },
                );
            }
        }
        true
    }

    /// Android: hand the prompt a handler asked for to Rune's presence API. Runs in `poll`,
    /// so the request reaches the host after this frame is drawn. No visible state changes
    /// here: the button was disabled when the job was recorded.
    pub fn issue_gate_prompt(&mut self, _tx: &mut rune::Tx) -> bool {
        #[cfg(target_os = "android")]
        {
            let Some(generation) = self.gate.wanted.take() else {
                return false;
            };
            if self.gate.job.is_none() || generation != self.gate.generation {
                return false;
            }
            let reason = crate::i18n::t(crate::gate::TITLE);
            _tx.request_user_presence(
                rune::UserPresenceOptions::new(reason),
                move |s: &mut State, result, tx| {
                    if s.finish_gate_answer(generation, result) {
                        tx.instant();
                    }
                },
            );
        }
        false
    }

    /// Drop a running prompt. The prompt may still be on screen (Windows and polkit do not
    /// let the app dismiss their UI), but `generation` moves on, so its verdict can never
    /// undo a lock; Apple's worker notices the token and closes its sheet.
    pub(crate) fn cancel_gate_prompt(&mut self) {
        self.gate.job = None;
        self.gate.generation = self.gate.generation.wrapping_add(1);
        self.gate.cancel.cancel();
        self.gate.verdict.cancel();
        #[cfg(target_os = "android")]
        {
            self.gate.wanted = None;
        }
    }

    /// Land the desktop prompt's verdict and finish the action that asked for it. Called
    /// from `poll` only, on the UI thread, after the OS answered.
    pub fn take_gate_verdict(&mut self, tx: &mut rune::Tx) -> bool {
        let Some((generation, result)) = self.gate.verdict.take() else {
            return false;
        };
        let changed = self.finish_gate_answer(generation, result);
        if changed {
            tx.instant();
        }
        changed
    }

    /// Fence a prompt answer by generation: an answer for a prompt that a lock (or a newer
    /// request) abandoned is ignored. Rune's presence API does the same with its request id.
    pub(crate) fn finish_gate_answer(
        &mut self,
        generation: u64,
        result: UserPresenceResult,
    ) -> bool {
        if generation == 0 || generation != self.gate.generation || self.gate.job.is_none() {
            return false;
        }
        self.finish_gate_job(result)
    }

    /// The verdict handler itself, split from the fencing so a test can drive a job
    /// without a real OS prompt.
    pub(crate) fn finish_gate_job(&mut self, result: UserPresenceResult) -> bool {
        let Some(job) = self.gate.job.take() else {
            return false;
        };
        match result {
            Ok(()) => match job {
                GateJob::Unlock => {
                    let _ = self.unlock_from_keystore();
                }
                GateJob::Setup => {
                    let _ = self.create_vault();
                }
            },
            // The user closed the sheet: not an authentication failure, not a log line.
            Err(UserPresenceError::Cancelled) => {}
            Err(UserPresenceError::LockedOut) => {
                self.gate.auth_error = Some(crate::gate::LOCKED_OUT);
                crate::diag::warn("gate/verify", "system verification is locked out");
            }
            Err(UserPresenceError::NotEnrolled) => {
                // The credential the probe found is gone. This attempt stays closed; the
                // next one opens under the keystore, like a device that never had a gate.
                self.gate.platform = PlatformGate::Absent;
                self.gate.auth_error = Some(crate::gate::NOT_ENROLLED);
                self.enforce_lock_policy();
            }
            Err(UserPresenceError::Unavailable) => {
                #[cfg(target_os = "android")]
                {
                    // Android's probe is the first prompt, so "cannot verify" here means
                    // there is no usable lock credential on this device.
                    self.gate.platform = PlatformGate::Absent;
                    self.enforce_lock_policy();
                }
                #[cfg(not(target_os = "android"))]
                {
                    self.gate.auth_error = Some(crate::gate::UNAVAILABLE);
                }
            }
            Err(UserPresenceError::Failed(_)) => {
                self.gate.auth_error = Some(crate::gate::FAILED);
                crate::diag::warn("gate/verify", crate::gate::FAILED);
            }
            // `UserPresenceError` is `#[non_exhaustive]`.
            Err(_) => {
                self.gate.auth_error = Some(crate::gate::FAILED);
                crate::diag::warn("gate/verify", crate::gate::FAILED);
            }
        }
        true
    }

    /// First run: verify with the OS when this device has a gate, then create the vault.
    /// A device with no platform gate creates it directly; there is no app PIN to invent.
    pub fn setup_gate(&mut self) -> bool {
        match self.gate.platform {
            PlatformGate::Unknown => {
                self.start_gate_probe();
                false
            }
            PlatformGate::Present => self.start_gate_prompt(GateJob::Setup),
            PlatformGate::Absent => self.create_vault(),
            PlatformGate::Refused(_) => {
                // A sensor that was busy or locked out may have recovered.
                self.gate.platform = PlatformGate::Unknown;
                self.start_gate_probe();
                false
            }
        }
    }

    /// Open the vault: ask the OS first when this device has a gate. With no gate, the
    /// key is read straight from the keystore after a failed-unlock retry.
    pub fn unlock_with_gate(&mut self) -> bool {
        match self.gate.platform {
            PlatformGate::Present => self.start_gate_prompt(GateJob::Unlock),
            PlatformGate::Absent => self.unlock_from_keystore(),
            PlatformGate::Unknown => {
                self.start_gate_probe();
                false
            }
            PlatformGate::Refused(_) => {
                self.gate.platform = PlatformGate::Unknown;
                self.start_gate_probe();
                false
            }
        }
    }

    /// Keystore access + AEAD verification. Used after a successful platform
    /// verification, and directly when this device has no platform gate at all.
    pub(crate) fn unlock_from_keystore(&mut self) -> bool {
        let id = match totpvault_vault::v2::read_vault_id(&self.vault_path) {
            Ok(id) => id,
            Err(e) => {
                self.gate.auth_error = Some("unlock.error");
                crate::diag::error("vault/header", &e.to_string());
                return false;
            }
        };
        let key = match self.key_store.load(&id) {
            Ok(Some(k)) => k,
            Ok(None) => {
                self.gate.auth_error = Some("gate.no_key");
                crate::diag::error("keystore", "no data key for this vault");
                return false;
            }
            Err(e) => {
                self.gate.auth_error = Some("gate.no_key");
                crate::diag::error("keystore", &e);
                return false;
            }
        };
        match Vault::unlock_with_key(&self.vault_path, &key) {
            Ok(vault) => {
                self.adopt_vault(vault);
                true
            }
            Err(e) => {
                self.gate.auth_error = Some("unlock.error");
                crate::diag::error("vault/unlock", &e.to_string());
                false
            }
        }
    }

    /// A gated device may open the vault as soon as the platform match succeeds. Called
    /// from `on_ready`, from the idle auto-lock and from the focus gain that follows one.
    /// Returns true when the OS prompt was actually raised.
    pub fn try_gate_unlock(&mut self) -> bool {
        if self.creating || self.vault.is_some() || !self.vault_path.exists() {
            return false;
        }
        if !self.platform_gate_available() {
            return false;
        }
        self.unlock_with_gate()
    }
}
