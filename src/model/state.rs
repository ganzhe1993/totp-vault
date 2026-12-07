use super::*;

/// Whether this device can verify the user with the platform's own gate.
///
/// The old `Option<bool>` could not tell "no gate exists" from "the gate exists but
/// cannot run right now", so a locked-out or failing sensor looked like a device with
/// no gate and the vault opened from the keystore. These are separate states now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlatformGate {
    /// The startup probe has not answered yet: no screen may guess either way.
    #[default]
    Unknown,
    /// An enrolled platform gate exists; open only after it verifies.
    Present,
    /// No platform gate to run (`Unavailable`/`NotEnrolled`). Opening is left to the
    /// keystore's own at-rest protection, and the UI says so.
    Absent,
    /// The gate exists but refuses (`LockedOut`/`Failed`). Fail closed: the reason is an
    /// i18n key shown on the gate screen, and the unlock button retries the probe.
    Refused(&'static str),
}

/// The platform gate: whether this device has one, the prompt in flight and its verdict.
#[derive(Default)]
pub struct Gate {
    /// Why the last unlock was refused, as an i18n key.
    pub auth_error: Option<&'static str>,
    /// A biometric gate owes the sensor one prompt on the next focus gain. Set
    /// while a phone backgrounds the app and by the desktop idle auto-lock;
    /// consumed once, so returning to the window unlocks without a tap and a
    /// dismissed prompt never retriggers itself.
    pub auto_unlock_pending: bool,
    /// Whether the live window currently has focus, kept by `on_focus`. An idle
    /// auto-lock raises the OS prompt right away only while the window is
    /// focused; a prompt owned by an inactive window would pull the user out of
    /// another app, so that case waits for the focus gain instead.
    pub window_focused: bool,
    /// The action waiting on the platform prompt, or `None` when no prompt is up.
    pub job: Option<GateJob>,
    /// Identifies the prompt `job` is waiting on. Every start and every cancel bumps it,
    /// so a verdict from an abandoned prompt can never release the key (Rune's presence
    /// API fences with a request id for the same reason).
    pub generation: u64,
    /// Verdict of the running desktop prompt. The prompt itself runs on a `Latest` worker
    /// (the UI thread must never block in the OS API); `poll` takes the answer here.
    pub verdict: rune::Latest<(u64, rune::UserPresenceResult)>,
    /// Whether the platform gate is enrolled, absent, or refusing. `Unknown` until the
    /// startup probe lands, so views never call the platform check themselves.
    pub platform: PlatformGate,
    /// Pending availability probe; taken in `poll`.
    pub probe: rune::Latest<rune::UserPresenceResult>,
    /// Cancellation for the desktop worker. A lock flips it so Apple's system sheet is
    /// dismissed instead of staying up after the vault locked.
    pub cancel: crate::gate::CancelToken,
    /// Android: the generation `poll` still has to hand to `Tx::request_user_presence`.
    /// Rune owns the `BiometricPrompt` there, so no worker of ours runs.
    #[cfg(target_os = "android")]
    pub wanted: Option<u64>,
    /// Native window handle for the system prompt's owner (Windows Hello). Captured in
    /// `on_ready` from the live window; `None` on every other target.
    pub parent: Option<isize>,
}

#[derive(Default)]
pub struct Transfer {
    /// Plaintext `totpvault-transfer://` QR strings: one symbol per batch, no key.
    pub qr_frames: Vec<String>,
    pub qr_index: usize,
    pub qr: Option<rune::Pixels>,
    /// Counts for the generated same-app transfer, shown under the symbol.
    pub exported: usize,
    pub skipped: usize,
    /// Parsed app transfer QR awaiting confirmation.
    pub import: TransferImport,
    /// Parsed Google Authenticator migration QR awaiting confirmation.
    pub google_import: GoogleImport,
    /// Outbound Google-compatible transfer codes and their rendered QR symbols.
    pub google_export: GoogleExport,
    /// The QR symbol being dragged sideways, if any. One pointer, so at most one.
    pub qr_drag: Option<QrDrag>,
}

/// Off-thread import/sync state: the round in flight, its published progress and the
/// credential it runs with.
pub struct Net {
    pub sync: SyncState,
    /// Set when the vault opens or the cloud screen opens with credentials configured:
    /// one round is due. Consumed by `tick`, which is where time-driven work belongs.
    pub unlock_sync: bool,
    /// Set by `persist` when a local add/delete/restore landed with credentials configured,
    /// and by a successful token import. An explicit edit or a fresh token syncs at once,
    /// bypassing the unlock/focus throttle.
    pub edit_sync: bool,
    pub sync_error: Option<&'static str>,
    /// Catalogue key, not translated text: switching language must retranslate it.
    pub sync_message: Option<&'static str>,
    /// The cause of the last failure in the app's own words, already localised: the
    /// settings screens show it under the state line. Never a raw library error — the
    /// transport text is English, carries the API url, and belongs in the log only
    /// (see `diag::redact`).
    pub error_detail: Option<String>,
    /// Clock time an automatic retry of a round that died at the socket layer is due.
    /// 0 means nothing scheduled; `tick` fires it as soon as the round is allowed.
    pub sync_retry_at: f64,
    /// Automatic attempts this failure streak has used, so a real outage backs off
    /// instead of turning into a request loop. Reset by a success or a user action.
    pub sync_retry_n: u8,
    /// Stage the running network job last published; read lock-free every tick so the
    /// UI can say what it is waiting on instead of showing a frozen window.
    pub net_progress: Option<crate::cloud::Progress>,
    /// Last stage tuple already drawn, so `tick` only reports a change once.
    pub net_step: (u8, u8, u8),
    /// Wall-clock ms the running job started, for the elapsed-time line.
    pub net_started_ms: i64,
    /// Bumped by every persisted local change: a sync that started earlier must not
    /// overwrite an edit made while it was in flight.
    pub edit_seq: u64,
    /// `edit_seq` when the running round started.
    pub sync_seq: u64,
    pub last_sync_ms: i64,
    pub credentials: Option<Credentials>,
    pub cloud_token: TextEdit,
    pub cloud_busy: bool,
    pub import_seq: u64,
    pub device_count: usize,
    /// Import and sync run off the UI thread; results land here and are taken in `poll`.
    pub import_latest: rune::Latest<Result<Credentials, crate::cloud::ImportError>>,
    pub sync_latest: rune::Latest<Result<crate::cloud::SyncReport, String>>,
}

impl Default for Net {
    fn default() -> Self {
        Self {
            sync: SyncState::Idle,
            unlock_sync: false,
            edit_sync: false,
            sync_error: None,
            sync_message: None,
            error_detail: None,
            sync_retry_at: 0.0,
            sync_retry_n: 0,
            net_progress: None,
            net_step: (0, 0, 0),
            net_started_ms: 0,
            edit_seq: 0,
            sync_seq: 0,
            last_sync_ms: 0,
            credentials: None,
            cloud_token: TextEdit::new(""),
            cloud_busy: false,
            import_seq: 0,
            device_count: 0,
            import_latest: rune::Latest::default(),
            sync_latest: rune::Latest::default(),
        }
    }
}

pub struct State {
    pub screen: Screen,
    pub return_to: Screen,
    pub vault: Option<Vault>,
    pub entries: Vec<Entry>,
    pub device_id: String,
    pub last_hlc: Hlc,
    pub gate: Gate,
    pub creating: bool,
    pub add: AddForm,
    pub edit_key: Option<String>,
    pub search: TextEdit,
    pub selected_key: Option<String>,
    pub menu_key: Option<String>,
    /// The card swiped left to show its delete button: which one and how far it sits open.
    pub swipe: Option<Swipe>,
    pub confirm_purge: Option<String>,
    pub confirm_remove_cred: bool,
    pub confirm_cloud_empty: bool,
    /// The destructive "clear local data" sheet in Settings.
    pub confirm_clear_data: bool,
    pub toast: Option<String>,
    pub toast_until: f64,
    pub undo_key: Option<String>,
    pub last_interaction: f64,
    pub now_sec: i64,
    /// Minutes of inactivity before locking; 0 means never lock automatically.
    pub auto_lock_min: u32,
    pub locale: usize,
    /// Appearance choice; `System` follows the OS.
    pub theme: ThemeChoice,
    /// True on iOS/Android, where the view runs edge-to-edge under the system status
    /// bar. A field rather than a bare `cfg!` so a desktop host can still exercise the
    /// mobile-only top inset in headless tests.
    pub mobile: bool,
    /// OS keystore; replaceable in headless tests.
    pub key_store: Arc<dyn crate::keystore::KeyStore>,
    /// Loaded settings; mutations are written back through `save_prefs`.
    pub prefs: crate::prefs::Prefs,
    /// Overridable in tests so UI interactions never touch the real config file.
    pub prefs_path: PathBuf,
    pub lang_open: bool,
    pub lock_open: bool,
    /// Where the Settings list stood when the page was left, in points. A scroll viewport's
    /// offset lives only as long as its node, so returning from a subpage (About, Trash,
    /// Cloud, Backup) has to put the list back from state instead of starting at the top.
    /// Arriving from another tab is a new visit and `go` clears it, so Settings opens at
    /// the top.
    pub settings_scroll: rune::Live<f32>,
    pub net: Net,
    /// Decoding an image picked or pasted on the add form off the UI thread: `Ok` is the QR
    /// payload, `Err` an i18n key shown in the form's notice. Taken in `poll`.
    pub add_image_latest: rune::Latest<Result<String, &'static str>>,
    pub transfer: Transfer,
    /// One live camera QR scan at a time; target decides how a hit is interpreted.
    pub scan: ScanSession,
    /// Real capture is enabled only by the live app's `on_ready`. Headless scenes and
    /// Runtime tests keep it false, so pressing a scan button never opens /dev/video*.
    pub camera_allowed: bool,
    /// Same switch for screen capture. The real app's `on_ready` turns it on; headless
    /// scenes and tests never reach for the desktop portal or a screenshot tool.
    pub screen_allowed: bool,
    /// The running window, installed by `on_ready`. The capture worker needs it to land the
    /// result on the UI thread and to minimize and restore the window for the second shot.
    pub window: Option<rune::AppHandle<State>>,
    pub vault_path: PathBuf,
    pub instance_lock: Option<std::fs::File>,
    pub confirm_uri: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

fn fixture_entries() -> Vec<Entry> {
    let names = [
        (
            "GitHub",
            "alex@example.com",
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
        ),
        (
            "AWS",
            "root@example.com",
            "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
        ),
        (
            "Gmail",
            "me@example.com",
            "MFRGGZDFMZTWQ2LKMFRGGZDFMZTWQ2LK",
        ),
    ];
    names
        .iter()
        .enumerate()
        .map(|(i, (issuer, name, secret))| Entry {
            key: totpvault_vault::v2::account_key(secret),
            rev: 1,
            hlc: Hlc {
                wall: 1_700_000_000_000,
                ctr: i as u32,
                dev: "fixture".into(),
            },
            base_hlc: None,
            state: EntryState::Active,
            deleted_at: 0,
            purged_at: 0,
            dirty: false,
            max_seen_hlc: None,
            force: false,
            plain: PlainRecord {
                name: (*name).into(),
                issuer: (*issuer).into(),
                secret: (*secret).into(),
                digits: 6,
                period: 30,
                algorithm: "SHA1".into(),
            },
        })
        .collect()
}

impl State {
    pub fn new() -> Self {
        let mut state = Self::new_at(crate::prefs::path());
        // First launch, or the data directory was cleared: open in the system language.
        // Fixtures build states through `new_at`, so headless scenes never depend on the
        // machine's locale; only the real app adopts it here.
        state.follow_system_locale();
        state
    }

    /// `new_at` exists for tests: headless scenes must never read the user's
    /// real preferences, and settings interactions must never write them.
    pub fn new_at(prefs_path: PathBuf) -> Self {
        let mut prefs = crate::prefs::load_from(&prefs_path).unwrap_or_default();
        let device_id = if prefs.device_id.is_empty() {
            let id = device_id();
            prefs.device_id = id.clone();
            id
        } else {
            prefs.device_id.clone()
        };
        crate::i18n::set_locale(prefs.locale);
        let mut s = Self {
            screen: Screen::Unlock,
            return_to: Screen::Codes,
            vault: None,
            entries: Vec::new(),
            device_id: device_id.clone(),
            last_hlc: Hlc {
                wall: 0,
                ctr: 0,
                dev: device_id,
            },
            gate: Gate {
                window_focused: true,
                ..Gate::default()
            },
            creating: false,
            add: AddForm::default(),
            edit_key: None,
            search: TextEdit::new(""),
            selected_key: None,
            menu_key: None,
            swipe: None,
            confirm_purge: None,
            confirm_remove_cred: false,
            confirm_cloud_empty: false,
            confirm_clear_data: false,
            toast: None,
            toast_until: 0.0,
            undo_key: None,
            last_interaction: 0.0,
            now_sec: now_ms() / 1000,
            auto_lock_min: prefs.auto_lock_min,
            locale: prefs.locale,
            theme: prefs.theme_override,
            mobile: cfg!(any(target_os = "android", target_os = "ios")),
            key_store: Arc::new(crate::keystore::OsKeyStore),
            prefs,
            prefs_path,
            lang_open: false,
            lock_open: false,
            settings_scroll: rune::Live::new(0.0),
            net: Net::default(),
            add_image_latest: rune::Latest::default(),
            transfer: Transfer::default(),
            scan: ScanSession::default(),
            camera_allowed: false,
            screen_allowed: false,
            window: None,
            vault_path: default_vault_path(),
            instance_lock: None,
            confirm_uri: None,
        };
        s.acquire_instance_lock();
        s.creating = !s.vault_path.exists();
        // A phone with biometric unlock always locks on leaving the foreground;
        // the stored preference is corrected before any frame can draw Settings.
        s.enforce_lock_policy();
        s
    }

    /// Headless fixture state: a plausible unlocked list with no real vault file.
    pub fn with_fixtures() -> Self {
        Self::with_fixtures_at(crate::prefs::path())
    }

    pub fn with_fixtures_at(path: PathBuf) -> Self {
        let mut s = Self::new_at(path);
        s.creating = false;
        s.screen = Screen::Codes;
        s.last_interaction = 0.0;
        s.entries = fixture_entries();
        // Fixtures are not a device: never let a scene claim the real key store.
        s.key_store = Arc::new(crate::keystore::MemoryKeyStore::default());
        // Deterministic gate answer for views; a scene that needs the gate flips it.
        s.gate.platform = PlatformGate::Absent;
        s
    }

    pub fn touch(&mut self, clock: f64) {
        self.last_interaction = clock;
    }

    pub fn show_toast(&mut self, message: impl Into<String>, clock: f64) {
        self.toast = Some(message.into());
        self.toast_until = clock + 4.0;
    }

    pub fn go(&mut self, screen: Screen) {
        // Leaving the camera screen must always release the device. open_scan sets up a
        // fresh session before calling go(Screen::Scan), so that path is exempt here.
        if screen != Screen::Scan && self.screen == Screen::Scan {
            self.stop_scan();
        }
        // A screen scan belongs to the add form; leaving the form drops a late result
        // instead of filling a page the user is no longer on.
        if screen != Screen::Add
            && self.screen == Screen::Add
            && matches!(self.scan.phase, ScanPhase::Capturing | ScanPhase::Retrying)
        {
            self.stop_scan();
        }
        if screen == Screen::ImportGoogle {
            // A previous preview holds raw seeds; never carry it into a fresh scan.
            self.reset_google_import();
        }
        if screen == Screen::ImportTransfer {
            self.reset_transfer_import();
        }
        if screen == Screen::Add {
            // A manual visit never inherits a scanned-import marker from an earlier one.
            self.add.scanned_secret = None;
        }
        if screen == Screen::Settings && self.screen != Screen::Settings {
            // Settings is a bottom-bar tab, so arriving from another page is a fresh
            // visit and the list starts at the top. A return from one of its subpages
            // goes through `back`, not `go`, and is the only path that keeps the
            // saved position.
            self.settings_scroll.set(0.0);
        }
        self.return_to = self.screen;
        self.screen = screen;
        self.menu_key = None;
        self.swipe = None;
        self.transfer.qr_drag = None;
        self.lang_open = false;
        self.lock_open = false;
    }

    /// Open the cloud screen and ask for one fresh round: the page renders device
    /// count and last-sync time from state, so without a round it would keep showing
    /// the numbers of the previous one. The usual 30 s gap still applies, so walking
    /// in and out of the screen is not a request loop.
    pub fn open_cloud(&mut self) {
        self.go(Screen::Cloud);
        if self.net.credentials.is_some() {
            self.net.unlock_sync = true;
        }
    }

    /// Enter the shared camera scan screen for one of the two QR workflows. Called from
    /// the add-account and Google-transfer entry points. The actual device is
    /// opened by `start_scan` from the UI handler, never inside `view`.
    pub fn open_scan(&mut self, target: ScanTarget) {
        self.stop_scan();
        self.scan = ScanSession::new(target);
        self.go(Screen::Scan);
        self.begin_scan();
    }

    pub fn back(&mut self) {
        if self.screen == Screen::Scan {
            self.stop_scan();
        }
        if self.screen == Screen::ImportGoogle {
            self.reset_google_import();
        }
        if self.screen == Screen::ImportTransfer {
            self.reset_transfer_import();
        }
        self.screen = match self.screen {
            Screen::Codes => Screen::Codes,
            Screen::Unlock => Screen::Unlock,
            // The settings subpages are pages of that tab, not of the code list: they are
            // only ever opened from Settings, so leaving one goes back there.
            Screen::Trash | Screen::Cloud | Screen::Backup | Screen::About => Screen::Settings,
            // The camera returns to whichever page opened it (the add form), so a transfer
            // code that arrives there lands on the right preview.
            Screen::Scan => self.return_to,
            // Settings itself is a bottom-bar tab; Escape (its only back path) lands home.
            Screen::Settings | Screen::Add | Screen::Edit => Screen::Codes,
            // An import preview can replace itself after a re-scan; it never backs into itself.
            Screen::ImportGoogle | Screen::ImportTransfer => match self.return_to {
                Screen::ImportGoogle | Screen::ImportTransfer => Screen::Codes,
                return_to => return_to,
            },
        };
        self.menu_key = None;
        self.swipe = None;
        self.transfer.qr_drag = None;
        self.confirm_purge = None;
        self.confirm_remove_cred = false;
        self.confirm_cloud_empty = false;
        self.confirm_clear_data = false;
        self.lang_open = false;
        self.lock_open = false;
    }

    /// Time-driven state: the one-second code countdown, toast expiry, auto-lock.
    /// A wake is requested only while something visible is actually ticking.
    pub fn tick(&mut self, clock: f64, tx: &mut rune::Tx) -> bool {
        let mut changed = false;
        let now = now_ms();
        if self.now_sec != now / 1000 {
            self.now_sec = now / 1000;
            changed = true;
        }
        if self.toast.is_some() {
            if clock >= self.toast_until {
                self.toast = None;
                self.undo_key = None;
                changed = true;
            } else {
                tx.wake_at(self.toast_until);
            }
        }
        if self.screen != Screen::Unlock && self.vault.is_some() {
            tx.wake_at(clock + 1.0);
            // Immediate locking is driven by the window leaving the screen, not by
            // the idle clock: a phone left open while the user reads a code must not
            // lock, but the same app in the background must lock at once.
            if !self.requires_immediate_lock() && self.auto_lock_min > 0 {
                let limit = self.auto_lock_min as f64 * 60.0;
                if clock - self.last_interaction >= limit {
                    self.lock_after_idle(clock);
                    changed = true;
                }
            }
            // After the lock check: a vault that just re-locked has nothing to sync into.
            if self.sync_after_unlock(clock) {
                changed = true;
            }
            // An edit-triggered round is not throttled like focus/unlock: the user just
            // changed the vault, so push it as soon as nothing else is in flight.
            if self.net.edit_sync && !self.net_busy() {
                self.net.edit_sync = false;
                self.request_sync(clock);
                changed = true;
            }
            // A round that died at the socket layer gets another try on a fresh
            // connection instead of waiting for the next unlock or focus. The delay grows
            // with each failure in the streak, so a real outage is not dialled every second.
            if self.net.sync_retry_at > 0.0
                && clock >= self.net.sync_retry_at
                && self.sync_allowed()
            {
                self.net.sync_retry_at = 0.0;
                self.request_round(clock);
                changed = true;
            }
        }
        // A running network job publishes its stage through atomics; the hourly-ish tick
        // above already redraws once a second, so this costs one load and no extra frames.
        if let Some(progress) = &self.net.net_progress {
            let step = progress.step();
            if step != self.net.net_step {
                self.net.net_step = step;
                changed = true;
            }
        }
        changed
    }

    /// `vault.dat.lock` is held for the process lifetime; a second instance sees a busy lock
    /// and refuses to touch the vault rather than racing it on disk.
    pub fn acquire_instance_lock(&mut self) {
        let path = self.vault_path.with_extension("dat.lock");
        // First launch on a fresh install: the vault directory itself may not exist yet.
        if let Some(dir) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                crate::diag::error("instance-lock", &format!("mkdir: {e}"));
            }
        }
        match std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
        {
            Ok(f) => match f.try_lock() {
                Ok(()) => {
                    self.instance_lock = Some(f);
                    return;
                }
                Err(e) => crate::diag::error("instance-lock", &format!("lock: {e}")),
            },
            Err(e) => crate::diag::error("instance-lock", &format!("open: {e}")),
        }
        self.gate.auth_error = Some("gate.instance_busy");
    }

    pub fn copy_uri_for(&self, key: &str, tx: &mut rune::Tx) {
        if let Some(e) = self.entries.iter().find(|e| e.key == key) {
            if let Ok(a) = e.plain.account() {
                if let Ok(uri) = totpvault_totp::provisioning_uri(&a) {
                    tx.copy_secret(uri, std::time::Duration::from_secs(15));
                }
            }
        }
    }
}
