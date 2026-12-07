use super::*;

impl Screen {
    /// Whether the screen is a page with its own back button. Home (`Codes`) and the
    /// unlock/create gate have none, and Settings is a tab reached from the bottom bar, so
    /// none of them listens for the back swipe. The header and `Escape` both consult this.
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
/// On desktop the prompt runs on a worker and its verdict lands in `poll`; on Android it goes
/// through Rune's presence API and its callback lands the same way. This tag makes only the
/// action that started it consume the answer. One prompt at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateJob {
    /// Open the vault on the unlock screen.
    Unlock,
    /// First run: verify the user, then create the vault.
    Setup,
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

/// Decrypt the payload a tombstone retains for its restore window.
pub(super) fn retained_payload(vault: &Vault, record: &Record) -> Option<PlainRecord> {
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

pub(super) fn hlc_from(t: totpvault_vault::v2::Hlc) -> Hlc {
    Hlc {
        wall: t.0,
        ctr: t.1,
        dev: t.2,
    }
}
