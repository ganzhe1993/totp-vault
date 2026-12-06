//! Pure-ish application state. No Rune element construction here; handlers and `poll`
//! mutate this, `view` only reads it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rune::TextEdit;
use totpvault_sync::{Hlc, HlcClock, Row};
use totpvault_vault::v2::{PlainRecord, Record, Vault};
use zeroize::Zeroizing;

pub const PHONE_W: f32 = 390.0;
pub const PHONE_H: f32 = 844.0;
/// The in-app titlebar band Rune draws instead of the native one. The phone content below
/// still opens at 390×844, so the window starts `PHONE_H + TITLEBAR_H` tall; its height is
/// then up to the user.
pub const TITLEBAR_H: f32 = 40.0;
/// The desktop window keeps the phone's 390 pt width; only its height is user-resizable.
/// This is the floor, titlebar band included, so the header/footer and a scrollable body
/// still fit.
pub const WINDOW_H_MIN: f32 = 480.0;
/// A finite height is required because winit takes one (width, height) maximum pair.
/// 10000 pt is past any display, so it reads as "no height limit".
pub const WINDOW_H_MAX: f32 = 10_000.0;
pub const TRASH_TTL_MS: i64 = 90 * 24 * 3600 * 1000;
/// A round that finished this recently is still fresh enough: auto-lock then an immediate
/// unlock must not dial Cloudflare again.
pub const UNLOCK_SYNC_GAP_MS: i64 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Unlock,
    Codes,
    Add,
    Edit,
    Settings,
    Trash,
    Cloud,
    Backup,
    ImportGoogle,
    ImportTransfer,
    /// Shared live-camera QR screen (add account / app transfer / Google transfer).
    Scan,
    About,
}

impl Screen {
    /// Whether the screen is a page with its own back button. Home (`Codes`) and the
    /// unlock/create gate have none, and Settings is a tab reached from the bottom bar, so
    /// none of them listens for the back swipe. Keep this in step with the `true` the
    /// screen's header passes for `back`.
    pub fn has_back(self) -> bool {
        matches!(
            self,
            Screen::Add
                | Screen::Edit
                | Screen::Trash
                | Screen::Cloud
                | Screen::Backup
                | Screen::ImportGoogle
                | Screen::ImportTransfer
                | Screen::Scan
                | Screen::About
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncState {
    Idle,
    Pending(usize),
    Running,
    Blocked,
    Conflict(usize),
}

/// Which action asked for the platform gate's system prompt (Windows Hello, Touch ID).
/// The prompt runs on a worker, so the verdict lands later in `poll`; this tag makes only
/// the action that started it consume the answer. One prompt at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateJob {
    /// Open the vault on the unlock screen.
    Unlock,
    /// First binding during gate setup.
    Setup,
    /// Replace a PIN gate with the platform gate from the change-PIN sheet.
    Switch,
}

/// What a QR scan is for. The scan screen is shared by both entry points; the target
/// decides how a decoded payload is interpreted once it lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanTarget {
    /// A single `otpauth://` URI — or a Google Authenticator migration payload, which the
    /// add form routes to its own preview — from the add-account flow.
    AddAccount,
    /// An `otpauth-migration://` payload from Google Authenticator.
    GoogleTransfer,
    /// A plaintext `totpvault-transfer://` payload from another installation of this app.
    VaultTransfer,
}

/// Lifecycle of one QR scan (camera or screen). `Idle` means no capture thread is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanPhase {
    /// No scan session yet (or it has been stopped).
    Idle,
    /// Capture thread is starting / waiting for the first frame.
    Starting,
    /// Previewing live frames, waiting for a code.
    Live,
    /// A code was recognised; the screen is about to hand it off.
    Found,
    /// The first automatic screen shot is running (desktop only), with the window visible.
    Capturing,
    /// The first shot found no code, so the window is being minimized for a second shot that
    /// can see what it was covering.
    Retrying,
    /// Camera could not be used; the scan screen shows this reason.
    Error(&'static str),
}

/// State for one QR scan session. `Pixels` is shared with the capture thread: `Pixels::set`
/// may be called off-thread and wakes only the windows showing it. The decode result travels
/// through `Latest`, so it lands in `poll` on the UI thread — never mutating state off-thread.
pub struct ScanSession {
    pub target: ScanTarget,
    pub phase: ScanPhase,
    /// Live camera preview, updated by the capture thread.
    pub preview: rune::Pixels,
    /// Decode result from the capture thread (Ok = QR text). Shared by Arc because
    /// `Latest` itself is not Clone; both the capture thread and `poll` hold a handle.
    pub latest: std::sync::Arc<rune::Latest<Result<String, crate::camera::Error>>>,
    /// Set true to stop the capture loop; the thread checks it each frame.
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Set by the capture thread after the first frame, so `poll` can flip Starting→Live.
    pub started: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Cancels a full-screen capture when the user leaves, locks or closes the window, so a
    /// shot finishing late never re-opens an app that is already going away.
    pub screen_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Default for ScanSession {
    fn default() -> Self {
        Self::new(ScanTarget::AddAccount)
    }
}

impl ScanSession {
    pub fn new(target: ScanTarget) -> Self {
        Self {
            target,
            phase: ScanPhase::Idle,
            preview: rune::Pixels::new(),
            latest: std::sync::Arc::new(rune::Latest::default()),
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            started: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            screen_cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    pub account_id: String,
    pub database_id: String,
    pub database_name: String,
}

/// One Google Authenticator migration QR, parsed but not yet written into the vault.
/// The user must confirm before any seed becomes an account; `batch_*` tells them which
/// symbol out of a multi-QR export they are looking at.
#[derive(Clone, Debug, Default)]
pub struct GoogleImport {
    pub accounts: Vec<totpvault_totp::Account>,
    pub skipped_hotp: usize,
    pub skipped_unsupported: usize,
    pub skipped_invalid: usize,
    pub skipped_duplicate: usize,
    pub batch_index: usize,
    pub batch_size: usize,
    pub error: Option<&'static str>,
}

impl GoogleImport {
    pub fn skipped(&self) -> usize {
        self.skipped_hotp + self.skipped_unsupported + self.skipped_invalid + self.skipped_duplicate
    }
}

/// One plaintext `totpvault-transfer://` QR from another installation of this app.
/// It carries complete `PlainRecord`s (period and algorithm included), so no field is guessed.
#[derive(Clone, Debug, Default)]
pub struct TransferImport {
    pub accounts: Vec<PlainRecord>,
    pub batch_index: usize,
    pub batch_size: usize,
    pub skipped_duplicate: usize,
    pub error: Option<&'static str>,
}

/// Outbound Google transfer. The URIs carry raw secrets, so they are cleared as soon as
/// the screen is left or the vault locks, exactly like the inbound preview.
#[derive(Clone, Debug, Default)]
pub struct GoogleExport {
    pub batches: Vec<totpvault_totp::MigrationBatch>,
    pub index: usize,
    pub qr: Option<rune::Pixels>,
    pub qr_side: f32,
    pub exported: usize,
    pub skipped_period: usize,
    pub skipped_invalid: usize,
    pub error: Option<&'static str>,
}

impl GoogleExport {
    pub fn skipped(&self) -> usize {
        self.skipped_period + self.skipped_invalid
    }
}

/// The three lifecycle states the UI and the sync core agree on. The integer values
/// are the on-disk/wire representation, so never renumber them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryState {
    Active,
    Trashed,
    Purged,
}

impl EntryState {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Active),
            1 => Some(Self::Trashed),
            2 => Some(Self::Purged),
            _ => None,
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Active => 0,
            Self::Trashed => 1,
            Self::Purged => 2,
        }
    }

    pub fn is_active(self) -> bool {
        self == Self::Active
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub key: String,
    pub rev: u32,
    pub hlc: Hlc,
    pub base_hlc: Option<Hlc>,
    pub state: EntryState,
    pub deleted_at: i64,
    pub purged_at: i64,
    pub dirty: bool,
    pub max_seen_hlc: Option<Hlc>,
    /// A deliberate user re-add. It may beat an older purge even on a device that
    /// never saw that purge; cleared once the cloud accepts the row.
    pub force: bool,
    pub plain: PlainRecord,
}

impl Entry {
    pub fn from_record(v: &Vault, r: &Record) -> Option<Self> {
        let state = EntryState::from_u8(r.state)?;
        let deleted_at = match state {
            EntryState::Active => 0,
            _ if r.deleted_at > 0 => r.deleted_at,
            _ => r.hlc.0,
        };
        let purged_at = match state {
            EntryState::Purged if r.purged_at > 0 => r.purged_at,
            EntryState::Purged => deleted_at.max(r.hlc.0),
            _ => 0,
        };
        let plain = match state {
            EntryState::Active if r.ct.is_empty() => return None,
            EntryState::Active => v.decrypt(r).ok()?,
            EntryState::Trashed => trash_display(v, r),
            EntryState::Purged => PlainRecord::default(),
        };
        Some(Self {
            key: r.key.clone(),
            rev: r.rev,
            hlc: hlc_from(r.hlc.clone()),
            base_hlc: r.base_hlc.clone().map(hlc_from),
            state,
            deleted_at,
            purged_at,
            // The record's own `dirty` flag is the outbox marker and is read by the
            // sync round; here it only means "already on disk", so the entry is clean.
            dirty: false,
            max_seen_hlc: r.max_seen_hlc.clone().map(hlc_from),
            force: r.force,
            plain,
        })
    }

    pub fn to_row(&self) -> Row {
        Row {
            key: self.key.clone(),
            rev: self.rev,
            hlc: self.hlc.clone(),
            base_hlc: self.base_hlc.clone(),
            deleted_at: self.deleted_at,
            state: self.state.as_u8(),
            purged_at: self.purged_at,
            nonce: String::new(),
            ct: String::new(),
            dirty: self.dirty,
            max_seen_hlc: self.max_seen_hlc.clone(),
            force: self.force,
        }
    }

    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }

    pub fn is_trashed(&self) -> bool {
        self.state == EntryState::Trashed
    }

    pub fn is_purged(&self) -> bool {
        self.state == EntryState::Purged
    }

    /// Only a trashed entry with a live window can come back. Purged entries are never
    /// listed, so they cannot be restored.
    pub fn days_left(&self, now_ms: i64) -> i64 {
        if self.state != EntryState::Trashed || self.deleted_at <= 0 {
            return 0;
        }
        let used = now_ms.saturating_sub(self.deleted_at).max(0);
        (TRASH_TTL_MS - used).max(0) / 86_400_000
    }

    pub fn can_restore(&self, now_ms: i64) -> bool {
        self.state == EntryState::Trashed && self.days_left(now_ms) > 0
    }
}

/// Decrypt the payload a tombstone retains for its restore window.
fn retained_payload(vault: &Vault, record: &Record) -> Option<PlainRecord> {
    if record.ct.is_empty() {
        return None;
    }
    vault.decrypt(record).ok()
}

/// The fields the trash shows for a deleted account: its name and issuer, read from
/// the payload the tombstone keeps. The secret is dropped, so a deleted account does
/// not stay decrypted in memory; restoring re-reads the payload from the vault.
pub(crate) fn trash_display(vault: &Vault, record: &Record) -> PlainRecord {
    match retained_payload(vault, record) {
        Some(plain) => PlainRecord {
            name: plain.name,
            issuer: plain.issuer,
            ..PlainRecord::default()
        },
        None => PlainRecord::default(),
    }
}

fn hlc_from(t: totpvault_vault::v2::Hlc) -> Hlc {
    Hlc {
        wall: t.0,
        ctr: t.1,
        dev: t.2,
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Notice key for a failed image decode. Only the size refusal has its own wording; every
/// other failure means the image held no readable code.
fn image_error_key(err: totpvault_qrimg::Error) -> &'static str {
    match err {
        totpvault_qrimg::Error::TooBig => "add.image_too_big",
        _ => "scan.invalid",
    }
}

/// Notice key for a failed screen-capture decode. A screen with no symbol is its own message;
/// every other failure means the shot could not be read as an image at all.
fn screen_image_error_key(err: totpvault_qrimg::Error) -> &'static str {
    match err {
        totpvault_qrimg::Error::NotFound
        | totpvault_qrimg::Error::DecodeFailed
        | totpvault_qrimg::Error::NoText => "scan.screen_missing",
        _ => "scan.screen_failed",
    }
}

#[derive(Clone, Debug)]
pub struct AddForm {
    pub name: TextEdit,
    pub issuer: TextEdit,
    pub secret: TextEdit,
    pub digits: u32,
    pub period: i64,
    pub algorithm: usize,
    pub error: Option<&'static str>,
    /// The secret exactly as a scanned QR filled it. A save whose secret still matches
    /// is an import: a duplicate overwrites the existing account instead of asking the
    /// user to resolve it. A manually typed duplicate keeps the duplicate notice.
    pub scanned_secret: Option<String>,
}

impl Default for AddForm {
    fn default() -> Self {
        Self {
            name: TextEdit::new(""),
            issuer: TextEdit::new(""),
            secret: TextEdit::new(""),
            digits: 6,
            period: 30,
            algorithm: 0,
            error: None,
            scanned_secret: None,
        }
    }
}

impl AddForm {
    pub fn to_plain(&self) -> PlainRecord {
        PlainRecord {
            name: self.name.text.clone(),
            issuer: self.issuer.text.clone(),
            secret: self.secret.text.clone(),
            digits: self.digits,
            period: self.period,
            algorithm: ["SHA1", "SHA256", "SHA512"][self.algorithm.min(2)].into(),
        }
    }

    pub fn fill(&mut self, p: &PlainRecord) {
        self.name = TextEdit::new(&p.name);
        self.issuer = TextEdit::new(&p.issuer);
        self.secret = TextEdit::new(&p.secret);
        self.digits = if p.digits == 8 { 8 } else { 6 };
        self.period = if p.period > 0 { p.period } else { 30 };
        self.algorithm = match p.algorithm.as_str() {
            "SHA256" => 1,
            "SHA512" => 2,
            _ => 0,
        };
        self.error = None;
    }

    /// The first field takes either a raw Base32 key or a full `otpauth://` URI. A valid
    /// URI unpacks into the individual fields as soon as it is pasted, so the form shows
    /// what will actually be saved; a half-typed URI is left alone until it parses.
    pub fn absorb_uri(&mut self) {
        let text = self.secret.text.trim();
        if !text.starts_with("otpauth://") {
            return;
        }
        let Ok(account) = totpvault_totp::parse_uri(text) else {
            return;
        };
        let plain = PlainRecord::from_account(&account);
        self.fill(&plain);
        self.scanned_secret = Some(plain.secret.clone());
    }
}

/// A codes card swiped left: the edit and delete buttons behind it are revealed by `at` points.
/// One card at a time, so this holds the open one and the offset the drag is heading to.
#[derive(Clone, Debug, PartialEq)]
pub struct Swipe {
    pub key: String,
    /// 0 when closed, negative while open, clamped to the revealed buttons' width.
    pub at: f32,
}

impl Swipe {
    /// One revealed action button's width.
    pub const BUTTON: f32 = 84.0;

    /// How far a card slides to sit fully open: the width of both revealed buttons.
    pub const REVEAL: f32 = Self::BUTTON * 2.0;

    pub fn is_open(&self) -> bool {
        self.at < -Self::REVEAL * 0.5
    }
}

/// A QR symbol a finger or mouse is dragging sideways: which element and how far the
/// pointer has moved it. The symbol follows the pointer so the gesture reads as a page
/// turn; release pages one frame, or returns to the centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QrDrag {
    /// Element key of the dragged symbol: backup/qr or backup/google-qr.
    pub key: &'static str,
    /// Horizontal travel from the press, in points; 0 when centred.
    pub dx: f32,
}

pub struct State {
    pub screen: Screen,
    pub return_to: Screen,
    pub vault: Option<Vault>,
    pub entries: Vec<Entry>,
    pub device_id: String,
    pub last_hlc: Hlc,
    /// PIN typed at the gate (or the new PIN in the settings sheet).
    pub gate_pin: TextEdit,
    /// Confirmation of the new PIN during setup/change.
    pub gate_confirm: TextEdit,
    /// The PIN in use right now, typed in the change-PIN sheet before a new one
    /// is accepted. Changing the gate never relies on the session alone.
    pub gate_current: TextEdit,
    pub auth_error: Option<&'static str>,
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
    pub theme_override: u8, // 0 system, 1 light, 2 dark
    /// True on iOS/Android, where the view runs edge-to-edge under the system status
    /// bar. A field rather than a bare `cfg!` so a desktop host can still exercise the
    /// mobile-only top inset in headless tests.
    pub mobile: bool,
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
    /// Device gate configuration. `None` means first run: the app asks to bind a
    /// biometric or a PIN before it will open a vault.
    pub gate_config: Option<crate::gate::GateConfig>,
    pub gate_path: PathBuf,
    /// The action waiting on the platform prompt, or `None` when no prompt is up.
    pub gate_job: Option<GateJob>,
    /// Verdict of the running platform prompt. The prompt itself runs on a `Latest` worker
    /// (the UI thread must never block in the OS API); `poll` takes the answer here.
    pub gate_verdict: rune::Latest<bool>,
    /// Whether the platform gate is enrolled. `None` until the startup probe lands, so
    /// views never call the (platform, potentially async) availability check themselves.
    pub platform_gate: Option<bool>,
    /// Pending availability probe; taken in `poll`.
    pub gate_probe: rune::Latest<bool>,
    /// Native window handle for the system prompt's owner (Windows Hello). Captured in
    /// `on_ready` from the live window; `None` on every other target.
    pub gate_parent: Option<isize>,
    /// PIN was proved on this device and the user asked not to retype it. The
    /// marker lives in the OS keystore (keystore::REMEMBER_SLOT); this flag only
    /// mirrors the preference so the unlock screen can draw its checked box.
    pub remember_pin: bool,
    /// True only when the OS keystore really holds the marker, not just the
    /// preference. Refreshed on `on_ready` and after a proved PIN, so the unlock
    /// screen never claims "remembered" while the marker is gone (OS store reset,
    /// a box ticked without a successful unlock, a failed write).
    pub remember_ready: bool,
    /// OS keystore; replaceable in headless tests.
    pub key_store: Arc<dyn crate::keystore::KeyStore>,
    /// Settings sheet for changing the PIN.
    pub set_pin_open: bool,
    /// Loaded settings; mutations are written back through `save_prefs`.
    pub prefs: crate::prefs::Prefs,
    /// Overridable in tests so UI interactions never touch the real config file.
    pub prefs_path: PathBuf,
    pub lang_open: bool,
    pub lock_open: bool,
    /// Where the Settings list stood when the page was left, in points. A scroll viewport's
    /// offset lives only as long as its node, so returning from a subpage (About, Trash,
    /// Cloud, Backup) has to put the list back from state instead of starting at the top.
    pub settings_scroll: rune::Live<f32>,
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
    /// Human-readable cause of the last failure, also written to the diagnostic log.
    pub error_detail: Option<String>,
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
    /// Decoding an image picked or pasted on the add form off the UI thread: `Ok` is the QR
    /// payload, `Err` an i18n key shown in the form's notice. Taken in `poll`.
    pub add_image_latest: rune::Latest<Result<String, &'static str>>,
    /// Plaintext `totpvault-transfer://` QR strings: one symbol per batch, no key.
    pub transfer_qr_frames: Vec<String>,
    pub transfer_qr_index: usize,
    pub transfer_qr: Option<rune::Pixels>,
    /// Native pixel side of the current symbol, so the element is drawn 1:1 and a
    /// screenshot captures exact modules instead of a resampled symbol.
    pub transfer_qr_side: f32,
    /// Counts for the generated same-app transfer, shown under the symbol.
    pub transfer_exported: usize,
    pub transfer_skipped: usize,
    /// Parsed app transfer QR awaiting confirmation.
    pub transfer_import: TransferImport,
    /// Parsed Google Authenticator migration QR awaiting confirmation.
    pub google_import: GoogleImport,
    /// Outbound Google-compatible transfer codes and their rendered QR symbols.
    pub google_export: GoogleExport,
    /// The QR symbol being dragged sideways, if any. One pointer, so at most one.
    pub qr_drag: Option<QrDrag>,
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
        // The gate file lives beside the prefs it belongs to. Deriving it from
        // `prefs_path` (instead of the global config dir) keeps tests and fixtures
        // from ever touching the real device gate.
        let gate_path = crate::gate::path_in(&prefs_path);
        let gate_config = crate::gate::load_at(&gate_path);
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
            gate_pin: TextEdit::new(""),
            gate_confirm: TextEdit::new(""),
            gate_current: TextEdit::new(""),
            auth_error: None,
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
            theme_override: prefs.theme_override,
            mobile: cfg!(any(target_os = "android", target_os = "ios")),
            auto_unlock_pending: false,
            window_focused: true,
            remember_pin: prefs.remember_pin,
            remember_ready: false,
            gate_config,
            gate_path,
            gate_job: None,
            gate_verdict: rune::Latest::default(),
            platform_gate: None,
            gate_probe: rune::Latest::default(),
            gate_parent: None,
            key_store: Arc::new(crate::keystore::OsKeyStore),
            set_pin_open: false,
            prefs,
            prefs_path,
            lang_open: false,
            lock_open: false,
            settings_scroll: rune::Live::new(0.0),
            sync: SyncState::Idle,
            unlock_sync: false,
            edit_sync: false,
            sync_error: None,
            sync_message: None,
            error_detail: None,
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
            add_image_latest: rune::Latest::default(),
            transfer_qr_frames: Vec::new(),
            transfer_qr_index: 0,
            transfer_qr: None,
            transfer_qr_side: 0.0,
            transfer_exported: 0,
            transfer_skipped: 0,
            transfer_import: TransferImport::default(),
            google_import: GoogleImport::default(),
            google_export: GoogleExport::default(),
            qr_drag: None,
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
        s
    }

    /// Persist settings after a user change. Failure is visible in the UI and
    /// the log rather than silently losing the change on the next launch.
    pub fn save_prefs(&mut self) {
        if let Err(e) = crate::prefs::save_to(&self.prefs_path, &self.prefs) {
            crate::diag::error("prefs/save", &e);
            self.error_detail = Some(e);
        }
    }

    pub fn set_auto_lock_min(&mut self, minutes: u32, clock: f64) {
        // Biometric unlock on a phone has one permitted policy. Refuse the picker's
        // value instead of trusting that the control was not drawn.
        let minutes = if self.requires_immediate_lock() {
            crate::prefs::AUTO_LOCK_IMMEDIATE
        } else {
            minutes
        };
        self.auto_lock_min = minutes;
        self.prefs.auto_lock_min = minutes;
        // Changing the timeout restarts the idle window; don't lock the user out
        // immediately after they pick a shorter interval.
        self.touch(clock);
        self.save_prefs();
    }

    /// True when this device must lock the moment the app leaves the foreground.
    /// A mobile biometric gate is the only such case: it is the platform the user
    /// can pick up and hand over, so an idle timer is not enough.
    pub fn requires_immediate_lock(&self) -> bool {
        self.mobile && self.gate_kind() == crate::gate::GateKind::Biometric
    }

    /// Store the forced policy without writing a file. Called while a state is
    /// constructed (scenes and tests may use a path they do not own) and after a
    /// biometric gate is bound; the real app persists it in `on_ready`.
    fn enforce_lock_policy(&mut self) {
        if self.requires_immediate_lock() {
            self.auto_lock_min = crate::prefs::AUTO_LOCK_IMMEDIATE;
            self.prefs.auto_lock_min = crate::prefs::AUTO_LOCK_IMMEDIATE;
            // The row is about to disappear; do not leave an open picker behind it.
            self.lock_open = false;
        } else if self.auto_lock_min == crate::prefs::AUTO_LOCK_IMMEDIATE {
            // A gate that is no longer biometric has a normal picker again;
            // never leave it showing a value that is not in the list.
            self.auto_lock_min = crate::prefs::DEFAULT_AUTO_LOCK_MIN;
            self.prefs.auto_lock_min = crate::prefs::DEFAULT_AUTO_LOCK_MIN;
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
        self.auto_unlock_pending = true;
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
        if !self.auto_unlock_pending {
            return false;
        }
        self.auto_unlock_pending = false;
        self.try_gate_unlock()
    }

    /// Lock after the idle timer expired. Unlike a manual lock, the unlock page is
    /// the result of the app sitting idle, so a biometric gate raises the OS prompt
    /// without a tap, like the OS lock screen. Only while the window has focus: a
    /// prompt owned by an inactive window would pull the user out of another app,
    /// so that case is armed for the next focus gain instead.
    fn lock_after_idle(&mut self, clock: f64) {
        self.lock();
        self.last_interaction = clock;
        if self.gate_kind() != crate::gate::GateKind::Biometric {
            return;
        }
        if self.window_focused {
            self.try_gate_unlock();
        } else {
            self.auto_unlock_pending = true;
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
        self.theme_override = (self.theme_override + 1) % 3;
        self.prefs.theme_override = self.theme_override;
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

    /// True while the gate screen must ask the user to bind a biometric or PIN
    /// before any vault can be opened on this device.
    pub fn needs_gate_setup(&self) -> bool {
        self.gate_config.is_none()
    }

    pub fn gate_kind(&self) -> crate::gate::GateKind {
        self.gate_config
            .as_ref()
            .map(|c| c.kind)
            .unwrap_or_else(|| {
                // Before the probe lands, and whenever Hello/sensors are absent, the PIN is
                // the only gate. Nothing here may call the platform synchronously: this runs
                // inside `view`.
                if self.platform_gate_available() {
                    crate::gate::GateKind::Biometric
                } else {
                    crate::gate::GateKind::Pin
                }
            })
    }

    /// True only after the startup probe confirmed an enrolled platform gate. Views read
    /// this cached answer instead of asking the platform during a paint.
    pub fn platform_gate_available(&self) -> bool {
        self.platform_gate == Some(true)
    }

    /// Ask a worker whether this device has an enrolled platform gate. Called from
    /// `on_ready` (and when the change-PIN sheet opens, so a Hello enrollment made while
    /// the app runs is noticed); the answer lands through `poll`.
    pub fn start_gate_probe(&mut self) {
        self.gate_probe
            .request((), |()| crate::gate::platform_available());
    }

    /// Land the availability probe. Returns true only when the answer changed.
    pub fn take_gate_probe(&mut self) -> bool {
        let Some(available) = self.gate_probe.take() else {
            return false;
        };
        if self.platform_gate == Some(available) {
            return false;
        }
        self.platform_gate = Some(available);
        true
    }

    /// Start the OS prompt for `job` on a worker. Returns false when a prompt is already
    /// up (a double click must not raise two sheets) or the executable is headless.
    fn start_gate_prompt(&mut self, job: GateJob) -> bool {
        if self.gate_job.is_some() {
            return false;
        }
        self.gate_job = Some(job);
        self.auth_error = None;
        let parent = self.gate_parent;
        self.gate_verdict
            .request(parent, move |parent| crate::gate::platform_verify(parent));
        true
    }

    /// Drop a running prompt. The worker may finish later; `Latest` then discards its
    /// answer, so a lock can never be undone by a verification started before it.
    fn cancel_gate_prompt(&mut self) {
        self.gate_job = None;
        self.gate_verdict.cancel();
    }

    /// Land the platform prompt's verdict and finish the action that asked for it. Called
    /// from `poll` only, on the UI thread, after the OS answered. Every branch is explicit:
    /// a biometric configuration can never fall through to the PIN verifier.
    pub fn take_gate_verdict(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(verified) = self.gate_verdict.take() else {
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
    pub(crate) fn finish_gate_job(&mut self, verified: bool, clock: f64) -> bool {
        let Some(job) = self.gate_job.take() else {
            return false;
        };
        match job {
            GateJob::Unlock => {
                if verified {
                    let _ = self.unlock_from_keystore();
                } else {
                    self.auth_error = Some(crate::gate::FAILED_BIOMETRIC);
                    crate::diag::warn("gate/verify", crate::gate::FAILED_BIOMETRIC);
                }
            }
            GateJob::Setup => {
                if verified {
                    match crate::gate::bind_biometric_at(&self.gate_path) {
                        Ok(config) => {
                            self.gate_config = Some(config);
                            self.auth_error = None;
                            self.enforce_lock_policy();
                            self.save_prefs();
                            // The binding is what allows first run to create the vault; a
                            // later re-bind (config missing, vault present) does not.
                            if self.creating {
                                let _ = self.create_vault();
                            }
                        }
                        Err(e) => self.auth_error = Some(e),
                    }
                } else {
                    self.auth_error = Some(crate::gate::FAILED_BIOMETRIC);
                }
            }
            GateJob::Switch => {
                if verified {
                    match crate::gate::bind_biometric_at(&self.gate_path) {
                        Ok(config) => {
                            self.gate_config = Some(config);
                            self.auth_error = None;
                            // The marker proved only the old PIN; the new gate has no PIN.
                            self.forget_remembered_pin();
                            self.enforce_lock_policy();
                            self.save_prefs();
                            self.show_toast(crate::i18n::t(crate::gate::CHANGED_BIOMETRIC), clock);
                            self.close_pin_sheet();
                        }
                        Err(e) => self.auth_error = Some(e),
                    }
                } else {
                    self.auth_error = Some(crate::gate::FAILED_BIOMETRIC);
                }
            }
        }
        true
    }

    /// Bind the PIN during first run. The vault is not created until this succeeds.
    pub fn setup_pin(&mut self) -> bool {
        match crate::gate::configure_pin_at(
            &self.gate_path,
            &self.gate_pin.text,
            &self.gate_confirm.text,
        ) {
            Ok(config) => {
                self.gate_config = Some(config);
                self.auth_error = None;
                self.gate_pin = TextEdit::new("");
                self.gate_confirm = TextEdit::new("");
                // A marker written under an older PIN must never open the new gate.
                self.forget_remembered_pin();
                true
            }
            Err(e) => {
                self.auth_error = Some(e);
                false
            }
        }
    }

    /// Switch an existing PIN gate to the platform gate after this device has one
    /// available. The OS must prove the user first; the config is replaced and the PIN
    /// remember marker dropped only when the verdict lands in `take_gate_verdict`.
    pub fn upgrade_gate_to_biometric(&mut self) -> bool {
        if self.gate_kind() != crate::gate::GateKind::Pin || !self.platform_gate_available() {
            self.auth_error = Some(crate::gate::FAILED_BIOMETRIC);
            return false;
        }
        self.start_gate_prompt(GateJob::Switch)
    }

    /// Bind the platform gate during first run, with no PIN fallback afterwards. The prompt
    /// is the OS's; the config is written when the verdict lands in `take_gate_verdict`.
    pub fn setup_biometric(&mut self) -> bool {
        self.start_gate_prompt(GateJob::Setup)
    }

    /// Open the change-PIN sheet with three empty fields. Starting from empty is
    /// what makes the typed PIN exactly the saved one: a leftover value would be
    /// appended to rather than replaced, and the change would fail by length.
    pub fn open_pin_sheet(&mut self) {
        self.gate_current = TextEdit::new("");
        self.gate_pin = TextEdit::new("");
        self.gate_confirm = TextEdit::new("");
        self.auth_error = None;
        self.set_pin_open = true;
        // Enrollment can change while the app runs; the switch row must not stay hidden
        // (or offered) from a stale startup answer. The probe is off-thread either way.
        self.start_gate_probe();
    }

    pub fn close_pin_sheet(&mut self) {
        self.set_pin_open = false;
        self.gate_current = TextEdit::new("");
        self.gate_pin = TextEdit::new("");
        self.gate_confirm = TextEdit::new("");
        self.auth_error = None;
    }

    /// Change the PIN from Settings. The current PIN must be proved before a new
    /// one is written, and the new PIN is checked for length and confirmation.
    pub fn change_pin(&mut self) -> bool {
        if !self.set_pin_open {
            return false;
        }
        let Some(config) = self.gate_config.clone() else {
            self.auth_error = Some("gate.setup_required");
            return false;
        };
        if config.kind != crate::gate::GateKind::Pin {
            // A biometric device has no PIN to change, and writing one would
            // silently downgrade the gate the user chose.
            self.auth_error = Some("gate.biometric_note");
            return false;
        }
        if crate::gate::verify_pin(&config, &self.gate_current.text).is_err() {
            self.auth_error = Some("gate.pin_error");
            return false;
        }
        match crate::gate::configure_pin_at(
            &self.gate_path,
            &self.gate_pin.text,
            &self.gate_confirm.text,
        ) {
            Ok(config) => {
                self.gate_config = Some(config);
                // The new PIN must be proved once before the device may skip it.
                self.forget_remembered_pin();
                self.close_pin_sheet();
                true
            }
            Err(e) => {
                self.auth_error = Some(e);
                false
            }
        }
    }

    /// Tick or untick "remember PIN" on the unlock screen. Ticking only records the
    /// preference: the keystore marker is written after the next PIN is proved, so a
    /// typo can never become the remembered secret. Unticking drops the marker now.
    pub fn set_remember_pin(&mut self, on: bool) {
        if self.remember_pin == on && self.prefs.remember_pin == on {
            return;
        }
        self.remember_pin = on;
        self.prefs.remember_pin = on;
        self.save_prefs();
        if !on {
            self.clear_remember_token();
        }
        self.auth_error = None;
    }

    /// Forget the device marker and the preference. A PIN change calls this because a
    /// marker proves only the PIN that was in force when it was written.
    fn forget_remembered_pin(&mut self) {
        if self.remember_pin || self.prefs.remember_pin {
            self.remember_pin = false;
            self.prefs.remember_pin = false;
            self.save_prefs();
        }
        self.clear_remember_token();
    }

    fn clear_remember_token(&mut self) {
        self.remember_ready = false;
        if let Err(e) = self.key_store.clear_slot(crate::keystore::REMEMBER_SLOT) {
            crate::diag::warn("gate/remember", &e);
        }
    }

    /// Re-read whether the platform store holds the remember marker. Called from
    /// `on_ready` (headless scenes and tests set the flag directly) so the unlock
    /// screen only offers the one-press path when the marker is really there.
    pub fn refresh_remember_ready(&mut self) {
        self.remember_ready = self.remember_pin
            && self.gate_kind() == crate::gate::GateKind::Pin
            && matches!(
                self.key_store.load_slot(crate::keystore::REMEMBER_SLOT),
                Ok(Some(_))
            );
    }

    /// Verify the device gate, then release the data key from the OS keystore.
    /// Both steps must succeed; there is deliberately no password path left.
    pub fn unlock_with_gate(&mut self) -> bool {
        let Some(config) = self.gate_config.clone() else {
            self.auth_error = Some("gate.setup_required");
            return false;
        };
        if config.kind == crate::gate::GateKind::Biometric {
            // The OS owns this prompt and it runs off the UI thread. The vault opens when
            // the verdict lands in `poll`, never here, so the window keeps painting.
            return self.start_gate_prompt(GateJob::Unlock);
        }
        // A typed PIN always wins. An empty field with the remember box ticked means
        // this device already proved the PIN: the marker in the OS keystore stands in
        // for it. Biometric gates never take this branch (there is no PIN fallback).
        let typed = self.gate_pin.text.clone();
        let remember = self.remember_pin && config.kind == crate::gate::GateKind::Pin;
        let via_marker = typed.is_empty() && remember;
        if via_marker {
            match self.key_store.load_slot(crate::keystore::REMEMBER_SLOT) {
                Ok(Some(_)) => self.remember_ready = true,
                Ok(None) => {
                    // The preference outlived its marker: stop claiming it is remembered.
                    self.remember_ready = false;
                    self.auth_error = Some("gate.remember_missing");
                    return false;
                }
                Err(e) => {
                    self.remember_ready = false;
                    crate::diag::warn("gate/remember", &e);
                    self.auth_error = Some("gate.remember_missing");
                    return false;
                }
            }
        } else if let Err(e) = crate::gate::verify_pin(&config, &typed) {
            self.auth_error = Some(e.i18n_key());
            crate::diag::warn("gate/verify", e.i18n_key());
            return false;
        }
        if !self.unlock_from_keystore() {
            return false;
        }
        if remember && !typed.is_empty() {
            // The PIN was proved just now, so the next open may skip it. Only a
            // random marker is stored; the PIN itself is never written anywhere.
            match self.key_store.save_slot(
                crate::keystore::REMEMBER_SLOT,
                &crate::keystore::new_remember_token(),
            ) {
                Ok(()) => self.remember_ready = true,
                Err(e) => crate::diag::warn("gate/remember", &e),
            }
        }
        true
    }

    /// Keystore access + AEAD verification. Used after a successful gate match and
    /// by `on_ready` for biometric devices (where the OS is the gate).
    fn unlock_from_keystore(&mut self) -> bool {
        let id = match totpvault_vault::v2::read_vault_id(&self.vault_path) {
            Ok(id) => id,
            Err(e) => {
                self.auth_error = Some(if totpvault_vault::v2::is_legacy_file(&self.vault_path) {
                    "unlock.legacy"
                } else {
                    "unlock.error"
                });
                crate::diag::error("vault/header", &e.to_string());
                return false;
            }
        };
        let key = match self.key_store.load(&id) {
            Ok(Some(k)) => k,
            Ok(None) => {
                self.auth_error = Some("gate.no_key");
                crate::diag::error("keystore", "no data key for this vault");
                return false;
            }
            Err(e) => {
                self.auth_error = Some("gate.no_key");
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
                self.auth_error = Some("unlock.error");
                crate::diag::error("vault/unlock", &e.to_string());
                false
            }
        }
    }

    /// A configured biometric gate may open the vault as soon as the platform match
    /// succeeds; a PIN gate always waits for typing. Called from `on_ready`, from the
    /// idle auto-lock and from the focus gain that follows one. Returns true when the
    /// OS prompt was actually raised.
    pub fn try_gate_unlock(&mut self) -> bool {
        if self.creating || self.vault.is_some() || !self.vault_path.exists() {
            return false;
        }
        if self
            .gate_config
            .as_ref()
            .is_some_and(|c| c.kind == crate::gate::GateKind::Biometric)
        {
            return self.unlock_with_gate();
        }
        false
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
        self.return_to = self.screen;
        self.screen = screen;
        self.menu_key = None;
        self.swipe = None;
        self.qr_drag = None;
        self.lang_open = false;
        self.lock_open = false;
    }

    /// Open the cloud screen and ask for one fresh round: the page renders device
    /// count and last-sync time from state, so without a round it would keep showing
    /// the numbers of the previous one. The usual 30 s gap still applies, so walking
    /// in and out of the screen is not a request loop.
    pub fn open_cloud(&mut self) {
        self.go(Screen::Cloud);
        if self.credentials.is_some() {
            self.unlock_sync = true;
        }
    }

    // ------------------------------------------------------------------ camera scan

    /// Enter the shared camera scan screen for one of the two QR workflows. Called from
    /// the add-account and Google-transfer entry points. The actual device is
    /// opened by `start_scan` from the UI handler, never inside `view`.
    pub fn open_scan(&mut self, target: ScanTarget) {
        self.stop_scan();
        self.scan = ScanSession::new(target);
        self.go(Screen::Scan);
        self.begin_scan();
    }

    /// Start capturing after entering `Screen::Scan`. Called from a UI handler, never from
    /// `view`. When capture is not permitted (headless tests) or no device is available,
    /// the screen shows a clear reason; image entry lives on the add-account page.
    pub fn begin_scan(&mut self) {
        if !self.camera_allowed {
            self.scan.phase = ScanPhase::Error("scan.no_camera");
            return;
        }
        if !crate::camera::available() {
            self.scan.phase = ScanPhase::Error("scan.no_camera");
            return;
        }
        self.scan.phase = ScanPhase::Starting;
        self.scan
            .stop
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.scan
            .started
            .store(false, std::sync::atomic::Ordering::Relaxed);
        crate::camera::spawn(
            self.scan.preview.clone(),
            self.scan.latest.clone(),
            self.scan.stop.clone(),
            self.scan.started.clone(),
        );
    }

    // ------------------------------------------------------------------ screen scan

    /// Capture the whole desktop and decode a QR shown anywhere on it. Desktop only; the entry
    /// lives on the add-account page and is hidden on phones. Called from a UI handler, never
    /// from `view`.
    ///
    /// Two automatic passes, no area picker and no manual step. The first shot is taken with
    /// the window still on screen, so a code beside the app is recognised without moving
    /// anything. If that finds nothing, the window may be covering the code: the form says so,
    /// the window minimizes (it stays in the taskbar), a second shot is taken, and the window
    /// comes back with the result. Nothing is hidden and nothing looks like a restart.
    pub fn request_screen_scan(&mut self) {
        if !crate::screen::supported()
            || matches!(self.scan.phase, ScanPhase::Capturing | ScanPhase::Retrying)
        {
            return;
        }
        let Some(window) = self.window.clone() else {
            self.add.error = Some("scan.screen_unavailable");
            return;
        };
        if !self.screen_allowed {
            self.add.error = Some("scan.screen_unavailable");
            return;
        }
        self.add.error = None;
        // The add page has no camera, but stop anyway: a capture must never race a camera
        // result.
        self.stop_scan();
        self.scan
            .screen_cancel
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.scan.phase = ScanPhase::Capturing;

        let cancel = self.scan.screen_cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("qr-screen".into())
            .spawn(move || {
                use std::sync::atomic::Ordering;
                let capture_once = || {
                    crate::screen::capture()
                        .map_err(crate::screen::Error::i18n_key)
                        .and_then(|bytes| {
                            totpvault_qrimg::decode_screen_bytes(&bytes)
                                .map_err(screen_image_error_key)
                        })
                };
                let first = capture_once();
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let mut minimized = false;
                let result = match first {
                    Ok(text) => Ok(text),
                    Err("scan.screen_missing") => {
                        // The code may be behind this window. Say so before the window leaves
                        // the screen, then retry with the desktop uncovered.
                        window.update(|s: &mut State, tx: &mut rune::Tx| {
                            if s.screen == Screen::Add && s.scan.phase == ScanPhase::Capturing {
                                s.scan.phase = ScanPhase::Retrying;
                                tx.instant();
                            }
                        });
                        std::thread::sleep(std::time::Duration::from_millis(220));
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        window.minimize();
                        minimized = true;
                        std::thread::sleep(std::time::Duration::from_millis(320));
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        capture_once()
                    }
                    Err(other) => Err(other),
                };
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                window.update(move |s: &mut State, tx: &mut rune::Tx| {
                    s.finish_screen_scan(result, tx);
                });
                if minimized && !cancel.load(Ordering::Relaxed) {
                    window.open();
                }
            });
        if spawned.is_err() {
            self.scan.phase = ScanPhase::Idle;
            self.add.error = Some("scan.screen_failed");
        }
    }

    /// Land the outcome of a screen capture (already on the UI thread). A stale result —
    /// the user left the add form, or another capture superseded this one — is dropped.
    pub fn finish_screen_scan(&mut self, result: Result<String, &'static str>, tx: &mut rune::Tx) {
        if !matches!(self.scan.phase, ScanPhase::Capturing | ScanPhase::Retrying) {
            return;
        }
        if self.screen != Screen::Add {
            self.scan.phase = ScanPhase::Idle;
            tx.instant();
            return;
        }
        self.scan.phase = ScanPhase::Idle;
        match result {
            Ok(text) => {
                self.add.error = None;
                // One entry point, three accepted shapes: a single `otpauth://` account
                // fills the form, while this app's transfer code and a Google migration
                // payload each open their own preview.
                self.apply_add_qr(&text);
            }
            Err(key) => self.add.error = Some(key),
        }
        tx.instant();
    }

    /// Flip Starting→Live once the capture thread reports its first frame. Returns true
    /// only on that single transition, so idle frames keep costing nothing.
    pub fn poll_scan_started(&mut self) -> bool {
        if self.scan.phase == ScanPhase::Starting
            && self.scan.started.load(std::sync::atomic::Ordering::Relaxed)
        {
            self.scan.phase = ScanPhase::Live;
            return true;
        }
        false
    }

    /// Signal the capture thread to stop. Safe to call repeatedly; the thread clears the
    /// device when it notices. Idempotent and cheap enough for every navigation path.
    pub fn stop_scan(&mut self) {
        self.scan
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.scan
            .screen_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if self.scan.phase != ScanPhase::Idle {
            self.scan.phase = ScanPhase::Idle;
        }
    }

    /// Land a decode result from the capture thread. The QR payload is still untrusted text;
    /// each target re-parses it with its own strict parser so non-matching codes fail closed.
    /// Returns true when visible state changed (called from `poll`).
    pub fn take_scan_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.scan.latest.take() else {
            return false;
        };
        match result {
            Ok(text) => {
                self.scan.phase = ScanPhase::Found;
                self.apply_scan_text(&text);
            }
            Err(err) => {
                self.scan.phase = ScanPhase::Error(err.i18n_key());
            }
        }
        self.scan
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        tx.instant();
        true
    }

    /// Interpret one decoded QR string according to the active scan target, then navigate
    /// back to the originating screen. Shared by every QR entry so each path enforces the
    /// exact same strict parsing and fail-closed behaviour.
    pub fn apply_scan_text(&mut self, text: &str) {
        match self.scan.target {
            ScanTarget::AddAccount => self.apply_add_qr(text),
            ScanTarget::GoogleTransfer => {
                self.read_google_transfer(text);
                self.screen = Screen::ImportGoogle;
            }
            ScanTarget::VaultTransfer => {
                self.read_transfer(text);
                self.screen = Screen::ImportTransfer;
            }
        }
        self.scan
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Fill the add form from one decoded payload. The camera, the clipboard image and a
    /// picked image file all come through here. A single `otpauth://` URI opens the form;
    /// this app's `totpvault-transfer://` and Google's `otpauth-migration://` are routed to
    /// their own previews so multi-account codes are never dropped into one form.
    fn apply_add_qr(&mut self, text: &str) {
        let text = text.trim();
        if text.starts_with("otpauth-migration://") {
            self.read_google_transfer(text);
            self.screen = Screen::ImportGoogle;
            return;
        }
        if totpvault_vault::transfer::looks_like(text) {
            self.read_transfer(text);
            self.screen = Screen::ImportTransfer;
            return;
        }
        match totpvault_totp::parse_uri(text) {
            Ok(account) => {
                let plain = PlainRecord::from_account(&account);
                self.add.fill(&plain);
                self.add.scanned_secret = Some(plain.secret.clone());
                self.add.error = None;
            }
            Err(_) => self.add.error = Some("add.invalid"),
        }
        self.screen = Screen::Add;
    }

    /// Decode a QR from clipboard PNG bytes off the UI thread; the answer lands in `poll`.
    pub fn request_add_image(&mut self, png: Vec<u8>) {
        self.add_image_latest.request(png, move |bytes| {
            totpvault_qrimg::decode_bytes(&bytes).map_err(image_error_key)
        });
    }

    /// Decode a QR from a file the user picked, off the UI thread and only up to the codec's
    /// own size limit; the dialog answer itself never reads the file on the UI thread.
    pub fn request_add_image_file(&mut self, handle: rune::FileHandle) {
        self.add_image_latest.request(handle, move |handle| {
            if handle
                .size()
                .is_some_and(|n| n > totpvault_qrimg::MAX_IMAGE_BYTES as u64)
            {
                return Err("add.image_too_big");
            }
            let bytes = handle.read_bytes().map_err(|_| "scan.invalid")?;
            totpvault_qrimg::decode_bytes(&bytes).map_err(image_error_key)
        });
    }

    /// Called from `poll`: an image decode finished. Dropped when the form is no longer on
    /// screen, so an answer that arrives late never pulls the user back or edits elsewhere.
    pub fn take_add_image_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.add_image_latest.take() else {
            return false;
        };
        if self.screen != Screen::Add {
            return false;
        }
        match result {
            Ok(text) => self.apply_add_qr(&text),
            Err(key) => {
                self.add.error = Some(key);
                self.screen = Screen::Add;
            }
        }
        tx.instant();
        true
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
        self.qr_drag = None;
        self.confirm_purge = None;
        self.confirm_remove_cred = false;
        self.confirm_cloud_empty = false;
        self.confirm_clear_data = false;
        self.lang_open = false;
        self.lock_open = false;
    }

    // ------------------------------------------------------------------ vault

    /// Common post-open setup, shared by first-run creation and gate unlock.
    fn adopt_vault(&mut self, vault: Vault) {
        let entries: Vec<Entry> = vault
            .records()
            .iter()
            .filter_map(|r| Entry::from_record(&vault, r))
            .collect();
        // Carry the persisted high-water mark into the new session. A restart (or a
        // wall clock that moved backwards) must not let this device mint an HLC below
        // what it has already seen, or the cloud's conditional upsert rejects the push.
        let mut last = Hlc {
            wall: 0,
            ctr: 0,
            dev: self.device_id.clone(),
        };
        let mut pending = 0usize;
        for r in vault.records() {
            let hlc = hlc_from(r.hlc.clone());
            if hlc > last {
                last = hlc;
            }
            if let Some(seen) = &r.max_seen_hlc {
                let seen = hlc_from(seen.clone());
                if seen > last {
                    last = seen;
                }
            }
            if r.dirty {
                pending += 1;
            }
        }
        let path = self.credential_path();
        match vault_ref(&vault, &path) {
            Ok(creds) => self.credentials = creds,
            Err(detail) => {
                self.credentials = None;
                crate::diag::error("cloud/credentials", &detail);
                self.sync_error = Some("cloud.error");
                self.error_detail = Some(
                    "Saved Cloudflare credentials cannot be read on this device — import the token again."
                        .to_string(),
                );
            }
        }
        // Opening the vault is a sync trigger. Without credentials the vault is
        // offline-complete and nothing is scheduled at all.
        self.unlock_sync = self.credentials.is_some();
        self.vault = Some(vault);
        self.entries = entries;
        self.expire_trash_local(now_ms());
        self.last_hlc = last;
        // Records left unpushed by the last session keep their dot and label honest
        // until the unlock round lands.
        if pending > 0 {
            self.sync = SyncState::Pending(pending);
        }
        self.auth_error = None;
        self.gate_pin = TextEdit::new("");
        self.gate_confirm = TextEdit::new("");
        self.gate_current = TextEdit::new("");
        self.set_pin_open = false;
        self.creating = false;
        self.screen = Screen::Codes;
    }

    /// Clear payloads whose 90-day trash window has already closed. This is a local
    /// maintenance step, not an edit: the HLC is deliberately left alone so a restore
    /// performed on an offline device inside the window is not beaten by a "now" time.
    fn expire_trash_local(&mut self, now: i64) {
        let Some(vault) = self.vault.as_mut() else {
            return;
        };
        let mut records = vault.records().to_vec();
        let mut changed = false;
        for e in &mut self.entries {
            if e.is_trashed()
                && e.deleted_at > 0
                && now.saturating_sub(e.deleted_at) >= TRASH_TTL_MS
            {
                e.state = EntryState::Purged;
                e.purged_at = e.deleted_at.saturating_add(TRASH_TTL_MS);
                e.plain = PlainRecord::default();
                e.force = false;
                if let Some(r) = records.iter_mut().find(|r| r.key == e.key) {
                    r.state = EntryState::Purged.as_u8();
                    r.purged_at = e.purged_at;
                    r.nonce.clear();
                    r.ct.clear();
                    r.force = false;
                    changed = true;
                }
            }
        }
        if changed {
            if let Err(err) = vault.save(records) {
                crate::diag::error("vault/save", &err.to_string());
            }
        }
    }

    /// First run: a random data key is created, handed to the OS keystore, and the
    /// vault file is written without any password envelope. If the keystore refuses
    /// the key, the file is deleted rather than leaving an unopenable vault behind.
    pub fn create_vault(&mut self) -> bool {
        if self.gate_config.is_none() {
            self.auth_error = Some("gate.setup_required");
            return false;
        }
        let Ok((vault, key)) = Vault::create(&self.vault_path) else {
            self.auth_error = Some("create.key_failed");
            return false;
        };
        let id = vault.vault_id().to_string();
        if let Err(e) = self.key_store.save(&id, &key) {
            crate::diag::error("keystore/create", &e);
            let _ = std::fs::remove_file(&self.vault_path);
            self.auth_error = Some("create.key_failed");
            return false;
        }
        self.adopt_vault(vault);
        true
    }

    /// Delete every local copy of the vault and return to first-run setup.
    ///
    /// This removes the vault file, settings, gate, cloud credentials, logs and the
    /// `vault_key` in the platform keystore. Cloud D1 data is deliberately left alone:
    /// it is ciphertext, and clearing one device is not a cloud-wide wipe. Refused while
    /// a network job is in flight, because the import worker writes `credentials.enc`
    /// after it returns.
    pub fn clear_local_data(&mut self) -> bool {
        if self.cloud_busy || self.sync == SyncState::Running {
            self.confirm_clear_data = false;
            self.error_detail = Some(crate::i18n::t("clear.busy").to_string());
            return false;
        }
        // A locked app has no Vault value, but the header still names the key to
        // remove from the platform store. Read it before deleting the file.
        let id = self
            .vault
            .as_ref()
            .map(|v| v.vault_id().to_string())
            .or_else(|| totpvault_vault::v2::read_vault_id(&self.vault_path).ok());
        let vault_path = self.vault_path.clone();
        let credentials = self.credential_path();
        let gate = self.gate_path.clone();
        let prefs = self.prefs_path.clone();
        // Drop every decrypted value before deleting the files it came from.
        self.lock();
        let mut ok = true;
        for path in [&credentials, &gate, &prefs] {
            ok &= remove_local_file(path);
        }
        if let Some(parent) = prefs.parent() {
            ok &= remove_local_file(&parent.join("totp-vault.log"));
            ok &= remove_local_file(&parent.join("totp-vault.log.1"));
        }
        ok &= remove_marker_temp_files(&vault_path);
        ok &= remove_marker_temp_files(&prefs);

        // The vault file is the sensitive one: remove it before its key, so a failure
        // here never leaves an unreadable file behind with no keychain entry.
        if !remove_local_file(&vault_path) {
            self.auth_error = Some("clear.failed");
            self.confirm_clear_data = false;
            return false;
        }
        if let Some(id) = id {
            if let Err(e) = self.key_store.delete(&id) {
                crate::diag::error("clear/key", &e);
                ok = false;
            }
        }
        if let Err(e) = self.key_store.clear_slot(crate::keystore::REMEMBER_SLOT) {
            crate::diag::error("clear/remember", &e);
            ok = false;
        }

        // Settings are gone with `prefs.json`; reset the session to defaults but keep
        // the language the window is already drawing in.
        let locale = self.locale;
        let locale_manual = self.prefs.locale_manual;
        self.prefs = crate::prefs::Prefs::default();
        self.prefs.locale = locale;
        self.prefs.locale_manual = locale_manual;
        self.device_id = device_id();
        self.prefs.device_id = self.device_id.clone();
        self.last_hlc = Hlc {
            wall: 0,
            ctr: 0,
            dev: self.device_id.clone(),
        };
        self.auto_lock_min = self.prefs.auto_lock_min;
        self.theme_override = self.prefs.theme_override;
        self.remember_pin = false;
        self.remember_ready = false;
        self.auto_unlock_pending = false;
        self.lang_open = false;
        self.gate_config = None;
        self.creating = true;
        self.screen = Screen::Unlock;
        self.selected_key = None;
        self.edit_key = None;
        self.undo_key = None;
        self.add = AddForm::default();
        self.confirm_purge = None;
        self.confirm_remove_cred = false;
        self.confirm_cloud_empty = false;
        self.confirm_uri = None;
        self.confirm_clear_data = false;
        self.credentials = None;
        self.cloud_token = TextEdit::new("");
        self.cloud_busy = false;
        self.sync = SyncState::Idle;
        self.sync_error = None;
        self.sync_message = None;
        self.error_detail = None;
        self.device_count = 0;
        self.last_sync_ms = 0;
        self.unlock_sync = false;
        self.edit_sync = false;
        let _ = self.import_latest.take();
        let _ = self.sync_latest.take();
        let _ = self.add_image_latest.take();
        self.auth_error = (!ok).then_some("clear.failed");
        ok
    }

    pub fn lock(&mut self) {
        self.stop_scan();
        // A prompt started before the lock must never release the key after it.
        self.cancel_gate_prompt();
        if let Some(v) = &mut self.vault {
            v.lock();
        }
        self.vault = None;
        self.entries.clear();
        self.screen = Screen::Unlock;
        self.search = TextEdit::new("");
        self.menu_key = None;
        self.swipe = None;
        self.qr_drag = None;
        self.toast = None;
        self.lock_open = false;
        self.confirm_clear_data = false;
        // No sheet may outlive the vault it belongs to.
        self.close_pin_sheet();
        // A round that is still on a worker has nothing to land into once the vault locks.
        self.net_progress = None;
        self.unlock_sync = false;
        self.edit_sync = false;
        self.net_step = (0, 0, 0);
        if self.sync == SyncState::Running {
            self.sync = SyncState::Idle;
        }
        // The transfer symbol and preview hold raw seeds: none may survive a lock.
        self.reset_transfer_export();
        self.reset_transfer_import();
        self.reset_google_import();
        self.reset_google_export();
    }

    /// Persist all dirty entries, generating a fresh per-record nonce and HLC.
    pub fn persist(&mut self) -> Result<(), String> {
        let Some(vault) = &mut self.vault else {
            return Ok(());
        };
        let clock = HlcClock::new(self.device_id.clone());
        let now = now_ms();
        let mut last = self.last_hlc.clone();
        let mut changed = 0usize;
        let mut records: Vec<Record> = Vec::with_capacity(self.entries.len());
        let mut written: Vec<String> = Vec::new();
        for e in &mut self.entries {
            if e.dirty {
                changed += 1;
                // A trashed row whose display payload could not be read has nothing
                // restorable left; promote it rather than failing to encrypt an empty
                // account on every later save.
                if e.state == EntryState::Trashed
                    && e.plain.secret.is_empty()
                    && e.plain.name.trim().is_empty()
                {
                    e.state = EntryState::Purged;
                    e.purged_at = e.purged_at.max(now);
                    e.force = false;
                }
                let h = clock.local(now, Some(&last));
                last = h.clone();
                e.rev += 1;
                e.hlc = h.clone();
                e.base_hlc = None;
                // A permanent delete has no plaintext left to encrypt: the tombstone
                // keeps only its state, and the row is still pushed with an empty
                // payload so the cloud and the other devices learn about it.
                let mut rec = if e.state == EntryState::Purged {
                    Record {
                        key: e.key.clone(),
                        rev: e.rev,
                        hlc: (h.wall, h.ctr, h.dev.clone()),
                        base_hlc: None,
                        deleted_at: e.deleted_at,
                        state: EntryState::Purged.as_u8(),
                        purged_at: if e.purged_at > 0 { e.purged_at } else { now },
                        force: false,
                        nonce: String::new(),
                        ct: String::new(),
                        dirty: true,
                        max_seen_hlc: None,
                    }
                } else {
                    vault
                        .encrypt(&e.plain, &e.key, e.rev, (h.wall, h.ctr, h.dev.clone()))
                        .map_err(|err| err.to_string())?
                };
                rec.deleted_at = e.deleted_at;
                rec.state = e.state.as_u8();
                rec.purged_at = e.purged_at;
                rec.force = e.force;
                rec.dirty = true;
                rec.max_seen_hlc = e.max_seen_hlc.as_ref().map(hlc_tuple);
                records.push(rec);
                written.push(e.key.clone());
            } else {
                records.push(record_from_entry(e, vault));
            }
        }
        self.last_hlc = last;
        vault.save(records).map_err(|err| {
            let detail = err.to_string();
            crate::diag::error("vault/save", &detail);
            detail
        })?;
        // Clear the pending flag only after the file write landed. Clearing it inside
        // the loop above lost the edit when save failed: the next persist skipped the
        // entry, while its already-bumped rev could still be pushed with the old
        // ciphertext (the AAD binds rev, so other devices could not decrypt it).
        for key in written {
            if let Some(e) = self.entries.iter_mut().find(|e| e.key == key) {
                e.dirty = false;
            }
        }
        if changed > 0 {
            self.sync = SyncState::Pending(changed);
            // A round already in flight must not overwrite what was just written.
            self.edit_seq += 1;
            // Add/delete/restore is a user action, not an idle trigger: sync it once now.
            self.edit_sync = self.credentials.is_some();
        }
        Ok(())
    }

    /// Persist from a UI handler and make a failed write visible. Persist keeps the
    /// dirty flags when the write fails, so the next save retries it; this only adds
    /// the toast (when the handler has a window clock) and the detail line.
    pub fn persist_or_report(&mut self, clock: Option<f64>) {
        if let Err(e) = self.persist() {
            self.error_detail = Some(e);
            if let Some(clock) = clock {
                self.toast = Some(crate::i18n::t("vault.save_failed").to_string());
                self.toast_until = clock + 4.0;
            }
        }
    }

    pub fn add_entry(&mut self) -> Result<(), &'static str> {
        let mut plain = self.add.to_plain();
        if plain.name.trim().is_empty() {
            return Err("add.name_required");
        }
        let account = plain.account().map_err(|_| "add.invalid")?;
        // Store the normalized secret: the record key is derived from it, so the
        // same account entered with a different case/spacing must hash identically.
        plain.secret = account.secret;
        let key = totpvault_vault::v2::account_key(&plain.secret);
        // A QR/photo import overwrites an account that is already there; a hand-typed
        // duplicate keeps asking the user to confirm what they meant.
        let imported = self.add.scanned_secret.as_deref() == Some(plain.secret.as_str());
        if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
            if existing.is_active() && !imported {
                return Err("add.duplicate");
            }
            // The key is the identity: one secret is one record. An import refreshes
            // it, and adding a trashed or purged key is an explicit resurrection.
            existing.state = EntryState::Active;
            existing.deleted_at = 0;
            existing.purged_at = 0;
            existing.force = true;
            existing.plain = plain;
            existing.dirty = true;
        } else {
            self.entries.push(Entry {
                key,
                rev: 0,
                hlc: self.last_hlc.clone(),
                base_hlc: None,
                state: EntryState::Active,
                deleted_at: 0,
                purged_at: 0,
                dirty: true,
                max_seen_hlc: None,
                force: true,
                plain,
            });
        }
        self.add = AddForm::default();
        self.screen = Screen::Codes;
        Ok(())
    }

    pub fn soft_delete(&mut self, key: &str, clock: f64) {
        let Some(e) = self.entries.iter_mut().find(|e| e.key == key) else {
            return;
        };
        if !e.is_active() {
            return;
        }
        e.state = EntryState::Trashed;
        e.deleted_at = now_ms();
        e.purged_at = 0;
        e.force = false;
        e.dirty = true;
        self.undo_key = Some(key.to_string());
        self.menu_key = None;
        self.swipe = None;
        self.show_toast(crate::i18n::t("undo.delete"), clock);
    }

    pub fn restore(&mut self, key: &str) -> bool {
        let Some(index) = self.entries.iter().position(|e| e.key == key) else {
            return false;
        };
        if !self.entries[index].can_restore(now_ms()) {
            return false;
        }
        // A trashed entry was loaded without its secret. Restoring it must decrypt
        // the retained payload again; otherwise persisting writes back an empty account
        // and the next sync pushes that emptiness to every other device.
        let recovered = self.vault.as_ref().and_then(|vault| {
            vault
                .records()
                .iter()
                .find(|r| r.key == key)
                .and_then(|rec| retained_payload(vault, rec))
        });
        let e = &mut self.entries[index];
        match recovered {
            Some(plain) => e.plain = plain,
            // Only a reclaimed payload can bring the account back: a trashed entry
            // holds its name and issuer for display, never its secret.
            None if e.plain.secret.is_empty() => return false,
            None => {}
        }
        e.state = EntryState::Active;
        e.deleted_at = 0;
        e.purged_at = 0;
        // The user explicitly chose "restore": it may beat an older purge that this
        // offline device has not seen yet. A newer purge still wins below.
        e.force = true;
        e.dirty = true;
        self.undo_key = None;
        true
    }

    /// Permanent delete: the payload is dropped now, the marker stays forever.
    /// `deleted_at` keeps its original value (the 90-day window is anchored to it);
    /// `purged_at` records this action instead.
    pub fn purge(&mut self, key: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.key == key) {
            if e.is_purged() {
                self.confirm_purge = None;
                return;
            }
            if e.deleted_at <= 0 {
                e.deleted_at = now_ms();
            }
            e.state = EntryState::Purged;
            e.purged_at = now_ms();
            e.plain = PlainRecord::default();
            e.force = false;
            e.dirty = true;
        }
        self.undo_key = None;
        self.confirm_purge = None;
        self.menu_key = None;
        self.swipe = None;
        if self.selected_key.as_deref() == Some(key) {
            self.selected_key = None;
        }
        if self.edit_key.as_deref() == Some(key) {
            self.edit_key = None;
        }
    }

    pub fn visible(&self) -> Vec<&Entry> {
        let q = self.search.text.trim().to_lowercase();
        let mut out: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| e.state == EntryState::Active)
            .filter(|e| {
                q.is_empty()
                    || e.plain.name.to_lowercase().contains(&q)
                    || e.plain.issuer.to_lowercase().contains(&q)
            })
            .collect();
        out.sort_by_key(|e| e.plain.name.to_lowercase());
        out
    }

    pub fn trashed(&self) -> Vec<&Entry> {
        // `view` must not read the clock; the one-second tick keeps `now_sec` current.
        let now = self.now_sec.saturating_mul(1000);
        self.entries
            .iter()
            .filter(|e| e.is_trashed() && e.days_left(now) > 0)
            .collect()
    }

    pub fn sync_label(&self) -> &'static str {
        match self.sync {
            SyncState::Idle => "cloud.synced",
            SyncState::Pending(_) => "cloud.pending",
            SyncState::Running => "cloud.running",
            SyncState::Blocked => "cloud.blocked",
            SyncState::Conflict(n) if n > 0 => "cloud.blocked",
            SyncState::Conflict(_) => "cloud.synced",
        }
    }

    /// Colour of the dot between an account name and its issuer: that entry's cloud
    /// backup state. Local-only stays neutral, unsynced changes warn, blocked syncs fail.
    pub fn backup_color(&self, e: &Entry, t: &crate::theme::AppTheme) -> rune::Color {
        if self.credentials.is_none() {
            return t.line_strong;
        }
        match self.sync {
            SyncState::Blocked | SyncState::Conflict(_) => t.danger,
            SyncState::Pending(_) | SyncState::Running => t.warn,
            SyncState::Idle if e.dirty => t.warn,
            SyncState::Idle => t.ok,
        }
    }
}

fn hlc_tuple(h: &Hlc) -> totpvault_vault::v2::Hlc {
    (h.wall, h.ctr, h.dev.clone())
}

fn record_from_entry(e: &Entry, vault: &Vault) -> Record {
    // A clean entry keeps the exact ciphertext that was last persisted.
    if let Some(rec) = vault.records().iter().find(|r| r.key == e.key) {
        return rec.clone();
    }
    // No persisted record for this entry (a merged row whose save did not land).
    // Re-encrypting keeps the payload; writing an empty ciphertext would destroy it.
    let hlc = hlc_tuple(&e.hlc);
    let mut rec = if e.state == EntryState::Purged {
        Record {
            key: e.key.clone(),
            rev: e.rev,
            hlc,
            base_hlc: e.base_hlc.as_ref().map(hlc_tuple),
            deleted_at: e.deleted_at,
            state: EntryState::Purged.as_u8(),
            purged_at: e.purged_at,
            force: false,
            nonce: String::new(),
            ct: String::new(),
            dirty: false,
            max_seen_hlc: e.max_seen_hlc.as_ref().map(hlc_tuple),
        }
    } else {
        vault
            .encrypt(&e.plain, &e.key, e.rev.max(1), hlc.clone())
            .unwrap_or_else(|_| Record {
                key: e.key.clone(),
                rev: e.rev,
                hlc: hlc.clone(),
                base_hlc: None,
                deleted_at: 0,
                state: 0,
                purged_at: 0,
                force: false,
                nonce: String::new(),
                ct: String::new(),
                dirty: false,
                max_seen_hlc: None,
            })
    };
    rec.base_hlc = e.base_hlc.as_ref().map(hlc_tuple);
    rec.deleted_at = e.deleted_at;
    rec.state = e.state.as_u8();
    rec.purged_at = e.purged_at;
    rec.force = e.force;
    rec.dirty = false;
    rec.max_seen_hlc = e.max_seen_hlc.as_ref().map(hlc_tuple);
    rec
}

fn rand_fill(b: &mut [u8]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEED: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    for chunk in b.chunks_mut(8) {
        let mut x = SEED.fetch_add(1, Ordering::Relaxed) ^ now_ms() as u64;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        for (i, byte) in chunk.iter_mut().enumerate() {
            *byte = (x >> (i * 8)) as u8;
        }
    }
}

fn device_id() -> String {
    let mut b = [0u8; 16];
    rand_fill(&mut b);
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn default_vault_path() -> PathBuf {
    #[cfg(target_os = "android")]
    let dir = crate::prefs::app_dir();
    #[cfg(not(target_os = "android"))]
    let dir = dirs::data_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    dir.join("TOTP Vault").join("vault.dat")
}

/// Remove one app-owned file. A missing file is already clear; any other error is
/// logged and makes the caller report a partial clear.
fn remove_local_file(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            crate::diag::error("clear/file", &e.to_string());
            false
        }
    }
}

/// A crash during a vault save can leave a hidden `.totpvault-*` temp file beside the
/// real one. It is unused but may hold a complete previous body, so a local wipe
/// removes those too.
fn remove_marker_temp_files(file: &Path) -> bool {
    let Some(dir) = file.parent() else {
        return true;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    let mut ok = true;
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".totpvault-")
        {
            ok &= remove_local_file(&entry.path());
        }
    }
    ok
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
    pub fn save_edit(&mut self) {
        let Some(old_key) = self.edit_key.clone() else {
            return;
        };
        // The record may have been permanently deleted by another device while this
        // form was open. Saving would resurrect it with a fresh HLC; close instead.
        let Some(entry) = self.entries.iter().find(|e| e.key == old_key) else {
            return;
        };
        if !entry.is_active() {
            self.edit_key = None;
            self.screen = Screen::Codes;
            return;
        }
        // The secret is the identity and editing never changes it: the form shows it
        // read-only, and here the stored secret overrides whatever the form holds, so
        // a save can never rotate the key. Replacing a key means deleting the account
        // and adding it again.
        let mut plain = self.add.to_plain();
        plain.secret = entry.plain.secret.clone();
        if plain.name.trim().is_empty() {
            self.add.error = Some("add.name_required");
            return;
        }
        // Validation only: the key stays byte-for-byte as stored.
        if plain.account().is_err() {
            self.add.error = Some("add.invalid");
            return;
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.key == old_key) {
            e.plain = plain;
            e.dirty = true;
        }
        if let Err(e) = self.persist() {
            self.error_detail = Some(e);
        }
        self.edit_key = None;
        self.screen = Screen::Codes;
    }

    pub fn credential_path(&self) -> PathBuf {
        self.vault_path.with_file_name("credentials.enc")
    }

    /// Start the import on a worker. Every request to Cloudflare happens off the UI
    /// thread, so a slow account (or a slow link) can no longer freeze the window while
    /// the lookup runs; `poll` lands the answer and the stage arrives through `Progress`.
    pub fn request_import(&mut self, clock: f64) {
        use crate::cloud::{Progress, VaultInfo};
        self.touch(clock);
        self.sync_error = None;
        self.error_detail = None;
        if self.cloud_busy {
            return;
        }
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let info = VaultInfo {
            vault_id: vault.vault_id().to_string(),
            kdf_salt: vault.key_material().kdf_salt_b64(),
            key_epoch: vault.key_epoch(),
        };
        let token = Zeroizing::new(self.cloud_token.text.clone());
        self.cloud_token = TextEdit::new("");
        let path = self.credential_path();
        let progress = Progress::new();
        self.cloud_busy = true;
        self.net_progress = Some(progress.clone());
        self.net_step = (0, 0, 0);
        self.net_started_ms = now_ms();
        self.import_seq += 1;
        self.import_latest.request((), move |_| {
            crate::cloud::import_and_store(&token, &info, &vault, &path, &progress)
        });
    }

    /// Called from `poll`: land a finished import and redraw once.
    pub fn take_import_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.import_latest.take() else {
            return false;
        };
        self.cloud_busy = false;
        self.net_progress = None;
        self.net_step = (0, 0, 0);
        match result {
            Ok(creds) => {
                self.credentials = Some(creds);
                self.sync = SyncState::Idle;
                self.sync_message = None;
                self.sync_error = None;
                self.error_detail = None;
                // Entering a token is the user asking for the cloud's data: pull it in
                // right away instead of waiting for the next unlock/focus trigger. This
                // reuses the unthrottled edit path, so the 30 s gap does not apply.
                self.edit_sync = true;
                // No screen change: the import was started from the cloud screen, and a
                // user who navigated away meanwhile should not be pulled back.
            }
            // The worker already logged the stage detail; the UI only needs the label.
            Err(err) => {
                self.sync_error = Some(err.key);
                self.error_detail = Some(err.detail);
            }
        }
        tx.instant();
        true
    }

    /// The shared gate for every automatic round: a configured vault, nothing in
    /// flight, and no round that finished a moment ago. Pure, so the policy is testable
    /// without a network.
    fn sync_allowed(&self) -> bool {
        self.vault.is_some()
            && self.credentials.is_some()
            && !self.net_busy()
            && !(self.last_sync_ms != 0 && now_ms() - self.last_sync_ms < UNLOCK_SYNC_GAP_MS)
    }

    /// Whether a round is due because the vault just opened.
    pub fn sync_due_after_unlock(&self) -> bool {
        self.unlock_sync && self.sync_allowed()
    }

    /// Called from `tick`: start the unlock round at most once per unlock. A failure lands
    /// in `take_sync_result` like any other round and leaves local data untouched.
    pub fn sync_after_unlock(&mut self, clock: f64) -> bool {
        let due = self.sync_due_after_unlock();
        self.unlock_sync = false;
        if !due {
            return false;
        }
        self.request_sync(clock);
        true
    }

    /// Called from the focus hook: coming back to the window is a trigger too, throttled by
    /// the same 30 s gap so alt-tabbing cannot dial Cloudflare in a loop.
    pub fn sync_after_focus(&mut self, clock: f64) -> bool {
        if !self.sync_allowed() {
            return false;
        }
        self.request_sync(clock);
        true
    }

    pub fn request_sync(&mut self, clock: f64) {
        use crate::cloud::{load_secrets, Progress};
        self.touch(clock);
        self.sync_message = None;
        if self.sync == SyncState::Running {
            return;
        }
        let Some(creds) = self.credentials.clone() else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let path = self.credential_path();
        let secrets = match load_secrets(&path, &vault) {
            Ok(s) => s,
            Err(_) => {
                let detail = "no readable encrypted credentials on this device".to_string();
                crate::diag::error("cloud/secrets", &detail);
                self.sync = SyncState::Blocked;
                self.sync_error = Some("cloud.invalid_token");
                self.error_detail = Some(detail);
                return;
            }
        };
        let token = Zeroizing::new(secrets.token);
        self.sync_seq = self.edit_seq;
        // This round's snapshot carries every change persisted so far, so a pending
        // edit-triggered round would only repeat it.
        self.edit_sync = false;
        let (entries, device_id) = (self.entries.clone(), self.device_id.clone());
        let progress = Progress::new();
        self.sync = SyncState::Running;
        self.net_progress = Some(progress.clone());
        self.net_step = (0, 0, 0);
        self.net_started_ms = now_ms();
        self.sync_latest.request((), move |_| {
            crate::cloud::sync_once(&vault, entries, &creds, &token, &device_id, &progress)
        });
    }

    /// Called from `poll`: merge a finished round into the visible list and redraw once.
    pub fn take_sync_result(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(result) = self.sync_latest.take() else {
            return false;
        };
        self.net_progress = None;
        self.net_step = (0, 0, 0);
        // A vault that locked while the round ran must not be repopulated from it.
        if self.vault.is_none() {
            self.sync = SyncState::Idle;
            tx.instant();
            return true;
        }
        match result {
            Ok(report) => {
                self.apply_sync(report);
                self.sync = SyncState::Idle;
                self.last_sync_ms = now_ms();
                self.sync_message = None;
                self.sync_error = None;
                self.error_detail = None;
            }
            Err(e) => {
                self.sync = SyncState::Blocked;
                self.sync_error = Some(crate::cloud::sync_error_key(&e));
                self.error_detail = Some(e);
                self.sync_message = Some("cloud.blocked");
            }
        }
        tx.instant();
        true
    }

    /// Adopt a round's rows. An edit made while the round was in flight wins and is
    /// pushed by the next round instead of being overwritten here. Either way the
    /// merged records are written back to the vault: a pulled account, a conflict copy
    /// or a remote delete that only lives in memory would vanish on the next unlock.
    pub(crate) fn apply_sync(&mut self, report: crate::cloud::SyncReport) {
        self.device_count = report.device_count;
        // A purge may have landed while a sheet or the code screen was open. Drop
        // every reference to it before the list is replaced; the marker itself stays
        // in `entries`, hidden from the trash and the account list.
        for key in &report.deleted {
            if self.selected_key.as_deref() == Some(key) {
                self.selected_key = None;
            }
            if self.menu_key.as_deref() == Some(key) {
                self.menu_key = None;
            }
            if self.edit_key.as_deref() == Some(key) {
                self.edit_key = None;
                // The form still holds the secret; never leave it behind.
                self.add = AddForm::default();
                if self.screen == Screen::Edit {
                    self.screen = Screen::Codes;
                }
            }
            if self.undo_key.as_deref() == Some(key) {
                self.undo_key = None;
            }
            if self.confirm_purge.as_deref() == Some(key) {
                self.confirm_purge = None;
            }
            if self.swipe.as_ref().is_some_and(|s| s.key == *key) {
                self.swipe = None;
            }
        }
        let untouched = self.edit_seq == self.sync_seq;
        let mut records = report.records;
        if untouched {
            self.entries = report.entries;
        } else {
            for row in report.entries {
                match self.entries.iter_mut().find(|e| e.key == row.key) {
                    // A persisted edit (delete/undo/add) made while this round ran is newer
                    // than the report's snapshot: keep it and let the next round push it.
                    Some(local) if local.dirty || local.hlc > row.hlc => {}
                    Some(local) => *local = row,
                    None => self.entries.push(row),
                }
            }
            // Keep every record written while the round ran. The report snapshot is
            // older than those bytes, so replacing the file with it would undo them;
            // a key the report dropped for a hard delete resurfaces here and is
            // settled by the next round.
            let current: Vec<Record> = self
                .vault
                .as_ref()
                .map(|v| v.records().to_vec())
                .unwrap_or_default();
            for local in current {
                match records.iter().position(|r| r.key == local.key) {
                    Some(i) if records[i].hlc < local.hlc => records[i] = local,
                    None => records.push(local),
                    _ => {}
                }
            }
        }
        if let Some(vault) = self.vault.as_mut() {
            if let Err(err) = vault.save(records) {
                // The round succeeded on the wire; failing to write it down is a local
                // disk problem and is reported in the log, not as a sync error.
                crate::diag::error("vault/save", &err.to_string());
            }
        }
    }

    /// Build the plaintext same-app transfer code from active accounts. This is a
    /// deliberate export: no vault key, no encryption, no key prompt on the other side.
    pub fn build_transfer_export(&mut self) -> bool {
        self.reset_transfer_export();
        let records: Vec<PlainRecord> = self
            .entries
            .iter()
            .filter(|e| e.is_active())
            .map(|e| e.plain.clone())
            .collect();
        match totpvault_vault::transfer::build(&records) {
            Ok(export) => {
                self.transfer_exported = export.exported;
                self.transfer_skipped = export.skipped_invalid;
                self.set_transfer_frames(export.batches);
                true
            }
            Err(_) => {
                self.sync_message = Some("backup.empty");
                false
            }
        }
    }

    /// UI handler for the same-app branch. `tx.instant()` repaints the symbol.
    pub fn request_transfer(&mut self, tx: &mut rune::Tx) {
        self.build_transfer_export();
        tx.instant();
    }

    /// Forget a generated same-app transfer and its pixels; also used on lock/leave.
    pub fn reset_transfer_export(&mut self) {
        if self.qr_drag.is_some_and(|d| d.key == "backup/qr") {
            self.qr_drag = None;
        }
        self.transfer_qr_frames.clear();
        self.transfer_qr_index = 0;
        self.transfer_qr = None;
        self.transfer_qr_side = 0.0;
        self.transfer_exported = 0;
        self.transfer_skipped = 0;
    }

    /// Cache a batch set and show the first symbol.
    pub fn set_transfer_frames(&mut self, frames: Vec<String>) {
        self.transfer_qr_frames = frames;
        self.transfer_qr_index = 0;
        self.refresh_transfer_qr();
    }

    fn refresh_transfer_qr(&mut self) {
        self.transfer_qr = None;
        self.transfer_qr_side = 0.0;
        let Some(frame) = self.transfer_qr_frames.get(self.transfer_qr_index) else {
            return;
        };
        // Largest module size that still fits the body width: drawn 1:1, so the screenshot
        // the other device captures holds exactly the modules that were encoded.
        for module_px in [5u32, 4, 3, 2] {
            let Ok((w, h, rgba)) = totpvault_qrimg::frame_to_rgba(frame, module_px) else {
                continue;
            };
            if w as f32 <= 330.0 || module_px == 2 {
                self.transfer_qr = Some(rune::Pixels::from_rgba(w, h, rgba));
                self.transfer_qr_side = w as f32;
                return;
            }
        }
    }

    /// Frame-by-frame paging. A transfer is scanned manually, so nothing advances on a timer.
    pub fn step_transfer_qr(&mut self, dir: i32) {
        if self.transfer_qr_frames.is_empty() {
            return;
        }
        let n = self.transfer_qr_frames.len() as i32;
        self.transfer_qr_index = (self.transfer_qr_index as i32 + dir).rem_euclid(n) as usize;
        self.refresh_transfer_qr();
    }
}

impl State {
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
            if self.edit_sync && !self.net_busy() {
                self.edit_sync = false;
                self.request_sync(clock);
                changed = true;
            }
        }
        // A running network job publishes its stage through atomics; the hourly-ish tick
        // above already redraws once a second, so this costs one load and no extra frames.
        if let Some(progress) = &self.net_progress {
            let step = progress.step();
            if step != self.net_step {
                self.net_step = step;
                changed = true;
            }
        }
        changed
    }

    /// Whether a network job is in flight, whichever screen started it.
    pub fn net_busy(&self) -> bool {
        self.cloud_busy || self.sync == SyncState::Running
    }

    /// Seconds the running job has spent so far; 0 when nothing is running.
    pub fn net_elapsed(&self) -> i64 {
        if !self.net_busy() || self.net_started_ms == 0 {
            return 0;
        }
        (now_ms() - self.net_started_ms).max(0) / 1000
    }

    /// The one-line description of what the worker is doing right now.
    pub fn net_label(&self) -> String {
        let (code, index, total) = self.net_step;
        if code == 0 {
            return crate::i18n::t("cloud.connecting").to_string();
        }
        if code == crate::cloud::stage::PROBE && total > 0 {
            return crate::i18n::f("cloud.step_probe", "value", &format!("{index}/{total}"));
        }
        let key = match code {
            crate::cloud::stage::ACCOUNT => "cloud.step_account",
            crate::cloud::stage::DATABASES => "cloud.step_databases",
            crate::cloud::stage::PROBE => "cloud.step_probe_one",
            crate::cloud::stage::CREATE => "cloud.step_create",
            crate::cloud::stage::SCHEMA => "cloud.step_schema",
            crate::cloud::stage::META => "cloud.step_meta",
            crate::cloud::stage::PUSH => "cloud.step_push",
            crate::cloud::stage::PULL => "cloud.step_pull",
            crate::cloud::stage::DEVICES => "cloud.step_devices",
            crate::cloud::stage::PURGE => "cloud.step_purge",
            _ => "cloud.connecting",
        };
        crate::i18n::t(key).to_string()
    }
}

impl State {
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
        self.auth_error = Some("gate.instance_busy");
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

    // ------------------------------------------------ Google Authenticator transfer code

    pub fn reset_google_import(&mut self) {
        self.google_import = GoogleImport::default();
    }

    /// Parse the text from a screenshot of Google's transfer QR. The result is only a
    /// preview: no seed enters the vault until `import_google_accounts` is pressed.
    pub fn read_google_transfer(&mut self, text: &str) {
        match totpvault_totp::parse_migration_uri(text) {
            Ok(parsed) => {
                self.google_import = GoogleImport {
                    accounts: parsed.accounts,
                    skipped_hotp: parsed.skipped_hotp,
                    skipped_unsupported: parsed.skipped_unsupported,
                    skipped_invalid: parsed.skipped_invalid,
                    skipped_duplicate: parsed.skipped_duplicate,
                    batch_index: parsed.batch_index,
                    batch_size: parsed.batch_size,
                    error: None,
                };
            }
            Err(_) => {
                crate::diag::warn("google/parse", "unreadable transfer code");
                self.reset_google_import();
                self.google_import.error = Some("google.invalid");
            }
        }
    }

    /// Copy the previewed accounts into the live vault. The secret is the record
    /// identity, so an account that is already present — active or trashed — is
    /// overwritten by the imported data instead of being added twice. Returns how
    /// many accounts the import handled.
    pub fn import_google_accounts(&mut self) -> usize {
        let parsed = std::mem::take(&mut self.google_import);
        if parsed.accounts.is_empty() {
            return 0;
        }
        let mut imported = 0;
        for a in parsed.accounts {
            let plain = totpvault_vault::v2::PlainRecord::from_account(&a);
            let key = totpvault_vault::v2::account_key(&plain.secret);
            if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
                existing.plain = plain;
                existing.state = EntryState::Active;
                existing.deleted_at = 0;
                existing.purged_at = 0;
                existing.force = true;
                existing.dirty = true;
            } else {
                self.entries.push(Entry {
                    key,
                    rev: 0,
                    hlc: self.last_hlc.clone(),
                    base_hlc: None,
                    state: EntryState::Active,
                    deleted_at: 0,
                    purged_at: 0,
                    dirty: true,
                    max_seen_hlc: None,
                    force: true,
                    plain,
                });
            }
            imported += 1;
        }
        imported
    }

    // ------------------------------------------------ App transfer import

    pub fn reset_transfer_import(&mut self) {
        self.transfer_import = TransferImport::default();
    }

    /// Parse one plaintext `totpvault-transfer://` QR. The payload already carries
    /// complete records; the preview only drops duplicates within the same batch.
    pub fn read_transfer(&mut self, text: &str) {
        match totpvault_vault::transfer::parse_uri(text) {
            Ok(batch) => {
                let mut seen = std::collections::HashSet::new();
                let mut accounts = Vec::with_capacity(batch.accounts.len());
                let mut skipped_duplicate = 0;
                for account in batch.accounts {
                    let key = totpvault_vault::v2::account_key(&account.secret);
                    if !seen.insert(key) {
                        skipped_duplicate += 1;
                        continue;
                    }
                    accounts.push(account);
                }
                self.transfer_import = TransferImport {
                    accounts,
                    batch_index: batch.batch,
                    batch_size: batch.total,
                    skipped_duplicate,
                    error: None,
                };
            }
            Err(_) => {
                crate::diag::warn("transfer/parse", "unreadable app transfer code");
                self.reset_transfer_import();
                self.transfer_import.error = Some("transfer.invalid");
            }
        }
    }

    /// Copy the previewed records into the live vault. The secret is the identity, so an
    /// existing account is replaced in place by the full record carried in the code.
    pub fn import_transfer_accounts(&mut self) -> usize {
        let parsed = std::mem::take(&mut self.transfer_import);
        if parsed.accounts.is_empty() {
            return 0;
        }
        let mut imported = 0;
        for plain in parsed.accounts {
            let key = totpvault_vault::v2::account_key(&plain.secret);
            if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
                existing.plain = plain;
                existing.state = EntryState::Active;
                existing.deleted_at = 0;
                existing.purged_at = 0;
                existing.force = true;
                existing.dirty = true;
            } else {
                self.entries.push(Entry {
                    key,
                    rev: 0,
                    hlc: self.last_hlc.clone(),
                    base_hlc: None,
                    state: EntryState::Active,
                    deleted_at: 0,
                    purged_at: 0,
                    dirty: true,
                    max_seen_hlc: None,
                    force: true,
                    plain,
                });
            }
            imported += 1;
        }
        imported
    }

    // ------------------------------------------------ Google Authenticator export

    pub fn reset_google_export(&mut self) {
        if self.qr_drag.is_some_and(|d| d.key == "backup/google-qr") {
            self.qr_drag = None;
        }
        self.google_export = GoogleExport::default();
    }

    /// Build Google-compatible transfer codes from the live (non-trashed) accounts and
    /// render the first QR. The URIs hold raw seeds in memory until the screen is left.
    pub fn build_google_export(&mut self) -> bool {
        self.reset_google_export();
        let accounts: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.state == EntryState::Active)
            .filter_map(|e| e.plain.account().ok())
            .collect();
        let batch_id = (now_ms() & 0x7fff_ffff) as i32;
        match totpvault_totp::build_migration_export(&accounts, batch_id) {
            Ok(export) => {
                let g = &mut self.google_export;
                g.exported = export.exported;
                g.skipped_period = export.skipped_period;
                g.skipped_invalid = export.skipped_invalid;
                g.batches = export.batches;
            }
            Err(_) => {
                crate::diag::warn("google/export", "no exportable accounts");
                self.google_export.error = Some("backup.google_empty");
                return false;
            }
        }
        self.refresh_google_export_qr();
        true
    }

    /// UI handler for the Google-compatible branch.
    pub fn request_google_export(&mut self, tx: &mut rune::Tx) {
        self.build_google_export();
        tx.instant();
    }

    fn refresh_google_export_qr(&mut self) {
        self.google_export.qr = None;
        self.google_export.qr_side = 0.0;
        let Some(uri) = self
            .google_export
            .batches
            .get(self.google_export.index)
            .map(|b| b.uri.clone())
        else {
            return;
        };
        // Reuse the same 1:1 rendering rule as the encrypted transfer: a screenshot must
        // capture exact modules, not a downscaled approximation.
        for module_px in [5u32, 4, 3, 2] {
            let Ok((w, h, rgba)) = totpvault_qrimg::frame_to_rgba(&uri, module_px) else {
                continue;
            };
            if w as f32 <= 330.0 || module_px == 2 {
                self.google_export.qr = Some(rune::Pixels::from_rgba(w, h, rgba));
                self.google_export.qr_side = w as f32;
                return;
            }
        }
    }

    pub fn step_google_export_qr(&mut self, dir: i32) {
        if self.google_export.batches.is_empty() {
            return;
        }
        let n = self.google_export.batches.len() as i32;
        self.google_export.index = (self.google_export.index as i32 + dir).rem_euclid(n) as usize;
        self.refresh_google_export_qr();
    }
}

/// Read the stored credentials, keeping "never configured" (no file) distinct from
/// "the file is there but cannot be read". Collapsing both into `None` is what made a
/// moved or corrupt `credentials.enc` look like a fresh install instead of an error.
fn vault_ref(
    vault: &totpvault_vault::v2::Vault,
    path: &std::path::Path,
) -> Result<Option<Credentials>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let secrets =
        crate::cloud::load_secrets(path, vault).map_err(|e| format!("credentials.enc: {e}"))?;
    Ok(Some(secrets.credentials))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Picking a language by hand used to be a one-way door. "Follow system" must clear
    /// the flag, re-detect immediately and persist the choice for the next launch.
    #[test]
    fn system_language_can_take_over_again() {
        let dir = std::env::temp_dir().join(format!(
            "totp-locale-system-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prefs.json");
        let mut s = State::with_fixtures_at(path.clone());
        s.set_locale(2);
        assert!(s.prefs.locale_manual);

        s.use_system_locale();
        assert!(!s.prefs.locale_manual);
        assert_eq!(s.locale, crate::i18n::detect());
        assert!(!crate::prefs::load_from(&path).unwrap().locale_manual);
        let _ = std::fs::remove_dir_all(dir);
    }
}
