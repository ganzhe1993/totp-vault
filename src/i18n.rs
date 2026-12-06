//! Offline UI catalogue: English source, then the other supported locales.
//! Unknown keys fall back to English, then to the key itself, so a missing
//! translation never hides the UI.

use std::cell::Cell;

include!("i18n_tables.rs");

// Per-thread, not process-wide: headless Runtime tests create states in parallel
// and a scene that switches locale must not change another test's label widths.
thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}

/// Runtime indexes into the catalogue. Preferences persist the BCP-47 tag, not
/// this position, so the order only affects in-process code that uses an index.
pub const TAGS: &[&str] = &["en", "zh", "de", "el", "es", "fr", "it", "hi", "zh-Hant"];
pub const NAMES: &[&str] = &[
    "English",
    "简体中文",
    "Deutsch",
    "Ελληνικά",
    "Español",
    "Français",
    "Italiano",
    "हिन्दी",
    "繁體中文",
];

pub fn locale() -> usize {
    CURRENT.with(|c| c.get().min(NAMES.len() - 1))
}

pub fn set_locale(i: usize) {
    CURRENT.with(|c| c.set(i.min(NAMES.len() - 1)));
}

pub fn detect() -> usize {
    if let Some(raw) = sys_locale::get_locale() {
        if let Some(index) = index_of(&raw) {
            return index;
        }
    }
    for key in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            for part in value.split(':') {
                if let Some(index) = index_of(part) {
                    return index;
                }
            }
        }
    }
    0
}

/// A BCP-47 tag from the OS or `prefs.json` mapped to its runtime index.
pub fn index_of(raw: &str) -> Option<usize> {
    let tag = normalize(raw);
    TAGS.iter().position(|t| t.eq_ignore_ascii_case(&tag))
}

/// `fr-FR`, `el_GR.UTF-8`, `zh-Hans` and `C` all reduce to a tag this app ships.
/// Chinese is split by script/region: Hant/TW/HK/MO use the Traditional table, every
/// other `zh` variant (CN, SG, Hans) stays Simplified.
fn normalize(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    if let Some(i) = s.find(['.', '@']) {
        s.truncate(i);
    }
    if s.is_empty() || s == "c" || s == "posix" {
        return String::new();
    }
    let s = s.replace('-', "_");
    let (base, rest) = s.split_once('_').unwrap_or((s.as_str(), ""));
    match base {
        "zh" => {
            let hant = rest
                .split('_')
                .any(|part| matches!(part, "hant" | "tw" | "hk" | "mo"));
            if hant { "zh-hant" } else { "zh" }.to_string()
        }
        base @ ("en" | "fr" | "de" | "it" | "es" | "el" | "hi") => base.to_string(),
        _ => String::new(),
    }
}

/// The BCP-47 tag of a locale, for tests and diagnostics.
#[cfg(test)]
pub fn tag(i: usize) -> &'static str {
    TAGS[i.min(TAGS.len() - 1)]
}

/// Every table is kept sorted by key (a test enforces it), so the lookup is a binary
/// search instead of a 211-entry scan: ~43 ns vs ~140 ns per lookup in release.
fn lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .binary_search_by_key(&key, |(k, _)| *k)
        .ok()
        .map(|index| table[index].1)
}

pub fn t(key: &'static str) -> &'static str {
    #[cfg(test)]
    if let Some(text) = pseudo::lookup(key) {
        return text;
    }
    let table: &'static [(&'static str, &'static str)] = match locale() {
        1 => ZH,
        2 => DE,
        3 => EL,
        4 => ES,
        5 => FR,
        6 => IT,
        7 => HI,
        8 => ZHT,
        _ => EN,
    };
    lookup(table, key)
        .or_else(|| lookup(EN, key))
        .unwrap_or(key)
}

pub fn f(key: &'static str, name: &str, value: &str) -> String {
    t(key).replace("{{name}}", name).replace("{{value}}", value)
}

pub(crate) fn fill(template: &str, value: &str) -> String {
    template.replace("{{value}}", value)
}

/// Counted text: `i18n::plural!("backup.exported", n)` uses the `.one` companion
/// key for the locale's singular category and the base key otherwise, then fills
/// `{{value}}` with the grouped number. See [`singular`] for the CLDR rules.
macro_rules! plural {
    ($key:literal, $n:expr) => {{
        let n = $n;
        let template = if $crate::i18n::singular(n as i64) {
            $crate::i18n::t(concat!($key, ".one"))
        } else {
            $crate::i18n::t($key)
        };
        $crate::i18n::fill(template, &$crate::i18n::number(n as i64))
    }};
}
pub(crate) use plural;

/// CLDR cardinal category for the integer counts this UI shows.
///
/// English, German, Greek, Spanish and Italian use the singular only for 1.
/// French and Hindi also use it for 0 ("0 compte", "0 खाता"). Chinese and
/// Traditional Chinese have one written form, so the base text is always used.
/// Decimals and the million-scale "many" category are outside this UI's range.
pub fn singular(n: i64) -> bool {
    if n < 0 {
        return false;
    }
    match locale() {
        1 | 8 => false,
        5 | 7 => n <= 1,
        _ => n == 1,
    }
}

/// Group an integer count the way the locale writes numbers: `1,234,567` (en, zh,
/// zh-Hant), `1.234.567` (de, el, es, it), `1 234 567` with a narrow no-break space
/// (fr), and the Indian `12,34,567` (hi). Only integers are shown, so there is no
/// decimal separator to localise.
pub fn number(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let separator = match locale() {
        2 | 3 | 4 | 6 => ".",
        5 => "\u{202f}",
        _ => ",",
    };
    let indian = locale() == 7;
    let mut groups = Vec::new();
    let mut end = digits.len();
    let mut width = 3;
    while end > 0 {
        let start = end.saturating_sub(width);
        groups.push(&digits[start..end]);
        end = start;
        if indian {
            width = 2;
        }
    }
    groups.reverse();
    let mut out = groups.join(separator);
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

/// The only timestamp the UI shows: how long ago the last cloud sync ran. Minutes
/// become hours, then days, so a month-old sync never reads "43200 minutes ago".
pub fn relative_time(delta_ms: i64) -> String {
    let minutes = delta_ms.max(0) / 60_000;
    if minutes < 1 {
        t("cloud.just_now").to_string()
    } else if minutes < 60 {
        plural!("cloud.minutes_ago", minutes)
    } else {
        let hours = minutes / 60;
        if hours < 24 {
            plural!("cloud.hours_ago", hours)
        } else {
            plural!("cloud.days_ago", hours / 24)
        }
    }
}

/// Test-only pseudo-localisation: every English string is wrapped in `[!! … !!]`.
/// A headless test renders the screens with it and fails on text that outgrows its
/// container, so a longer translation is caught before a user sees a clipped label.
#[cfg(test)]
pub(crate) mod pseudo {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

    pub struct Guard(());

    impl Drop for Guard {
        fn drop(&mut self) {
            ON.with(|on| on.set(false));
        }
    }

    /// Turn pseudo text on for this thread; dropping the guard turns it off again.
    pub fn enable() -> Guard {
        ON.with(|on| on.set(true));
        Guard(())
    }

    pub fn lookup(key: &'static str) -> Option<&'static str> {
        if !ON.with(|on| on.get()) {
            return None;
        }
        TABLE
            .get_or_init(|| {
                super::EN
                    .iter()
                    .map(|(key, value)| {
                        let expanded: &'static str =
                            Box::leak(format!("[!! {value} !!]").into_boxed_str());
                        (*key, expanded)
                    })
                    .collect()
            })
            .get(key)
            .copied()
    }
}

const EN: &[(&str, &str)] = &[
    ("about.body", "Offline-first TOTP authenticator. Data is encrypted locally; cloud sync is self-hosted — a Cloudflare API token with D1 Read/Write is all it takes: the database is created automatically, giving you cloud backup and multi-device sync."),
    ("add.duplicate", "That secret is already added"),
    ("add.from_clipboard", "Read QR from the clipboard image"),
    ("add.from_file", "Choose an image file"),
    ("add.image_dialog", "The file picker did not open. Paste the image instead."),
    ("add.image_too_big", "Image is larger than 5 MB"),
    ("add.images", "Images"),
    ("add.import_section", "Import"),
    ("add.invalid", "Invalid secret or URI"),
    ("add.issuer", "Issuer"),
    ("add.name", "Account name"),
    ("add.name_required", "Enter an account name first"),
    ("add.scan", "Scan QR with camera"),
    ("add.secret", "Base32 key or otpauth URI"),
    ("add.title", "Add account"),
    ("app.title", "TOTP Vault"),
    ("backup.empty", "There are no accounts to transfer"),
    ("backup.exported", "{{value}} accounts"),
    ("backup.exported.one", "{{value}} account"),
    ("backup.google_body", "Google Authenticator-compatible format (otpauth-migration), up to 10 accounts per QR. Accounts whose period is not 30 seconds are skipped."),
    ("backup.google_empty", "No account can be exported to Google's format (period is not 30 seconds or the record is invalid)"),
    ("backup.google_export", "Show compatible code"),
    ("backup.google_hint", "Scan each QR with an app that accepts Google transfer codes. Every QR can be imported on its own."),
    ("backup.google_title", "Transfer to other authenticators"),
    ("backup.qr_count", "{{value}} QR codes"),
    ("backup.qr_count.one", "{{value}} QR code"),
    ("backup.qr_hint", "Scan each QR on the other device. Every QR can be imported on its own."),
    ("backup.qr_label", "Account transfer QR code"),
    ("backup.same_body", "Up to 8 accounts per QR. Period and algorithm travel with each account."),
    ("backup.same_export", "Show app transfer code"),
    ("backup.same_title", "Transfer to this app"),
    ("backup.skipped", "Skipped {{value}} accounts (invalid record or period is not 30 seconds)"),
    ("backup.skipped.one", "Skipped {{value}} account (invalid record or period is not 30 seconds)"),
    ("backup.title", "Account transfer"),
    ("clear.body", "This deletes the local vault, settings, Cloudflare credentials, logs and the vault key in the system keychain. Cloud data is not deleted. This cannot be undone."),
    ("clear.busy", "Wait for the current cloud sync or import to finish before clearing."),
    ("clear.confirm", "Clear local data"),
    ("clear.failed", "Some local data could not be removed. Check the diagnostic log and try again."),
    ("clear.title", "Clear local data?"),
    ("cloud.accounts", "Accounts"),
    ("cloud.blocked", "Sync blocked"),
    ("cloud.connecting", "Contacting Cloudflare…"),
    ("cloud.days_ago", "{{value}} days ago"),
    ("cloud.days_ago.one", "{{value}} day ago"),
    ("cloud.db", "Database"),
    ("cloud.detail", "Detail"),
    ("cloud.devices", "Devices"),
    ("cloud.elapsed", "{{value}} s elapsed"),
    ("cloud.error", "Cloud sync failed — see details below"),
    ("cloud.hours_ago", "{{value}} hours ago"),
    ("cloud.hours_ago.one", "{{value}} hour ago"),
    ("cloud.import", "Import token"),
    ("cloud.invalid_token", "Token is invalid, or lacks Account Settings: Read and D1: Edit"),
    ("cloud.just_now", "just now"),
    ("cloud.last", "Last sync"),
    ("cloud.minutes_ago", "{{value}} minutes ago"),
    ("cloud.minutes_ago.one", "{{value}} minute ago"),
    ("cloud.mismatch", "The cloud vault belongs to a different vault"),
    ("cloud.never", "Never"),
    ("cloud.no_db", "No matching database found"),
    ("cloud.note", "Secrets are encrypted on this device before they reach your own Cloudflare database."),
    ("cloud.off", "Not configured"),
    ("cloud.offline", "Could not reach Cloudflare"),
    ("cloud.on", "Cloud sync enabled"),
    ("cloud.pending", "Changes pending"),
    ("cloud.quota", "Cloudflare quota exceeded — sync is paused"),
    ("cloud.rate_limited", "Cloudflare rate limit reached — retry shortly"),
    ("cloud.remove", "Remove credentials"),
    ("cloud.remove_note", "This device returns to local-only mode. Cloud data is not deleted."),
    ("cloud.running", "Syncing…"),
    ("cloud.server", "Cloudflare server error — retry shortly"),
    ("cloud.slow", "Cloudflare is slow to answer. The request is still running — you can leave this screen."),
    ("cloud.status", "Sync status"),
    ("cloud.step_account", "Checking the token and account…"),
    ("cloud.step_create", "Creating the database…"),
    ("cloud.step_databases", "Listing D1 databases…"),
    ("cloud.step_devices", "Registering this device…"),
    ("cloud.step_meta", "Writing vault metadata…"),
    ("cloud.step_probe", "Checking database {{value}}…"),
    ("cloud.step_probe_one", "Checking a database…"),
    ("cloud.step_pull", "Downloading changes…"),
    ("cloud.step_purge", "Cleaning up expired items…"),
    ("cloud.step_push", "Uploading changes…"),
    ("cloud.step_schema", "Creating tables…"),
    ("cloud.sync_now", "Sync now"),
    ("cloud.synced", "Up to date"),
    ("cloud.title", "Cloud sync"),
    ("cloud.token", "Cloudflare API token"),
    ("codes.add", "Add account"),
    ("codes.clear_search", "Clear search"),
    ("codes.copied", "Code copied"),
    ("codes.copy_uri", "Copy URI"),
    ("codes.empty", "No accounts yet"),
    ("codes.empty_body", "Add an authenticator secret to see codes here."),
    ("codes.remaining", "{{value}} seconds left"),
    ("codes.remaining.one", "{{value}} second left"),
    ("codes.search", "Search accounts"),
    ("codes.uri_copied", "URI copied"),
    ("common.back", "Back"),
    ("common.cancel", "Cancel"),
    ("common.close", "Close"),
    ("common.delete", "Delete"),
    ("common.edit", "Edit"),
    ("common.save", "Save"),
    ("create.key_failed", "The key could not be stored on this device, so no vault was created"),
    ("edit.title", "Edit account"),
    ("gate.biometric", "Biometric unlock"),
    ("gate.biometric_changed", "Biometric unlock enabled"),
    ("gate.biometric_failed", "Biometric verification failed"),
    ("gate.biometric_note", "This device has a biometric sensor. It is required on every launch; there is no PIN fallback."),
    ("gate.biometric_reason", "open your authenticator vault"),
    ("gate.biometric_unlock_note", "Verify with your face or fingerprint to open the vault."),
    ("gate.change_note", "Enter your current PIN, then choose a new one of 4 to 12 characters."),
    ("gate.clear_local", "Clear local data and start over"),
    ("gate.confirm", "Confirm PIN"),
    ("gate.current", "Current PIN"),
    ("gate.hello", "Windows Hello"),
    ("gate.hello_changed", "Windows Hello unlock enabled"),
    ("gate.hello_failed", "Windows Hello verification failed"),
    ("gate.hello_note", "Windows Hello is set up on this device. It is required on every launch; there is no app PIN fallback."),
    ("gate.hello_unlock_note", "Verify with Windows Hello to open the vault."),
    ("gate.instance_busy", "Another instance is using this vault"),
    ("gate.mismatch", "PINs do not match"),
    ("gate.no_key", "The vault key is missing from the system keystore"),
    ("gate.pin", "PIN"),
    ("gate.pin_changed", "PIN updated"),
    ("gate.pin_error", "Wrong PIN"),
    ("gate.pin_hint", "4 to 12 characters"),
    ("gate.pin_remembered_hint", "PIN remembered — leave empty to unlock"),
    ("gate.pin_unlock_note", "Enter your PIN (4–12 characters) to open the vault."),
    ("gate.remember", "Remember PIN"),
    ("gate.remember_missing", "The remembered PIN is unavailable. Enter your PIN once."),
    ("gate.remember_warning", "Do not use this on a shared device"),
    ("gate.save_failed", "Could not save the gate"),
    ("gate.setup_note", "Choose how this app unlocks. The vault key stays in this device's protected storage and never leaves it. There is no app password."),
    ("gate.setup_required", "Set up this device before opening a vault"),
    ("gate.setup_submit", "Save and continue"),
    ("gate.setup_title", "Set up this device"),
    ("gate.short", "Use 4 to 12 characters"),
    ("gate.start", "Start"),
    ("gate.switch_biometric", "Switch to biometric unlock"),
    ("gate.switch_hello", "Switch to Windows Hello"),
    ("gate.unlock", "Unlock"),
    ("gate.unlock_title", "Unlock the app"),
    ("gate.use_biometric", "Verify with biometrics"),
    ("gate.use_hello", "Verify with Windows Hello"),
    ("google.batch", "Transfer code {{value}} of this export"),
    ("google.body", "Paste a screenshot of Google Authenticator's transfer code. Accounts are shown for review before anything is added."),
    ("google.confirm", "Import accounts"),
    ("google.done", "Imported {{value}} accounts"),
    ("google.done.one", "Imported {{value}} account"),
    ("google.failed", "Could not save the imported accounts"),
    ("google.found", "{{value}} TOTP accounts ready to import"),
    ("google.found.one", "{{value}} TOTP account ready to import"),
    ("google.invalid", "That image is not a Google Authenticator transfer code"),
    ("google.paste", "Paste transfer code screenshot"),
    ("google.skipped", "Skipped {{value}} accounts (HOTP, MD5 or invalid)"),
    ("google.skipped.one", "Skipped {{value}} account (HOTP, MD5 or invalid)"),
    ("google.title", "Import Google accounts"),
    ("google.warning", "A transfer code contains every seed in plain text. Import only on a device you trust, and never share the screenshot."),
    ("nav.codes", "Codes"),
    ("nav.settings", "Settings"),
    ("scan.camera_busy", "The camera is in use or permission was denied. Use an image instead."),
    ("scan.camera_frame", "The camera could not read a frame. Use an image instead."),
    ("scan.capturing", "Capturing the screen…"),
    ("scan.found", "Code found"),
    ("scan.from_screen", "Scan from the screen"),
    ("scan.idle", "Camera ready"),
    ("scan.invalid", "No valid QR code found in that image"),
    ("scan.live", "Looking for a QR code…"),
    ("scan.no_camera", "No camera is available on this device. Use an image instead."),
    ("scan.qr_missing", "No QR image on the clipboard"),
    ("scan.screen_denied", "Screen capture was denied or cancelled."),
    ("scan.screen_failed", "The screen could not be captured. Use an image instead."),
    ("scan.screen_missing", "No QR code was found on the screen."),
    ("scan.screen_retry", "The QR code may be behind this window — moving the window aside and trying again…"),
    ("scan.screen_timeout", "The screen took too long to capture. Try again."),
    ("scan.screen_unavailable", "Screen capture is not available on this device. Use an image instead."),
    ("scan.starting", "Starting camera…"),
    ("scan.title_add", "Scan account QR"),
    ("scan.title_google", "Scan Google transfer"),
    ("scan.title_transfer", "Scan app transfer code"),
    ("settings.about", "About"),
    ("settings.backup", "Account transfer"),
    ("settings.bottom_h", "Bottom bar height"),
    ("settings.bottom_y", "Bottom bar content vertical position"),
    ("settings.clear_data", "Clear local data"),
    ("settings.clear_data_hint", "Removes the local vault, settings, credentials, logs and the system keychain entry. Cloud data stays."),
    ("settings.cloud", "Cloud sync"),
    ("settings.dark", "Dark"),
    ("settings.gate", "App unlock"),
    ("settings.language", "Language"),
    ("settings.language_system", "Follow system"),
    ("settings.layout", "Layout"),
    ("settings.light", "Light"),
    ("settings.local_data", "Local data"),
    ("settings.lock", "Auto-lock"),
    ("settings.lock_minutes", "{{value}} min"),
    ("settings.lock_never", "Never"),
    ("settings.phone_top", "Phone top spacing"),
    ("settings.security", "Security"),
    ("settings.set_pin", "Change PIN"),
    ("settings.system", "Follow system"),
    ("settings.theme", "Appearance"),
    ("settings.trash", "Recycle bin"),
    ("transfer.batch", "Transfer QR {{value}} of this export"),
    ("transfer.body", "Scan or paste a plaintext account transfer code from this app. Accounts are shown for review before anything is added."),
    ("transfer.confirm", "Import accounts"),
    ("transfer.done", "Imported {{value}} accounts"),
    ("transfer.done.one", "Imported {{value}} account"),
    ("transfer.failed", "Could not save the imported accounts"),
    ("transfer.found", "{{value}} accounts ready to import"),
    ("transfer.found.one", "{{value}} account ready to import"),
    ("transfer.invalid", "That image is not this app's transfer code"),
    ("transfer.paste", "Paste transfer code screenshot"),
    ("transfer.skipped", "Skipped {{value}} duplicate accounts"),
    ("transfer.skipped.one", "Skipped {{value}} duplicate account"),
    ("transfer.title", "Import app accounts"),
    ("transfer.warning", "The transfer code contains account secrets in plain text. Import only on a device you trust, and never share the screenshot."),
    ("trash.days", "Days left: {{value}}"),
    ("trash.days.one", "Day left: {{value}}"),
    ("trash.empty", "Deleted accounts stay here for 90 days"),
    ("trash.expired", "Expired — cannot be restored"),
    ("trash.purge", "Delete permanently"),
    ("trash.purge_note", "The secret is erased immediately. Other devices cannot restore it after syncing."),
    ("trash.restore", "Restore"),
    ("trash.title", "Recycle bin"),
    ("undo.action", "Undo"),
    ("undo.delete", "Moved to recycle bin"),
    ("unlock.error", "Wrong PIN/key or damaged vault"),
    ("unlock.legacy", "This vault was created by an older version and cannot be opened here. Clear local data, then import your cloud backup or transfer code."),
    ("uri.note", "This URI contains the seed. Anyone who reads it can generate your codes."),
    ("uri.title", "Copy secret URI"),
    ("vault.save_failed", "Could not save the vault"),
];

const ZH: &[(&str, &str)] = &[
    ("about.body", "离线优先的 TOTP 验证器。数据本地加密；云端同步自托管，只需一个具备 D1 Read/Write 权限的 Cloudflare API Token，即可自动创建数据库，实现云备份和多端同步。"),
    ("add.duplicate", "该密钥已存在"),
    ("add.from_clipboard", "从剪贴板图片识别"),
    ("add.from_file", "选择图片文件"),
    ("add.image_dialog", "无法打开文件选择器，请改用剪贴板图片"),
    ("add.image_too_big", "图片超过 5 MB"),
    ("add.images", "图片"),
    ("add.import_section", "导入"),
    ("add.invalid", "密钥或 URI 无效"),
    ("add.issuer", "服务商"),
    ("add.name", "账号名称"),
    ("add.name_required", "请先填写账号名称"),
    ("add.scan", "用摄像头扫描二维码"),
    ("add.secret", "Base32 密钥或 otpauth 链接"),
    ("add.title", "添加账号"),
    ("app.title", "TOTP 验证器"),
    ("backup.empty", "没有可转移的账号"),
    ("backup.exported", "{{value}} 个账号"),
    ("backup.exported.one", "{{value}} 个账号"),
    ("backup.google_body", "Google 验证器兼容格式（otpauth-migration），每个二维码最多 10 个账号；周期不是 30 秒的账号会被跳过。"),
    ("backup.google_empty", "没有可导出为 Google 格式的账号（周期不是 30 秒或记录无效）"),
    ("backup.google_export", "生成兼容迁移码"),
    ("backup.google_hint", "用支持 Google 转移码的验证器逐张扫描；每张二维码都可以单独导入。"),
    ("backup.google_title", "转移到其他验证器"),
    ("backup.qr_count", "{{value}} 张二维码"),
    ("backup.qr_count.one", "{{value}} 张二维码"),
    ("backup.qr_hint", "在另一台设备上逐张扫描；每张二维码都可以单独导入。"),
    ("backup.qr_label", "账号转移二维码"),
    ("backup.same_body", "每个二维码最多 8 个账号，周期和算法都会一并带走。"),
    ("backup.same_export", "生成本应用迁移码"),
    ("backup.same_title", "转移到本应用"),
    ("backup.skipped", "已跳过 {{value}} 个账号（记录无效或周期不是 30 秒）"),
    ("backup.skipped.one", "已跳过 {{value}} 个账号（记录无效或周期不是 30 秒）"),
    ("backup.title", "账号转移"),
    ("clear.body", "这会删除本机账号库、设置、Cloudflare 凭据、日志以及系统钥匙串里的 vault_key。云端数据不会被删除。此操作无法撤销。"),
    ("clear.busy", "请等待当前云同步或导入完成后再清除。"),
    ("clear.confirm", "清除本机数据"),
    ("clear.failed", "部分本机数据未能删除，请查看诊断日志后重试。"),
    ("clear.title", "清除本机数据？"),
    ("cloud.accounts", "账号数"),
    ("cloud.blocked", "同步被阻止"),
    ("cloud.connecting", "正在连接 Cloudflare…"),
    ("cloud.days_ago", "{{value}} 天前"),
    ("cloud.days_ago.one", "{{value}} 天前"),
    ("cloud.db", "数据库"),
    ("cloud.detail", "详情"),
    ("cloud.devices", "设备数"),
    ("cloud.elapsed", "已用 {{value}} 秒"),
    ("cloud.error", "云同步失败，详见下方信息"),
    ("cloud.hours_ago", "{{value}} 小时前"),
    ("cloud.hours_ago.one", "{{value}} 小时前"),
    ("cloud.import", "导入凭据"),
    ("cloud.invalid_token", "Token 无效，或缺少 Account Settings: Read 与 D1: Edit 权限"),
    ("cloud.just_now", "刚刚"),
    ("cloud.last", "上次同步"),
    ("cloud.minutes_ago", "{{value}} 分钟前"),
    ("cloud.minutes_ago.one", "{{value}} 分钟前"),
    ("cloud.mismatch", "云端密码库属于另一个库"),
    ("cloud.never", "从未"),
    ("cloud.no_db", "没有找到匹配的数据库"),
    ("cloud.note", "密钥在本机加密后才会同步到你自己的 Cloudflare 数据库。"),
    ("cloud.off", "未配置"),
    ("cloud.offline", "无法连接到 Cloudflare"),
    ("cloud.on", "已开启云端同步"),
    ("cloud.pending", "有改动待同步"),
    ("cloud.quota", "Cloudflare 额度已用尽，同步暂停"),
    ("cloud.rate_limited", "已触发 Cloudflare 频率限制，请稍后重试"),
    ("cloud.remove", "删除凭据"),
    ("cloud.remove_note", "本机会回到仅本地模式，云端数据不会被删除。"),
    ("cloud.running", "正在同步…"),
    ("cloud.server", "Cloudflare 服务端错误，请稍后重试"),
    ("cloud.slow", "Cloudflare 响应较慢，请求仍在进行；你可以先离开此页面。"),
    ("cloud.status", "同步状态"),
    ("cloud.step_account", "正在校验 Token 与账号…"),
    ("cloud.step_create", "正在创建数据库…"),
    ("cloud.step_databases", "正在列出 D1 数据库…"),
    ("cloud.step_devices", "正在登记本机…"),
    ("cloud.step_meta", "正在写入密码库元数据…"),
    ("cloud.step_probe", "正在检查数据库 {{value}}…"),
    ("cloud.step_probe_one", "正在检查数据库…"),
    ("cloud.step_pull", "正在下载改动…"),
    ("cloud.step_purge", "正在清理过期条目…"),
    ("cloud.step_push", "正在上传改动…"),
    ("cloud.step_schema", "正在建表…"),
    ("cloud.sync_now", "立即同步"),
    ("cloud.synced", "已同步"),
    ("cloud.title", "云端同步"),
    ("cloud.token", "Cloudflare API Token"),
    ("codes.add", "添加账号"),
    ("codes.clear_search", "清空搜索"),
    ("codes.copied", "验证码已复制"),
    ("codes.copy_uri", "复制 URI"),
    ("codes.empty", "还没有账号"),
    ("codes.empty_body", "添加一个验证器密钥后，验证码会显示在这里。"),
    ("codes.remaining", "{{value}} 秒后更新"),
    ("codes.remaining.one", "{{value}} 秒后更新"),
    ("codes.search", "搜索账号"),
    ("codes.uri_copied", "URI 已复制"),
    ("common.back", "返回"),
    ("common.cancel", "取消"),
    ("common.close", "关闭"),
    ("common.delete", "删除"),
    ("common.edit", "编辑"),
    ("common.save", "保存"),
    ("create.key_failed", "无法在本机保存密钥，未创建密码库"),
    ("edit.title", "编辑账号"),
    ("gate.biometric", "生物识别解锁"),
    ("gate.biometric_changed", "已启用生物识别解锁"),
    ("gate.biometric_failed", "生物识别验证失败"),
    ("gate.biometric_note", "本机已有生物识别设备，每次启动都必须用它验证，不会降级到 PIN 码。"),
    ("gate.biometric_reason", "打开你的身份验证器密码库"),
    ("gate.biometric_unlock_note", "请通过人脸或指纹验证后打开密码库。"),
    ("gate.change_note", "先输入当前 PIN 码，再设置 4 到 12 位的新 PIN 码。"),
    ("gate.clear_local", "清除本机数据并重新开始"),
    ("gate.confirm", "确认 PIN 码"),
    ("gate.current", "当前 PIN 码"),
    ("gate.hello", "Windows Hello"),
    ("gate.hello_changed", "已启用 Windows Hello 解锁"),
    ("gate.hello_failed", "Windows Hello 验证失败"),
    ("gate.hello_note", "此设备已设置 Windows Hello。每次启动都必须验证；没有应用 PIN 作为后备。"),
    ("gate.hello_unlock_note", "使用 Windows Hello 验证以打开密码库。"),
    ("gate.instance_busy", "另一个实例正在使用此密码库"),
    ("gate.mismatch", "两次输入的 PIN 码不一致"),
    ("gate.no_key", "系统钥匙串中缺少密码库密钥"),
    ("gate.pin", "PIN 码"),
    ("gate.pin_changed", "PIN 码已更新"),
    ("gate.pin_error", "PIN 码错误"),
    ("gate.pin_hint", "4 到 12 位字符"),
    ("gate.pin_remembered_hint", "已记住 PIN 码，留空即可解锁"),
    ("gate.pin_unlock_note", "输入 4 到 12 位 PIN 码打开密码库。"),
    ("gate.remember", "记住 PIN 码"),
    ("gate.remember_missing", "记住的 PIN 码不可用，请先输入一次 PIN 码。"),
    ("gate.remember_warning", "共用设备请不要勾选"),
    ("gate.save_failed", "无法保存解锁设置"),
    ("gate.setup_note", "选择打开本应用时的验证方式。密码库密钥保存在本机的受保护存储里，不会离开这台设备；应用本身没有口令。"),
    ("gate.setup_required", "请先设置本机解锁方式"),
    ("gate.setup_submit", "保存并继续"),
    ("gate.setup_title", "设置本机解锁方式"),
    ("gate.short", "请输入 4 到 12 位字符"),
    ("gate.start", "开始使用"),
    ("gate.switch_biometric", "改用生物识别解锁"),
    ("gate.switch_hello", "切换到 Windows Hello"),
    ("gate.unlock", "解锁"),
    ("gate.unlock_title", "解锁应用"),
    ("gate.use_biometric", "使用生物识别验证"),
    ("gate.use_hello", "使用 Windows Hello 验证"),
    ("google.batch", "本次导出的第 {{value}} 张转移码"),
    ("google.body", "粘贴 Google 验证器转移码的截图。账号会先列出供确认，确认后才会写入密码库。"),
    ("google.confirm", "导入账号"),
    ("google.done", "已导入 {{value}} 个账号"),
    ("google.done.one", "已导入 {{value}} 个账号"),
    ("google.failed", "导入的账号无法保存"),
    ("google.found", "有 {{value}} 个 TOTP 账号可以导入"),
    ("google.found.one", "有 {{value}} 个 TOTP 账号可以导入"),
    ("google.invalid", "这张图不是 Google 验证器转移码"),
    ("google.paste", "粘贴转移码截图"),
    ("google.skipped", "已跳过 {{value}} 个账号（HOTP、MD5 或无效）"),
    ("google.skipped.one", "已跳过 {{value}} 个账号（HOTP、MD5 或无效）"),
    ("google.title", "导入 Google 账号"),
    ("google.warning", "转移码里包含所有种子的明文。请只在可信设备上导入，不要把截图发给任何人。"),
    ("nav.codes", "验证码"),
    ("nav.settings", "设置"),
    ("scan.camera_busy", "摄像头被占用或没有权限，请改用图片识别。"),
    ("scan.camera_frame", "摄像头无法读取画面，请改用图片识别。"),
    ("scan.capturing", "正在截取屏幕…"),
    ("scan.found", "已识别二维码"),
    ("scan.from_screen", "从屏幕截图识别"),
    ("scan.idle", "摄像头就绪"),
    ("scan.invalid", "图片中没有有效的二维码"),
    ("scan.live", "正在寻找二维码…"),
    ("scan.no_camera", "此设备没有可用的摄像头，请改用图片识别。"),
    ("scan.qr_missing", "剪贴板中没有二维码图片"),
    ("scan.screen_denied", "屏幕截取被拒绝或已取消。"),
    ("scan.screen_failed", "无法截取屏幕，请改用图片识别。"),
    ("scan.screen_missing", "屏幕上没有找到二维码。"),
    ("scan.screen_retry", "二维码可能被本窗口挡住，正在移开窗口重试…"),
    ("scan.screen_timeout", "屏幕截取超时，请重试。"),
    ("scan.screen_unavailable", "此设备无法截取屏幕，请改用图片识别。"),
    ("scan.starting", "正在启动摄像头…"),
    ("scan.title_add", "扫描账号二维码"),
    ("scan.title_google", "扫描 Google 转移码"),
    ("scan.title_transfer", "扫描本应用转移码"),
    ("settings.about", "关于"),
    ("settings.backup", "账号转移"),
    ("settings.bottom_h", "底部栏高度设置"),
    ("settings.bottom_y", "底部栏内容垂直位置"),
    ("settings.clear_data", "清除本机数据"),
    ("settings.clear_data_hint", "删除本机账号库、设置、凭据、日志和系统钥匙串条目；云端数据保留。"),
    ("settings.cloud", "云端同步"),
    ("settings.dark", "深色"),
    ("settings.gate", "应用解锁方式"),
    ("settings.language", "语言"),
    ("settings.language_system", "跟随系统"),
    ("settings.layout", "界面布局"),
    ("settings.light", "浅色"),
    ("settings.local_data", "本机数据"),
    ("settings.lock", "自动锁定"),
    ("settings.lock_minutes", "{{value}} 分钟"),
    ("settings.lock_never", "不锁定"),
    ("settings.phone_top", "手机顶部间距"),
    ("settings.security", "安全"),
    ("settings.set_pin", "修改 PIN 码"),
    ("settings.system", "跟随系统"),
    ("settings.theme", "外观"),
    ("settings.trash", "回收站"),
    ("transfer.batch", "本次导出的第 {{value}} 张转移码"),
    ("transfer.body", "扫描或粘贴本应用生成的明文账号转移码。账号会先列出供确认，确认后才会写入密码库。"),
    ("transfer.confirm", "导入账号"),
    ("transfer.done", "已导入 {{value}} 个账号"),
    ("transfer.done.one", "已导入 {{value}} 个账号"),
    ("transfer.failed", "导入的账号无法保存"),
    ("transfer.found", "有 {{value}} 个账号可以导入"),
    ("transfer.found.one", "有 {{value}} 个账号可以导入"),
    ("transfer.invalid", "这张图不是本应用的转移码"),
    ("transfer.paste", "粘贴转移码截图"),
    ("transfer.skipped", "已跳过 {{value}} 个重复账号"),
    ("transfer.skipped.one", "已跳过 {{value}} 个重复账号"),
    ("transfer.title", "导入本应用账号"),
    ("transfer.warning", "转移码里包含账号密钥的明文。请只在可信设备上导入，不要把截图发给任何人。"),
    ("trash.days", "剩余 {{value}} 天"),
    ("trash.days.one", "剩余 {{value}} 天"),
    ("trash.empty", "删除的账号会在这里保留 90 天"),
    ("trash.expired", "已过期，无法恢复"),
    ("trash.purge", "彻底删除"),
    ("trash.purge_note", "密钥将被立即清除，其他设备同步后也无法恢复。"),
    ("trash.restore", "恢复"),
    ("trash.title", "回收站"),
    ("undo.action", "撤销"),
    ("undo.delete", "已移入回收站"),
    ("unlock.error", "PIN/密钥错误或文件损坏"),
    ("unlock.legacy", "这个密码库由旧版本创建，当前版本无法打开。请清除本机数据，再从云端备份或转移码重新导入。"),
    ("uri.note", "此 URI 包含密钥；任何看到它的人都能生成你的验证码。"),
    ("uri.title", "复制密钥 URI"),
    ("vault.save_failed", "无法保存密码库"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(i) = rest.find("{{") {
            rest = &rest[i + 2..];
            let Some(end) = rest.find("}}") else { break };
            out.push(&rest[..end]);
            rest = &rest[end + 2..];
        }
        out
    }

    /// A locale that silently falls back to English looks translated in review but
    /// is not: every shipped table must cover the whole catalogue, with the same
    /// interpolation placeholders and no duplicate keys.
    #[test]
    fn every_locale_covers_the_english_catalogue() {
        for (n, table) in [ZH, DE, EL, ES, FR, IT, HI, ZHT].into_iter().enumerate() {
            let lang = TAGS[n + 1];
            assert!(!table.is_empty(), "{lang} has no translations");
            for (key, value) in EN {
                let got = table.iter().find(|(k, _)| k == key);
                assert!(got.is_some(), "{lang} is missing `{key}`");
                assert_eq!(
                    placeholders(got.unwrap().1),
                    placeholders(value),
                    "{lang} has different placeholders for `{key}`"
                );
            }
            for (key, _) in table {
                assert!(
                    EN.iter().any(|(k, _)| k == key),
                    "{lang} has an unknown key `{key}`"
                );
                assert_eq!(
                    table.iter().filter(|(k, _)| k == key).count(),
                    1,
                    "{lang} has duplicate `{key}`"
                );
            }
        }
    }

    #[test]
    fn no_catalogue_entry_ships_empty_text() {
        for (key, value) in [EN, ZH, DE, EL, ES, FR, IT, HI, ZHT].into_iter().flatten() {
            assert!(!value.trim().is_empty(), "`{key}` has empty text");
        }
    }

    /// Counted keys keep their singular next to the base key so the guard test above
    /// checks both. A `.one` without a base would be a typo that never renders.
    #[test]
    fn every_singular_has_its_plural() {
        for (key, _) in EN.iter().filter(|(k, _)| k.ends_with(".one")) {
            let base = key.trim_end_matches(".one");
            assert!(
                EN.iter().any(|(k, _)| *k == base),
                "`{key}` has no base key"
            );
        }
    }

    #[test]
    fn counted_text_uses_the_singular_only_for_one() {
        set_locale(0);
        assert_eq!(plural!("backup.exported", 1), "1 account");
        assert_eq!(plural!("backup.exported", 2), "2 accounts");
        assert_eq!(plural!("backup.exported", 0), "0 accounts");
        assert_eq!(plural!("trash.days", 1), "Day left: 1");
    }

    /// CLDR: English/German/Greek/Spanish/Italian use the singular only for 1;
    /// French and Hindi also for 0; Chinese has one written form.
    #[test]
    fn plural_categories_follow_cldr() {
        set_locale(0);
        assert_eq!(plural!("backup.exported", 0), "0 accounts");
        assert_eq!(plural!("backup.exported", 1), "1 account");
        assert_eq!(plural!("backup.exported", 2), "2 accounts");

        set_locale(5); // fr
        assert_eq!(plural!("backup.exported", 0), "0 compte");
        assert_eq!(plural!("backup.exported", 1), "1 compte");
        assert_eq!(plural!("backup.exported", 2), "2 comptes");

        set_locale(7); // hi
        assert_eq!(plural!("backup.exported", 0), "0 खाता");
        assert_eq!(plural!("backup.exported", 2), "2 खाते");

        set_locale(1); // zh
        assert_eq!(plural!("backup.exported", 0), "0 个账号");
        assert_eq!(plural!("backup.exported", 1), "1 个账号");
        set_locale(0);
    }

    #[test]
    fn numbers_group_by_locale() {
        set_locale(0);
        assert_eq!(number(1_234_567), "1,234,567");
        set_locale(1);
        assert_eq!(number(1_234_567), "1,234,567");
        set_locale(2);
        assert_eq!(number(1_234_567), "1.234.567");
        set_locale(5);
        assert_eq!(number(1_234_567), "1\u{202f}234\u{202f}567");
        set_locale(7);
        assert_eq!(number(1_234_567), "12,34,567");
        set_locale(8);
        assert_eq!(number(1_234_567), "1,234,567");
        set_locale(0);
        assert_eq!(number(-1_234), "-1,234");
        assert_eq!(number(0), "0");
    }

    #[test]
    fn relative_time_steps_up_to_hours_and_days() {
        set_locale(0);
        assert_eq!(relative_time(30_000), "just now");
        assert_eq!(relative_time(60_000), "1 minute ago");
        assert_eq!(relative_time(5 * 60_000), "5 minutes ago");
        assert_eq!(relative_time(90 * 60_000), "1 hour ago");
        assert_eq!(relative_time(25 * 3_600_000), "1 day ago");
        assert_eq!(relative_time(3 * 86_400_000), "3 days ago");

        set_locale(5); // fr: 1 is singular, 2 is plural
        assert_eq!(relative_time(60_000), "il y a 1 minute");
        assert_eq!(relative_time(120_000), "il y a 2 minutes");
        set_locale(0);
    }

    #[test]
    fn locale_tags_normalise_to_indexes() {
        assert_eq!(index_of("en-US"), Some(0));
        assert_eq!(index_of("zh-Hans-CN"), Some(1));
        assert_eq!(index_of("zh-SG"), Some(1));
        assert_eq!(index_of("de_DE.UTF-8"), Some(2));
        assert_eq!(index_of("el_GR@euro"), Some(3));
        assert_eq!(index_of("hi-IN"), Some(7));
        // Traditional Chinese is a separate catalogue, not a region of Simplified.
        assert_eq!(index_of("zh-Hant"), Some(8));
        assert_eq!(index_of("zh-TW"), Some(8));
        assert_eq!(index_of("zh-HK"), Some(8));
        assert_eq!(index_of("zh-MO"), Some(8));
        assert_eq!(index_of("C"), None);
        assert_eq!(index_of("pt-BR"), None);
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src") {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    /// A typo in `i18n::t("...")` silently renders the key itself. Scanning the crate's
    /// own sources makes that a test failure instead of a user-visible one.
    #[test]
    fn every_call_site_key_exists_in_the_catalogue() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&root, &mut files);
        let mut checked = 0usize;
        for path in files {
            // The catalogue file defines the keys and its docs quote the lookup syntax.
            if path
                .file_name()
                .is_some_and(|name| name == "i18n.rs" || name == "i18n_tables.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for needle in ["i18n::t(\"", "i18n::f(\"", "i18n::plural!(\""] {
                let mut rest = text.as_str();
                while let Some(at) = rest.find(needle) {
                    rest = &rest[at + needle.len()..];
                    let end = rest.find('"').expect("unterminated key");
                    let key = &rest[..end];
                    assert!(
                        EN.iter().any(|(k, _)| *k == key),
                        "{}: unknown key `{key}`",
                        path.display()
                    );
                    if needle.contains("plural") {
                        let one = format!("{key}.one");
                        assert!(
                            EN.iter().any(|(k, _)| *k == one),
                            "{}: `plural!` needs `{one}`",
                            path.display()
                        );
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "only {checked} call sites scanned");
    }

    /// `lookup` is a binary search, so every table must stay sorted by key. A new key
    /// inserted in the wrong place would silently render the key itself.
    #[test]
    fn every_table_is_sorted_for_binary_search() {
        let tables: &[(&str, &[(&str, &str)])] = &[
            ("EN", EN),
            ("ZH", ZH),
            ("DE", DE),
            ("EL", EL),
            ("ES", ES),
            ("FR", FR),
            ("IT", IT),
            ("HI", HI),
            ("ZHT", ZHT),
        ];
        for &(name, table) in tables {
            for pair in table.windows(2) {
                assert!(
                    pair[0].0 < pair[1].0,
                    "{name} is not sorted: `{}` before `{}`",
                    pair[0].0,
                    pair[1].0
                );
            }
            for &(key, value) in table {
                assert_eq!(lookup(table, key), Some(value), "{name}: `{key}`");
            }
        }
    }

    /// The inverse of the call-site test: a key nothing renders is dead weight and
    /// drifts out of date (the 17 removed in the P0 pass were all caught this way).
    #[test]
    fn every_catalogue_key_is_referenced_by_the_ui() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&root, &mut files);
        let mut sources = String::new();
        for path in files {
            if path
                .file_name()
                .is_some_and(|name| name == "i18n_tables.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            if path.file_name().is_some_and(|name| name == "i18n.rs") {
                // Keep the helpers and tests, drop the EN/ZH tables: every key appears
                // there by definition and would look used.
                let mut in_table = false;
                for line in text.lines() {
                    if line.starts_with("const EN:") || line.starts_with("const ZH:") {
                        in_table = true;
                    }
                    if !in_table {
                        sources.push_str(line);
                        sources.push('\n');
                    }
                    if in_table && line.trim() == "];" {
                        in_table = false;
                    }
                }
            } else {
                sources.push_str(&text);
                sources.push('\n');
            }
        }
        for (key, _) in EN {
            // `.one` keys are built by `plural!` with `concat!`, never written literally.
            if key.ends_with(".one") {
                continue;
            }
            assert!(
                sources.contains(&format!("\"{key}\"")),
                "`{key}` is never referenced"
            );
        }
    }

    #[test]
    fn pseudo_text_is_expanded() {
        let _pseudo = pseudo::enable();
        let text = t("settings.language");
        let real = EN
            .iter()
            .find(|(key, _)| *key == "settings.language")
            .unwrap()
            .1;
        assert!(text.starts_with("[!! ") && text.ends_with(" !!]"), "{text}");
        assert!(text.len() > real.len(), "{text}");
    }
}
