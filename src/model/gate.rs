use super::*;

impl State {
    /// `Some(true)` once the startup probe found an enrolled platform gate. Views read
    /// this cached answer instead of asking the platform during a paint.
    pub fn platform_gate_available(&self) -> bool {
        self.gate.platform == Some(true)
    }

    /// The probe has not answered yet. Gate screens say "checking" instead of guessing
    /// which way the device will open.
    pub fn gate_probe_pending(&self) -> bool {
        self.gate.platform.is_none()
    }

    /// Ask a worker whether this device has an enrolled platform gate. Called from
    /// `on_ready`; the answer lands through `poll` and decides how the app opens.
    pub fn start_gate_probe(&mut self) {
        self.gate
            .probe
            .request((), |()| crate::gate::platform_available());
    }

    /// Land the availability probe and act on it. A gated device raises the OS prompt;
    /// a device with no gate opens straight from the keystore, because the keystore's
    /// own at-rest protection is all the boundary that device has.
    pub fn take_gate_probe(&mut self) -> bool {
        let Some(available) = self.gate.probe.take() else {
            return false;
        };
        if self.gate.platform == Some(available) {
            return false;
        }
        self.gate.platform = Some(available);
        self.enforce_lock_policy();
        if !self.creating && self.vault.is_none() {
            if available {
                self.try_gate_unlock();
            } else {
                let _ = self.unlock_from_keystore();
            }
        }
        true
    }

    /// Start the OS prompt for `job` on a worker. Returns false when a prompt is already
    /// up (a double click must not raise two sheets).
    pub(crate) fn start_gate_prompt(&mut self, job: GateJob) -> bool {
        if self.gate.job.is_some() {
            return false;
        }
        self.gate.job = Some(job);
        self.gate.auth_error = None;
        let parent = self.gate.parent;
        self.gate
            .verdict
            .request(parent, crate::gate::platform_verify);
        true
    }

    /// Drop a running prompt. The worker may finish later; `Latest` then discards its
    /// answer, so a lock can never be undone by a verification started before it.
    pub(crate) fn cancel_gate_prompt(&mut self) {
        self.gate.job = None;
        self.gate.verdict.cancel();
    }

    /// Land the platform prompt's verdict and finish the action that asked for it. Called
    /// from `poll` only, on the UI thread, after the OS answered.
    pub fn take_gate_verdict(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(verified) = self.gate.verdict.take() else {
            return false;
        };
        let clock = tx.clock();
        let changed = self.finish_gate_job(verified, clock);
        if changed {
            tx.instant();
        }
        changed
    }

    /// The verdict handler itself, split from `Latest::take` so a test can drive a job
    /// without a real OS prompt.
    pub(crate) fn finish_gate_job(&mut self, verified: bool, _clock: f64) -> bool {
        let Some(job) = self.gate.job.take() else {
            return false;
        };
        if !verified {
            self.gate.auth_error = Some(crate::gate::FAILED);
            crate::diag::warn("gate/verify", crate::gate::FAILED);
            return true;
        }
        match job {
            GateJob::Unlock => {
                let _ = self.unlock_from_keystore();
            }
            GateJob::Setup => {
                let _ = self.create_vault();
            }
        }
        true
    }

    /// First run: verify with the OS when this device has a gate, then create the vault.
    /// A device with no platform gate creates it directly; there is no app PIN to invent.
    pub fn setup_gate(&mut self) -> bool {
        if self.gate_probe_pending() {
            self.start_gate_probe();
            return false;
        }
        if self.platform_gate_available() {
            return self.start_gate_prompt(GateJob::Setup);
        }
        self.create_vault()
    }

    /// Open the vault: ask the OS first when this device has a gate. With no gate, the
    /// key is read straight from the keystore after a failed-unlock retry.
    pub fn unlock_with_gate(&mut self) -> bool {
        if self.platform_gate_available() {
            return self.start_gate_prompt(GateJob::Unlock);
        }
        if self.gate_probe_pending() {
            self.start_gate_probe();
            return false;
        }
        self.unlock_from_keystore()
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
