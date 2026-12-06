//! TOTP Vault v1.0 — a phone-shaped Rune application.
//!
//! Pure view, explicit state. The vault is offline-complete: no Cloudflare credentials means
//! every local feature works. Sync is opt-in and only ever moves ciphertext.

// Deny, not forbid: four audited islands opt in to `unsafe` with `#[allow(unsafe_code)]` —
// `android_jni` (the `JavaVM`/`Application` handles only `JNI_OnLoad` provides), `ios_host`
// (UIKit scene lifecycle), the iOS AVFoundation camera bridge in `camera`, and the
// LocalAuthentication calls in `gate::platform::apple`. Every other module is safe code.
#![deny(unsafe_code)]

#[cfg(target_os = "android")]
#[doc(hidden)]
pub mod android_jni;
mod camera;
mod cloud;
mod diag;
mod gate;
mod i18n;
#[cfg(target_os = "ios")]
mod ios_host;
mod keystore;
mod model;
mod prefs;
mod screen;
mod theme;
mod ui;
mod view;

use rune::{App, AppSpec, Key, KeyEvent, Tx, WindowOptions};

use model::{Screen, State, PHONE_H, PHONE_W, TITLEBAR_H};

fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let import = s.take_import_result(tx);
    let sync = s.take_sync_result(tx);
    let scan = s.take_scan_result(tx);
    let image = s.take_add_image_result(tx);
    let started = s.poll_scan_started();
    let ticked = s.tick(clock, tx);
    import || sync || scan || image || started || ticked
}

/// returning to the window is a sync trigger, throttled inside the model so
/// alt-tabbing never turns into a request loop. Focus loss is ignored. On a
/// phone that locked on the way out, the same focus gain re-asks the biometric
/// gate: the app is active by then, so the system prompt can open.
fn on_focus(s: &mut State, focused: bool, tx: &mut Tx) {
    if !focused {
        return;
    }
    let mut changed = false;
    if s.resume_gate_unlock() {
        tx.instant();
        changed = true;
    }
    if s.sync_after_focus(tx.clock()) {
        tx.instant();
        changed = true;
    }
    if changed {
        // This update came from the focus callback, not from a display-link tick.
        // On iOS the link rests between frames, so the commit above would sit
        // undrawn until the next touch (a successful Face ID unlock appeared to
        // need a tap before it showed the codes). Wake the host so it starts the
        // link and presents the frame this callback just built.
        if let Some(window) = &s.window {
            window.wake();
        }
    }
}

/// A phone with a biometric gate locks the moment its window leaves the screen.
/// On iOS and Android that is the app going to the background; desktop windows
/// keep their idle timer because `requires_immediate_lock` is mobile-only.
fn on_visibility(s: &mut State, visible: bool, tx: &mut Tx) {
    if !visible && s.lock_on_leaving_foreground(tx.clock()) {
        tx.instant();
    }
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Escape => {
            if s.set_pin_open {
                s.close_pin_sheet();
            } else if s.menu_key.is_some() {
                s.menu_key = None;
            } else if !s.search.text.is_empty() && s.screen == Screen::Codes {
                s.search = rune::TextEdit::new("");
            } else if s.confirm_purge.is_some() {
                s.confirm_purge = None;
            } else if s.screen != Screen::Codes && s.screen != Screen::Unlock {
                s.back();
            } else {
                return false;
            }
            true
        }
        Key::Text(t) if t == "/" && s.screen == Screen::Codes => {
            tx.focus("codes/search-input", true);
            true
        }
        Key::Left | Key::Right
            if s.screen == Screen::Backup
                && (s.transfer_qr_frames.len() > 1 || s.google_export.batches.len() > 1) =>
        {
            let dir = if matches!(ev.key, Key::Left) { -1 } else { 1 };
            if s.transfer_qr_frames.len() > 1 {
                s.step_transfer_qr(dir);
            } else {
                s.step_google_export_qr(dir);
            }
            true
        }
        _ => false,
    }
}

/// The app entry point. The desktop binary calls it from `main`; on Android the Rune host
/// calls it from `JNI_OnLoad` once `RuneView` exists (see `rune::android_main!` below).
pub fn start() {
    // 应用图标随二进制嵌入：Linux 的窗口/任务栏、Windows 的窗口、macOS 的 Dock 都由它绘制。
    // 安装包里的 .desktop/APK/.app/exe 资源各自再带同一套图；移动端这里是空操作。
    rune::set_app_id("totp-vault");
    let _ = rune::set_app_icon(include_bytes!("../assets/icons/png/totp-vault-512.png").to_vec());

    let app = app();
    // iOS 26 only accepts the scene lifecycle; the host in src/ios_host.rs embeds the same
    // app through `rune::ios::view_app`. Every other target uses Rune's own host.
    #[cfg(target_os = "ios")]
    ios_host::run(app);
    #[cfg(not(target_os = "ios"))]
    app.run();
}

/// Builds the configured app. Shared by every host.
fn app() -> App<State> {
    // 字体全部随应用打包：Inter（拉丁）+ 全量 Noto Sans CJK SC（汉字/标点）+ Noto Sans
    // Devanagari（印地语）。AppSpec::fonts 会替换内置字体而非追加，所以三个 Inter face
    // 必须一并带上；families 仍是 ("Inter", "ui-monospace")，拉丁走 Inter，CJK 自动回退到
    // 内嵌的 SC face，Devanagari 由 setup 里的 set_script_fonts 指到内嵌字体。
    // 这样不依赖任何端上的系统字体：Linux/Windows/macOS/iOS/Web 渲染一致。
    let spec = AppSpec::<State> {
        fonts: FONTS,
        scenes: SCENES,
        poll: Some(poll),
        on_key: Some(on_key),
        setup: Some(|s: &mut State, waker| {
            // Hindi is Devanagari, which Inter does not cover. Point the script at the
            // embedded face so Windows and other hosts never depend on a system font.
            rune::text::set_script_fonts([(b"Deva", "Noto Sans Devanagari")]);
            // Every off-thread job wakes the window once when its answer lands.
            s.import_latest.set_waker(waker.clone());
            s.sync_latest.set_waker(waker.clone());
            s.add_image_latest.set_waker(waker.clone());
            s.scan.latest.set_waker(waker);
        }),
        ..AppSpec::new(
            "TOTP Vault",
            (PHONE_W, PHONE_H + TITLEBAR_H),
            State::new,
            view::view,
        )
    };
    let app = App::new(spec)
        .centered()
        // Rune draws the titlebar and its close button over the view instead of the native
        // one. Winit's client-side frame ignores `resizable: false` on Linux and still draws a
        // working maximize button; Rune's own frame only draws the buttons the window can do.
        .titlebar(rune::Titlebar::new(TITLEBAR_H))
        .on_close(|s: &mut State, _tx: &mut Tx| {
            s.stop_scan();
            // Break the state -> window -> state cycle the screen scan needs while it runs.
            s.window = None;
        })
        .on_focus(on_focus)
        .on_visibility(on_visibility)
        .window_options(WindowOptions {
            resizable: false,
            ..Default::default()
        });
    // Startup IO belongs in on_ready, which headless snapshots skip. This keeps
    // fixture scenes from ever touching the real vault or its local key store.
    let handle = app.handle();
    let app = app.on_ready(move |_| {
        let handle = handle.clone();
        let window_handle = handle.clone();
        handle.update(move |s, tx| {
            s.camera_allowed = true; // only the live window may open a real camera
            s.screen_allowed = true; // ...and take a full-screen shot for a QR scan
            s.window = Some(window_handle.clone());
            s.save_prefs(); // persist a freshly generated sync device id
            s.refresh_remember_ready(); // the "remembered" line needs the real marker
            s.try_gate_unlock();
            tx.instant();
        });
        // Rune's first frame is on screen; reveal it.
        #[cfg(target_os = "ios")]
        crate::ios_host::hide_splash();
    });
    app
}

// Android exports `JNI_OnLoad` from `android_jni` (it remembers the VM for the Keystore and
// then calls Rune's host); desktop and the other targets need nothing here.

/// 随应用打包的字体（替换 Rune 内置字体）：三个 Inter face 覆盖拉丁/希腊/西里尔，
/// 全量 Noto Sans CJK SC 覆盖九语文案里的汉字与 CJK 标点（繁體中文复用同一 face：字符全
/// 覆盖，仅区域字形随 SC），Noto Sans Devanagari 覆盖印地语。用 include_bytes! 嵌入，
/// 渲染不再依赖任何平台的系统字体或 fontconfig 回退。
const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/Inter-Regular.ttf"),
    include_bytes!("../assets/Inter-Medium.ttf"),
    include_bytes!("../assets/Inter-SemiBold.ttf"),
    include_bytes!("../assets/NotoSansCJKsc-Regular.otf"),
    include_bytes!("../assets/NotoSansDevanagari-Regular.ttf"),
];

type Scene = (&'static str, fn(&mut State));

const SCENES: &[Scene] = &[
    ("unlock", scene_unlock),
    ("unlock-remember", scene_unlock_remember),
    ("unlock-biometric", scene_unlock_biometric),
    ("unlock-de", scene_unlock_de),
    ("unlock-el", scene_unlock_el),
    ("unlock-es", scene_unlock_es),
    ("unlock-fr", scene_unlock_fr),
    ("unlock-it", scene_unlock_it),
    ("unlock-hi", scene_unlock_hi),
    ("unlock-zht", scene_unlock_zht),
    ("unlock-zh", scene_unlock_zh),
    ("create", scene_create),
    ("codes", scene_codes),
    ("codes-empty", scene_codes_empty),
    ("codes-search", scene_codes_search),
    ("codes-menu", scene_codes_menu),
    ("codes-swiped", scene_codes_swiped),
    ("codes-uri-sheet", scene_codes_uri_sheet),
    ("codes-uri-sheet-zh", scene_codes_uri_sheet_zh),
    ("add", scene_add),
    ("add-screen-scan", scene_add_screen_scan),
    ("edit", scene_edit),
    ("settings", scene_settings),
    ("settings-hi", scene_settings_hi),
    ("settings-zht", scene_settings_zht),
    ("pin-sheet", scene_pin_sheet),
    ("pin-sheet-biometric", scene_pin_sheet_biometric),
    ("settings-lock-open", scene_settings_lock_open),
    ("settings-lang-open", scene_settings_lang_open),
    ("settings-mobile", scene_settings_mobile),
    ("settings-biometric", scene_settings_biometric),
    ("trash", scene_trash),
    ("cloud-off", scene_cloud_off),
    ("cloud-error", scene_cloud_error),
    ("cloud-importing", scene_cloud_importing),
    ("cloud-on", scene_cloud_on),
    ("cloud-on-hi", scene_cloud_on_hi),
    ("cloud-blocked", scene_cloud_blocked),
    ("cloud-syncing", scene_cloud_syncing),
    ("backup", scene_backup),
    ("backup-hi", scene_backup_hi),
    ("backup-zht", scene_backup_zht),
    ("backup-qr-multi", scene_backup_qr_multi),
    ("backup-google", scene_backup_google),
    ("google-import", scene_google_import),
    ("google-import-preview", scene_google_import_preview),
    ("transfer-import", scene_transfer_import),
    ("transfer-import-preview", scene_transfer_import_preview),
    ("scan-add", scene_scan_add),
    ("scan-google", scene_scan_google),
    ("scan-transfer", scene_scan_transfer),
    ("about", scene_about),
    ("about-hi", scene_about_hi),
    ("about-zht", scene_about_zht),
    ("sync-idle", scene_sync_idle),
    ("sync-pending", scene_sync_pending),
    ("sync-conflict", scene_sync_conflict),
    ("sync-offline", scene_sync_offline),
    ("zh-cn", scene_zh),
    ("de", scene_de),
    ("el", scene_el),
    ("es", scene_es),
    ("fr", scene_fr),
    ("it", scene_it),
    ("hi", scene_hi),
    ("zht", scene_zht),
];

fn gate_config(s: &mut State, kind: crate::gate::GateKind) {
    s.gate_config = Some(crate::gate::GateConfig {
        kind,
        salt: String::new(),
        hash: String::new(),
    });
}

fn scene_unlock(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Unlock;
    s.vault = None;
    s.entries.clear();
    s.auth_error = None;
    // Fixtures must not inherit the developer machine's remembered-PIN preference.
    s.remember_pin = false;
    s.remember_ready = false;
    gate_config(s, crate::gate::GateKind::Pin);
}

fn scene_unlock_biometric(s: &mut State) {
    scene_unlock(s);
    gate_config(s, crate::gate::GateKind::Biometric);
}

/// The unlock page with "remember PIN" ticked and its marker present: the field
/// shows the hint and is display-only.
fn scene_unlock_remember(s: &mut State) {
    scene_unlock(s);
    s.remember_pin = true;
    s.remember_ready = true;
}

fn scene_create(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Unlock;
    s.creating = true;
    s.gate_config = None;
    s.auth_error = None;
    s.set_pin_open = false;
}

fn scene_codes(s: &mut State) {
    *s = State::with_fixtures();
}

fn scene_codes_empty(s: &mut State) {
    scene_codes(s);
    s.entries.clear();
}

fn scene_codes_search(s: &mut State) {
    scene_codes(s);
    s.search = rune::TextEdit::new("git");
}

fn scene_codes_menu(s: &mut State) {
    scene_codes(s);
    s.menu_key = Some(s.entries[0].key.clone());
}

fn scene_codes_swiped(s: &mut State) {
    scene_codes(s);
    s.swipe = Some(model::Swipe {
        key: s.entries[0].key.clone(),
        at: -model::Swipe::REVEAL,
    });
}

fn scene_codes_uri_sheet(s: &mut State) {
    scene_codes(s);
    i18n::set_locale(0);
    s.locale = 0;
    s.confirm_uri = Some(s.entries[0].key.clone());
}

fn scene_codes_uri_sheet_zh(s: &mut State) {
    scene_codes_uri_sheet(s);
    i18n::set_locale(1);
    s.locale = 1;
}

fn scene_add(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Add;
}

/// The add form while the automatic screen scan is running.
fn scene_add_screen_scan(s: &mut State) {
    scene_add(s);
    s.scan.phase = crate::model::ScanPhase::Capturing;
}

fn scene_edit(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Edit;
    s.edit_key = Some(s.entries[0].key.clone());
    s.add.fill(&s.entries[0].plain);
}

fn scene_settings(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Settings;
    // A configured gate is the shipped default; its trade-off note stays visible.
}

fn scene_settings_hi(s: &mut State) {
    scene_locale(s, 7);
    s.screen = Screen::Settings;
    s.lang_open = true;
}

fn scene_settings_zht(s: &mut State) {
    scene_locale(s, 8);
    s.screen = Screen::Settings;
    s.lang_open = true;
}

fn scene_pin_sheet(s: &mut State) {
    scene_settings(s);
    gate_config(s, crate::gate::GateKind::Pin);
    s.set_pin_open = true;
    s.gate_current = rune::TextEdit::new("123456");
    s.gate_pin = rune::TextEdit::new("654321");
    s.gate_confirm = rune::TextEdit::new("65432");
    s.auth_error = Some("gate.mismatch");
}

fn scene_pin_sheet_biometric(s: &mut State) {
    scene_settings(s);
    gate_config(s, crate::gate::GateKind::Biometric);
    s.set_pin_open = true;
}

fn scene_settings_lock_open(s: &mut State) {
    scene_settings(s);
    s.lock_open = true;
}

fn scene_settings_lang_open(s: &mut State) {
    scene_settings(s);
    s.lang_open = true;
}

/// The phone-only layout row and status-bar band, shown on a desktop host so the
/// mobile state can be screenshotted without a device.
fn scene_settings_mobile(s: &mut State) {
    scene_settings(s);
    s.mobile = true;
    s.prefs.phone_top_pad = crate::prefs::DEFAULT_PHONE_TOP_PAD;
}

/// Settings on a phone whose gate is biometric: auto-lock is stated, not pickable.
fn scene_settings_biometric(s: &mut State) {
    scene_settings_mobile(s);
    gate_config(s, crate::gate::GateKind::Biometric);
    s.auto_lock_min = crate::prefs::AUTO_LOCK_IMMEDIATE;
    s.prefs.auto_lock_min = crate::prefs::AUTO_LOCK_IMMEDIATE;
}

fn scene_trash(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Trash;
    s.entries[1].state = model::EntryState::Trashed;
    s.entries[1].deleted_at = model::now_ms() - 3 * 86_400_000;
    // Already past the 90-day window: a permanent marker, not a trash row.
    s.entries[2].state = model::EntryState::Purged;
    s.entries[2].deleted_at = model::now_ms() - 91 * 86_400_000;
    s.entries[2].purged_at = s.entries[2].deleted_at + model::TRASH_TTL_MS;
    s.entries[2].plain = totpvault_vault::v2::PlainRecord::default();
}

fn scene_cloud_off(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Cloud;
}

fn scene_cloud_error(s: &mut State) {
    scene_cloud_off(s);
    s.sync_error = Some("cloud.invalid_token");
    s.error_detail = Some("GET /accounts: forbidden: token lacks the required permission".into());
}

fn scene_cloud_on(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Cloud;
    s.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
    s.last_sync_ms = model::now_ms() - 120_000;
    s.device_count = 3;
}

fn scene_cloud_blocked(s: &mut State) {
    scene_cloud_on(s);
    s.sync = model::SyncState::Blocked;
}

/// Import in flight: the progress card stands in for the old silent freeze.
fn scene_cloud_importing(s: &mut State) {
    scene_cloud_off(s);
    s.cloud_token = rune::TextEdit::new("cf-token-fixture");
    s.cloud_busy = true;
    start_progress(s, crate::cloud::stage::PROBE, 2, 5, 9);
}

/// "Sync now" in flight on a linked vault, past the slow threshold.
fn scene_cloud_syncing(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.screen = Screen::Cloud;
    s.last_sync_ms = model::now_ms() - 120_000;
    s.device_count = 3;
    s.sync = model::SyncState::Running;
    start_progress(s, crate::cloud::stage::PUSH, 0, 0, 14);
}

/// A fixture progress handle, so headless scenes show the same card a real job produces.
fn start_progress(s: &mut State, stage: u8, index: u8, total: u8, elapsed_secs: i64) {
    let progress = crate::cloud::Progress::new();
    progress.set_counted(stage, index, total);
    s.net_progress = Some(progress);
    s.net_step = (stage, index, total);
    s.net_started_ms = model::now_ms() - elapsed_secs * 1000;
}

fn scene_backup(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Backup;
    s.build_transfer_export();
}

fn scene_backup_qr_multi(s: &mut State) {
    scene_backup(s);
    // Nine active accounts force two same-app symbols, so the pager is visible.
    const EXTRA: [&str; 6] = [
        "KRSXG5CTMVRXEZLUKRSXG5CTMVRXEZLU",
        "ONSWG4TFOQYTEMZUGU3DOOBZONSWG4TF",
        "NB2HI4B2F4XWK6DBNVSXG4TFOQYTEMZU",
        "NBSWY3DPEB3W64TMMQXC2LTPN5XGQZLS",
        "N5XC2LTPN5XGQZLSNBSWY3DPEB3W64TM",
        "NZXW6ZTFOJUXGIDUNBSWY3DPEHPK3PXP",
    ];
    for (i, secret) in EXTRA.iter().enumerate() {
        s.entries.push(model::Entry {
            key: totpvault_vault::v2::account_key(secret),
            rev: 1,
            hlc: totpvault_sync::Hlc {
                wall: 1_700_000_000_000,
                ctr: i as u32,
                dev: "fixture".into(),
            },
            base_hlc: None,
            state: model::EntryState::Active,
            deleted_at: 0,
            purged_at: 0,
            dirty: false,
            max_seen_hlc: None,
            force: false,
            plain: totpvault_vault::v2::PlainRecord {
                name: format!("extra{i}@example.com"),
                issuer: "Example".into(),
                secret: (*secret).into(),
                digits: 6,
                period: 30,
                algorithm: "SHA1".into(),
            },
        });
    }
    s.build_transfer_export();
}

fn scene_backup_google(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Backup;
    s.build_google_export();
}

/// A published Google Authenticator migration payload (three accounts), used to
/// exercise the preview/confirm UI without a clipboard or camera.
const GOOGLE_SAMPLE_URI: &str = "otpauth-migration://offline?data=CjEKCkhlbGxvId6tvu8SGEV4YW1wbGU6YWxpY2VAZ29vZ2xlLmNvbRoHRXhhbXBsZTAC";

fn scene_google_import(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::ImportGoogle;
}

fn scene_google_import_preview(s: &mut State) {
    scene_google_import(s);
    s.read_google_transfer(GOOGLE_SAMPLE_URI);
}

fn scene_transfer_import(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::ImportTransfer;
}

fn scene_transfer_import_preview(s: &mut State) {
    scene_transfer_import(s);
    let records: Vec<_> = s.entries.iter().map(|e| e.plain.clone()).collect();
    if let Ok(export) = totpvault_vault::transfer::build(&records) {
        if let Some(uri) = export.batches.first() {
            s.read_transfer(uri);
        }
    }
}

/// Scan screens render their degraded state headless: `camera_allowed` is false in fixtures,
/// so `open_scan` lands on `scan.no_camera` and the screen shows only the reason.
fn scene_scan_add(s: &mut State) {
    scene_codes(s);
    s.open_scan(crate::model::ScanTarget::AddAccount);
}

fn scene_scan_google(s: &mut State) {
    scene_codes(s);
    s.open_scan(crate::model::ScanTarget::GoogleTransfer);
}

fn scene_scan_transfer(s: &mut State) {
    scene_codes(s);
    s.open_scan(crate::model::ScanTarget::VaultTransfer);
}

fn scene_backup_hi(s: &mut State) {
    scene_backup(s);
    i18n::set_locale(7);
    s.locale = 7;
}

fn scene_backup_zht(s: &mut State) {
    scene_backup(s);
    i18n::set_locale(8);
    s.locale = 8;
}

fn scene_about_hi(s: &mut State) {
    scene_about(s);
    i18n::set_locale(7);
    s.locale = 7;
}

fn scene_about_zht(s: &mut State) {
    scene_about(s);
    i18n::set_locale(8);
    s.locale = 8;
}

fn scene_cloud_on_hi(s: &mut State) {
    scene_cloud_on(s);
    i18n::set_locale(7);
    s.locale = 7;
}

fn scene_about(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::About;
}

fn linked_cloud(s: &mut State) {
    s.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
}

fn scene_sync_idle(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.sync = model::SyncState::Idle;
}

fn scene_sync_pending(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.sync = model::SyncState::Pending(1);
    s.entries[1].dirty = true;
}

fn scene_sync_conflict(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.sync = model::SyncState::Conflict(2);
}

fn scene_sync_offline(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.sync = model::SyncState::Blocked;
}

fn scene_zh(s: &mut State) {
    scene_codes(s);
    i18n::set_locale(1);
    s.locale = 1;
}

fn scene_unlock_locale(s: &mut State, idx: usize) {
    scene_unlock(s);
    i18n::set_locale(idx);
    s.locale = idx;
}

fn scene_unlock_de(s: &mut State) {
    scene_unlock_locale(s, 2);
}

fn scene_unlock_el(s: &mut State) {
    scene_unlock_locale(s, 3);
}

fn scene_unlock_es(s: &mut State) {
    scene_unlock_locale(s, 4);
}

fn scene_unlock_fr(s: &mut State) {
    scene_unlock_locale(s, 5);
}

fn scene_unlock_it(s: &mut State) {
    scene_unlock_locale(s, 6);
}

fn scene_unlock_hi(s: &mut State) {
    scene_unlock_locale(s, 7);
}

fn scene_unlock_zht(s: &mut State) {
    scene_unlock_locale(s, 8);
}

fn scene_unlock_zh(s: &mut State) {
    scene_unlock_locale(s, 1);
}

fn scene_locale(s: &mut State, idx: usize) {
    scene_codes(s);
    i18n::set_locale(idx);
    s.locale = idx;
}

fn scene_de(s: &mut State) {
    scene_locale(s, 2);
}

fn scene_el(s: &mut State) {
    scene_locale(s, 3);
}

fn scene_es(s: &mut State) {
    scene_locale(s, 4);
}

fn scene_fr(s: &mut State) {
    scene_locale(s, 5);
}

fn scene_it(s: &mut State) {
    scene_locale(s, 6);
}

fn scene_hi(s: &mut State) {
    scene_locale(s, 7);
}

fn scene_zht(s: &mut State) {
    scene_locale(s, 8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::{GateConfig, GateKind};
    use crate::keystore::{KeyStore, MemoryKeyStore};
    use std::sync::Arc;

    const RK: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRSTUV";
    use rune::{Env, KeyEvent, Runtime};

    /// The record key of a built-in fixture account (its secret's digest).
    fn fixture_key(index: usize) -> String {
        const SECRETS: [&str; 3] = [
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
            "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
            "MFRGGZDFMZTWQ2LKMFRGGZDFMZTWQ2LK",
        ];
        totpvault_vault::v2::account_key(SECRETS[index])
    }

    fn rt(state: State) -> Runtime<State> {
        let mut rt = Runtime::new(
            state,
            view::view,
            (PHONE_W, PHONE_H + TITLEBAR_H),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.poll = Some(poll);
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        rt.settle_all();
        rt
    }

    fn settle(rt: &mut Runtime<State>) {
        rt.invalidate();
        rt.frame(0.0);
        rt.settle_all();
    }

    /// A temp directory no other test can be holding: tests run in parallel, and a
    /// millisecond-resolution name occasionally handed two of them the same path.
    fn unique_dir(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "totp-{tag}-{}-{}-{n}",
            std::process::id(),
            model::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Fixture state whose preference writes stay in a temp directory.
    fn temp_fixture(screen: Screen) -> (State, std::path::PathBuf) {
        // `i18n` is a process-wide locale; scene tests switch it. Geometry assertions
        // must pin English or a parallel scene can change label widths under them.
        crate::i18n::set_locale(0);
        let dir = unique_dir("layout");
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.screen = screen;
        (state, dir)
    }

    fn tap(rt: &mut Runtime<State>, key: &str) {
        rt.settle_all();
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
    }

    #[test]
    fn every_scene_renders() {
        for (name, scene) in SCENES {
            let mut state = State::with_fixtures();
            scene(&mut state);
            let r = rt(state);
            assert!(!r.elements().is_empty(), "scene {name} rendered nothing");
        }
        i18n::set_locale(0);
    }

    #[test]
    fn about_copy_reads_as_a_lead_and_a_note() {
        let (state, dir) = temp_fixture(Screen::About);
        let r = rt(state);
        let [lx, ly, lw, lh] = r.presented("about/lead").expect("pitch line").0;
        let [nx, ny, nw, nh] = r.presented("about/note").expect("details").0;
        assert!(ly + lh <= ny, "the details start below the pitch line");
        assert!(nh > lh, "the details wrap past one line");
        let pad = crate::theme::metrics::PAD;
        for (x, w) in [(lx, lw), (nx, nw)] {
            assert!(
                x >= pad && x + w <= PHONE_W - pad,
                "copy leaves the text column: x={x} w={w}"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An unlocked state backed by a real vault file with `n` accounts in it, so backup
    /// tests exercise `backup::export`/`restore_bytes` instead of fixtures.
    fn state_with_vault(tag: &str, n: usize) -> (State, std::path::PathBuf, String) {
        let dir = unique_dir(tag);
        let path = dir.join("vault.dat");
        let (mut vault, key) = totpvault_vault::v2::Vault::create(&path).unwrap();
        let mut records = Vec::new();
        for i in 0..n {
            // Different account keys, or they would be the same record.
            let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
            let secret: String = (0..32)
                .map(|j| alphabet[(i * 7 + j * 3) % alphabet.len()] as char)
                .collect();
            let plain = totpvault_vault::v2::PlainRecord {
                name: format!("account{i}@example.com"),
                issuer: "Example".into(),
                secret: secret.clone(),
                digits: 6,
                period: 30,
                algorithm: "SHA1".into(),
            };
            let key = totpvault_vault::v2::account_key(&secret);
            records.push(
                vault
                    .encrypt(&plain, &key, 1, (10 + i as i64, 0, "dev".into()))
                    .unwrap(),
            );
        }
        vault.save(records).unwrap();
        let id = vault.vault_id().to_string();
        let store = Arc::new(MemoryKeyStore::default());
        store.save(&id, &key).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault_path = path;
        state.key_store = store;
        state.gate_config = Some(GateConfig {
            kind: GateKind::Pin,
            salt: String::new(),
            hash: String::new(),
        });
        state.vault =
            Some(totpvault_vault::v2::Vault::unlock_with_key(&state.vault_path, &key).unwrap());
        state.entries.clear();
        (state, dir, RK.to_string())
    }

    /// Build a fresh, unlocked device with a real PIN and in-memory keystore.
    fn fresh_pin_state(tag: &str) -> (State, std::path::PathBuf) {
        let dir = unique_dir(tag);
        let mut state = State::new_at(dir.join("prefs.json"));
        state.vault_path = dir.join("vault.dat");
        state.key_store = Arc::new(MemoryKeyStore::default());
        state.gate_pin = rune::TextEdit::new("123456");
        state.gate_confirm = rune::TextEdit::new("123456");
        assert!(state.setup_pin());
        assert!(state.create_vault());
        (state, dir)
    }

    /// The same-app branch is plaintext: full records, no container, no key prompt.
    #[test]
    fn same_app_transfer_is_plaintext_and_carries_every_field() {
        let mut state = State::with_fixtures();
        state.entries[0].plain.period = 60;
        state.screen = Screen::Backup;
        let mut r = rt(state);
        assert!(
            r.find("backup/qr").is_none(),
            "nothing shown before the export"
        );

        tap(&mut r, "backup/same-export");

        assert!(!r.state.transfer_qr_frames.is_empty(), "frames built");
        assert!(r.find("backup/qr").is_some(), "QR presented");
        assert!(
            r.find("backup/recovery-key").is_none(),
            "no recovery key exists"
        );
        assert!(r.find("backup/transfer").is_some());

        let frame = r.state.transfer_qr_frames[0].clone();
        let batch = totpvault_vault::transfer::parse_uri(&frame).unwrap();
        let expected: Vec<_> = r
            .state
            .entries
            .iter()
            .filter(|e| e.is_active())
            .map(|e| e.plain.clone())
            .collect();
        assert_eq!(batch.accounts, expected, "every field travels");
    }

    #[test]
    fn transfer_frames_page_with_pointer_and_keyboard() {
        let mut state = State::with_fixtures();
        scene_backup_qr_multi(&mut state);
        let mut r = rt(state);
        assert!(r.find("backup/qr").is_some());
        assert!(
            r.state.transfer_qr_frames.len() > 1,
            "long labels split the slideshow"
        );

        tap(&mut r, "backup/qr-next");
        assert_eq!(r.state.transfer_qr_index, 1);
        tap(&mut r, "backup/qr-prev");
        assert_eq!(r.state.transfer_qr_index, 0);
        r.key(KeyEvent {
            key: Key::Right,
            mods: Default::default(),
        });
        r.frame(1.0 / 60.0);
        settle(&mut r);
        assert_eq!(r.state.transfer_qr_index, 1);
    }

    /// Drags the element under `key` sideways with the mouse, stepping frames between the
    /// pointer events: a drag is dispatched during a frame, not on the event.
    fn drag_symbol(rt: &mut Runtime<State>, key: &str, travel: f32) {
        rt.settle_all();
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        for i in 1..=8 {
            rt.pointer_move(x + travel * i as f32 / 8.0, y);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(x + travel, y);
        settle(rt);
    }

    /// A sideways drag on the symbol turns it exactly as the ‹ › buttons do, and a short
    /// nudge springs back so a press meant for a screenshot never changes the frame.
    #[test]
    fn dragging_the_transfer_symbol_pages_the_frames() {
        let mut state = State::with_fixtures();
        scene_backup_qr_multi(&mut state);
        let mut r = rt(state);
        assert!(r.state.transfer_qr_frames.len() > 1);

        drag_symbol(&mut r, "backup/qr", -90.0);
        assert_eq!(r.state.transfer_qr_index, 1, "leftward drag turns forward");
        assert!(
            r.state.qr_drag.is_none(),
            "the release recentres the symbol"
        );

        drag_symbol(&mut r, "backup/qr", 90.0);
        assert_eq!(r.state.transfer_qr_index, 0, "rightward drag turns back");
        assert!(r.state.qr_drag.is_none());

        drag_symbol(&mut r, "backup/qr", -20.0);
        assert_eq!(
            r.state.transfer_qr_index, 0,
            "a short drag springs back without paging"
        );
    }

    /// The symbol owns only the horizontal axis: a vertical finger pans the page, and its
    /// release must not turn the symbol.
    #[test]
    fn a_vertical_touch_on_the_transfer_symbol_does_not_page_it() {
        let mut state = State::with_fixtures();
        scene_backup_qr_multi(&mut state);
        let mut r = rt(state);
        r.settle_all();
        let (x, y) = r.find("backup/qr").expect("the symbol");
        r.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        r.frame(1.0 / 60.0);
        for i in 1..=6 {
            r.touch(
                1,
                rune::TouchPhase::Moved,
                x + 4.0 * i as f32,
                y - 25.0 * i as f32,
                i as f64 * 0.01,
            );
            r.frame(1.0 / 60.0);
        }
        r.touch(1, rune::TouchPhase::Ended, x + 24.0, y - 150.0, 0.07);
        settle(&mut r);

        assert_eq!(
            r.state.transfer_qr_index, 0,
            "a vertical drag pages nothing"
        );
        assert!(r.state.qr_drag.is_none());
    }

    /// Nothing about the same-app code is encrypted: parsing it requires no secret.
    #[test]
    fn a_same_app_transfer_needs_no_key() {
        let mut state = State::with_fixtures();
        state.screen = Screen::Backup;
        let mut r = rt(state);
        tap(&mut r, "backup/same-export");
        let frame = r.state.transfer_qr_frames[0].clone();
        let batch = totpvault_vault::transfer::parse_uri(&frame).unwrap();
        assert_eq!(batch.accounts.len(), r.state.entries.len());
        assert!(r.find("backup/key-required").is_none());
    }

    /// The other branch emits Google's plaintext migration format, wired through the UI.
    #[test]
    fn google_branch_builds_a_plaintext_migration_code() {
        let mut state = State::with_fixtures();
        state.screen = Screen::Backup;
        let mut r = rt(state);
        tap(&mut r, "backup/google-export");
        assert!(
            r.state.google_export.qr.is_some(),
            "a Google code is presented"
        );
        assert!(r.find("backup/google").is_some());
        assert!(
            r.find("backup/qr").is_none(),
            "the other branch is not shown"
        );
        let uri = &r.state.google_export.batches[0].uri;
        let parsed = totpvault_totp::parse_migration_uri(uri).unwrap();
        assert_eq!(parsed.accounts.len(), 3);
    }

    #[test]
    fn codes_are_visible() {
        let r = rt(State::with_fixtures());
        assert!(r.find(&format!("code/{}", fixture_key(0))).is_some());
        assert!(r.presented("bottom-nav").is_some());
        assert!(r.find(&format!("code/{}", fixture_key(2))).is_some());
    }

    #[test]
    fn codes_search_field_keeps_top_spacing() {
        let r = rt(State::with_fixtures());
        let [_, y, _, h] = r.presented("codes/search-input").unwrap().0;
        assert!(
            y >= 12.0,
            "search field sits too close to the top edge: y={y}"
        );
        assert!(y + h < PHONE_H - r.state.bottom_bar_h());
    }

    #[test]
    fn window_titlebar_band_keeps_the_phone_content_below_it() {
        let (state, dir) = temp_fixture(Screen::Codes);
        let mut r = rt(state);
        // Headless runs have no native controls; the band only exists where Rune draws the
        // window's frame in place of the native titlebar.
        assert!(r.find("window/titlebar").is_none());
        let mut insets = rune::ChromeInsets::default();
        insets.height = TITLEBAR_H;
        insets.trailing = 41.0; // GNOME's close button
        r.set_chrome_insets(insets);
        settle(&mut r);
        let [x, y, w, h] = r.presented("window/titlebar").unwrap().0;
        assert_eq!((x, y, w, h), (0.0, 0.0, PHONE_W, TITLEBAR_H));
        let [_, content_y, _, content_h] = r.presented("screen/codes").unwrap().0;
        assert_eq!(content_y, TITLEBAR_H);
        assert_eq!(content_h, PHONE_H);
        // The title stops before the caption buttons Rune draws over the band's trailing edge.
        let [tx, _, tw, _] = r.presented("window/titlebar/title").unwrap().0;
        assert!(
            tx + tw <= PHONE_W - insets.trailing,
            "title runs under the close button"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn layout_settings_are_hidden_on_desktop_and_shown_on_mobile() {
        let (mut state, dir) = temp_fixture(Screen::Settings);
        state.mobile = false;
        let mut r = rt(state);
        assert!(
            r.find("header").is_none(),
            "settings page must not show a title bar"
        );
        for key in [
            "settings/layout/phone-top/slider",
            "settings/layout/bottom-h/slider",
            "settings/layout/bottom-y/slider",
            "settings/layout/bottom-h/minus",
            "settings/layout/bottom-h/plus",
        ] {
            assert!(
                r.find(key).is_none(),
                "desktop must not expose the phone layout block: {key}"
            );
        }
        r.state.mobile = true;
        settle(&mut r);
        for key in [
            "settings/layout/phone-top/slider",
            "settings/layout/bottom-h/slider",
            "settings/layout/bottom-y/slider",
            "settings/layout/bottom-h/plus",
        ] {
            assert!(r.find(key).is_some(), "missing mobile layout control {key}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The status-bar band is phone-only. A desktop window has a titlebar instead, so
    /// the row must not appear there; a mobile host gets both the row and the default gap.
    #[test]
    fn phone_top_setting_is_only_shown_on_mobile() {
        let (state, dir) = temp_fixture(Screen::Settings);
        let mut r = rt(state);
        assert!(
            r.find("settings/layout/phone-top/slider").is_none(),
            "desktop has no system status bar to clear"
        );
        r.state.mobile = true;
        settle(&mut r);
        assert!(r.find("settings/layout/phone-top/slider").is_some());
        assert_eq!(
            r.state.prefs.phone_top_pad,
            crate::prefs::DEFAULT_PHONE_TOP_PAD
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn phone_top_inset_follows_the_mobile_setting() {
        let (mut state, dir) = temp_fixture(Screen::Codes);
        state.mobile = true;
        let mut r = rt(state);
        let expected = crate::prefs::DEFAULT_PHONE_TOP_PAD as f32;
        // The page fills the status-bar band; its content carries the inset as padding.
        let [_, screen_y, _, _] = r.presented("screen/codes").unwrap().0;
        assert_eq!(screen_y, 0.0);
        let [_, bar_y, _, _] = r.presented("codes/search-bar").unwrap().0;
        assert_eq!(bar_y, expected, "page content starts below the inset");

        // iOS reports a safe area taller than the 50 pt default. It must not pin the
        // value: shrinking the setting has to move the content back towards the top.
        r.set_safe_area([59.0, 0.0, 34.0, 0.0]);
        r.state.prefs.phone_top_pad = 30;
        settle(&mut r);
        assert_eq!(r.presented("codes/search-bar").unwrap().0[1], 30.0);
        r.state.prefs.phone_top_pad = 120;
        settle(&mut r);
        assert_eq!(r.presented("codes/search-bar").unwrap().0[1], 120.0);

        // The floor is 20 pt, not 0. The settings page has no fixed header, so the inset is
        // its first scrollable row and the first section starts one page padding below it.
        r.state.set_phone_top_pad(0);
        r.state.screen = Screen::Settings;
        settle(&mut r);
        assert_eq!(
            r.presented("settings/security").unwrap().0[1],
            20.0 + crate::theme::metrics::PAD
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The settings page has no fixed header, so its status band must not be a dead
    /// strip: scrolling carries the first section up under it, the way content does
    /// under a transparent status bar.
    #[test]
    fn settings_scrolls_under_the_status_band() {
        let (mut state, dir) = temp_fixture(Screen::Settings);
        state.mobile = true;
        let mut r = rt(state);
        let inset = r.state.phone_top_inset();
        let rest = r
            .presented("settings/security")
            .expect("the first section")
            .0[1];
        assert_eq!(rest, inset + crate::theme::metrics::PAD);

        r.update(|_, tx| tx.scroll_to_y("body", 80.0));
        for _ in 0..30 {
            r.frame(1.0 / 60.0);
        }
        r.settle_all();
        let scrolled = r
            .presented("settings/security")
            .expect("still drawn under the band")
            .0[1];
        assert!(
            scrolled < inset,
            "the section slides under the status band: {scrolled} is not above {inset}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn phone_top_pad_clamps_and_persists() {
        let (mut state, dir) = temp_fixture(Screen::Settings);
        let path = state.prefs_path.clone();
        state.set_phone_top_pad(999);
        assert_eq!(state.prefs.phone_top_pad, crate::prefs::PHONE_TOP_PAD_MAX);
        assert_eq!(
            crate::prefs::load_from(&path).unwrap().phone_top_pad,
            crate::prefs::PHONE_TOP_PAD_MAX
        );
        state.set_phone_top_pad(-4);
        assert_eq!(state.prefs.phone_top_pad, crate::prefs::PHONE_TOP_PAD_MIN);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_bottom_card_keeps_gap_above_nav() {
        let (state, dir) = temp_fixture(Screen::Settings);
        let mut r = rt(state);
        r.update(|_, tx| tx.scroll_to_bottom_instant("body"));
        r.frame(0.0);
        settle(&mut r);
        let [_, body_y, _, body_h] = r.presented("body").unwrap().0;
        let [_, card_y, _, card_h] = r.presented("settings/card/backup").unwrap().0;
        let gap = body_y + body_h - (card_y + card_h);
        assert!(
            gap >= 12.0,
            "last card is {gap:.1}pt from the bottom nav; expected visible breathing room"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn layout_slider_steps_and_persists() {
        let (mut state, dir) = temp_fixture(Screen::Settings);
        state.mobile = true;
        let prefs_path = state.prefs_path.clone();
        let mut r = rt(state);
        let bottom_before = r.state.prefs.bottom_bar_h;
        tap(&mut r, "settings/layout/bottom-h/minus");
        assert_eq!(r.state.prefs.bottom_bar_h, bottom_before - 1);
        r.update(|_, tx| tx.focus("settings/layout/bottom-h/slider", true));
        r.frame(0.0);
        settle(&mut r);
        r.key(KeyEvent {
            key: Key::Right,
            mods: Default::default(),
        });
        r.frame(1.0 / 60.0);
        settle(&mut r);
        assert_eq!(
            r.state.prefs.bottom_bar_h, bottom_before,
            "keyboard step must move the slider one point"
        );
        let saved = crate::prefs::load_from(&prefs_path).unwrap();
        assert_eq!(saved.bottom_bar_h, bottom_before);

        tap(&mut r, "nav/codes");
        let [_, _, _, search_h] = r.presented("codes/search-bar").unwrap().0;
        assert_eq!(
            search_h,
            crate::prefs::DEFAULT_TOP_BAR_H as f32 + crate::theme::metrics::PAD
        );
        let [_, _, _, nav_h] = r.presented("bottom-nav").unwrap().0;
        assert_eq!(nav_h, bottom_before as f32);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bottom_content_offset_shifts_visible_content() {
        let (mut state, dir) = temp_fixture(Screen::Codes);
        state.mobile = true;
        let mut r = rt(state);
        let top_y = r.presented("codes/search-input").unwrap().0[1];
        let bottom_y = r.presented("bottom-nav/content").unwrap().0[1];

        tap(&mut r, "nav/settings");
        tap(&mut r, "settings/layout/bottom-y/minus");
        tap(&mut r, "nav/codes");

        assert_eq!(r.state.prefs.top_content_y, 0);
        assert_eq!(r.state.prefs.bottom_content_y, -1);
        let shifted_top = r.presented("codes/search-input").unwrap().0[1];
        let shifted_bottom = r.presented("bottom-nav/content").unwrap().0[1];
        assert_eq!(shifted_top, top_y, "top bar has no configurable offset");
        assert_eq!(
            shifted_bottom,
            bottom_y - 1.0,
            "bottom content did not follow its offset"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn searching_filters_the_list() {
        let mut r = rt(State::with_fixtures());
        assert!(r.find("codes/search-input").is_some());
        tap(&mut r, "codes/search-input");
        r.paste("aws");
        r.frame(1.0 / 60.0);
        settle(&mut r);
        assert_eq!(r.state.visible().len(), 1);
        assert_eq!(r.state.visible()[0].plain.issuer, "AWS");
    }

    #[test]
    fn the_search_clear_button_empties_the_query() {
        let mut r = rt(State::with_fixtures());
        tap(&mut r, "codes/search-input");
        r.paste("aws");
        settle(&mut r);
        assert_eq!(r.state.visible().len(), 1);
        assert!(
            r.presented("codes/search-input/trailing/action").is_some(),
            "typing must show the clear button"
        );
        tap(&mut r, "codes/search-input/trailing/action");
        assert!(
            r.state.search.text.is_empty(),
            "the clear button must empty the query"
        );
        assert!(r.state.search.focused, "clearing keeps the field focused");
        assert_eq!(r.state.visible().len(), 3, "the full list comes back");
        assert!(
            r.find("codes/search-input/trailing/action").is_none(),
            "the clear button hides once the query is empty"
        );
    }

    #[test]
    fn tapping_a_card_copies_and_selects() {
        let key = fixture_key(0);
        let mut r = rt(State::with_fixtures());
        tap(&mut r, &format!("code/{key}"));
        assert_eq!(r.state.selected_key, Some(key));
        assert!(r.state.toast.is_some());
    }

    /// Drags the card left by `travel` points, the way a finger would. Frames are stepped
    /// between the pointer events: a drag is dispatched during a frame, not on the event.
    fn swipe_left(rt: &mut Runtime<State>, key: &str, travel: f32) {
        rt.settle_all();
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        let steps = 8;
        for i in 1..=steps {
            rt.pointer_move(x - travel * i as f32 / steps as f32, y);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(x - travel, y);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn swiping_a_card_reveals_delete_and_it_removes_the_account() {
        let key = fixture_key(0);
        let card = format!("code/{key}");
        let mut r = rt(State::with_fixtures());
        r.settle_all();
        let closed = r.find(&card).unwrap().0;

        swipe_left(&mut r, &card, 110.0);
        let open = r.state.swipe.clone().expect("a swipe is open");
        assert_eq!(open.key, key);
        assert_eq!(open.at, -model::Swipe::REVEAL, "it snaps to fully open");
        let drawn = r.find(&card).unwrap().0;
        assert!(
            (closed - drawn - model::Swipe::REVEAL).abs() < 0.5,
            "the card slid left by exactly the two buttons' width"
        );
        assert_eq!(r.state.entries.len(), 3, "sliding alone deletes nothing");

        tap(&mut r, &format!("{card}/delete"));
        assert!(
            r.state.entries[0].is_trashed(),
            "the revealed button moved it to the trash"
        );
        assert!(r.state.swipe.is_none(), "the row resets after deleting");
        assert_eq!(r.state.visible().len(), 2);
    }

    #[test]
    fn swiping_a_card_reveals_edit_and_it_opens_the_editor() {
        let key = fixture_key(0);
        let card = format!("code/{key}");
        let mut r = rt(State::with_fixtures());
        swipe_left(&mut r, &card, 110.0);
        assert!(r.state.swipe.as_ref().is_some_and(|w| w.is_open()));

        tap(&mut r, &format!("{card}/edit"));
        assert_eq!(
            r.state.screen,
            Screen::Edit,
            "the revealed edit button opens the editor"
        );
        assert_eq!(r.state.edit_key.as_deref(), Some(key.as_str()));
        assert_eq!(
            r.state.add.name.text, "alex@example.com",
            "the form holds the account"
        );
        assert!(
            r.state.swipe.is_none(),
            "the row resets after opening the editor"
        );
    }

    #[test]
    fn a_short_swipe_springs_back_and_a_tap_closes_the_open_card() {
        let card = format!("code/{}", fixture_key(0));
        let mut r = rt(State::with_fixtures());
        swipe_left(&mut r, &card, 20.0);
        assert!(r.state.swipe.is_none(), "a short pull snaps shut");

        swipe_left(&mut r, &card, 110.0);
        assert!(r.state.swipe.is_some());
        tap(&mut r, &card);
        assert!(r.state.swipe.is_none(), "tapping an open card closes it");
        assert!(r.state.toast.is_none(), "and it copies nothing");
    }

}
