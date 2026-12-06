//! TOTP Vault v1.0 — a phone-shaped Rune application.
//!
//! Pure view, explicit state. The vault is offline-complete: no Cloudflare credentials means
//! every local feature works. Sync is opt-in and only ever moves ciphertext.

// Deny, not forbid: five audited islands opt in to `unsafe` with `#[allow(unsafe_code)]` —
// `android_jni` (the `JavaVM`/`Application` handles only `JNI_OnLoad` provides), `ios_host`
// (UIKit scene lifecycle), the iOS AVFoundation camera bridge in `camera`, the
// LocalAuthentication calls in `gate::platform::apple`, and the COM apartment setup in
// `gate::platform::windows_hello`. Every other module is safe code.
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

use model::{Screen, State, PHONE_H, PHONE_W, TITLEBAR_H, WINDOW_H_MAX, WINDOW_H_MIN};

fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let gate = s.take_gate_verdict(tx);
    let probe = s.take_gate_probe();
    let import = s.take_import_result(tx);
    let sync = s.take_sync_result(tx);
    let scan = s.take_scan_result(tx);
    let image = s.take_add_image_result(tx);
    let started = s.poll_scan_started();
    let ticked = s.tick(clock, tx);
    gate || probe || import || sync || scan || image || started || ticked
}

/// returning to the window is a sync trigger, throttled inside the model so
/// alt-tabbing never turns into a request loop. Focus loss is ignored. On a
/// phone that locked on the way out, the same focus gain re-asks the biometric
/// gate: the app is active by then, so the system prompt can open.
fn on_focus(s: &mut State, focused: bool, tx: &mut Tx) {
    // The idle auto-lock reads this to decide whether it may raise the OS
    // prompt now or must wait for the next focus gain.
    s.window_focused = focused;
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
            s.gate_verdict.set_waker(waker.clone());
            s.gate_probe.set_waker(waker.clone());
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
        // one. The window is height-resizable, so Rune's frame offers maximize as well; the
        // fixed width in WindowOptions caps what that can do on the horizontal axis.
        .titlebar(rune::Titlebar::new(TITLEBAR_H))
        .on_close(|s: &mut State, _tx: &mut Tx| {
            s.stop_scan();
            // Break the state -> window -> state cycle the screen scan needs while it runs.
            s.window = None;
        })
        .on_focus(on_focus)
        .on_visibility(on_visibility)
        // The phone's width stays fixed; the window height belongs to the user. The same
        // min/max width pins ordinary dragging, and the root view re-asserts the width after
        // a window-manager snap/tile that bypasses the hint. The height spans from a usable
        // floor to effectively no cap.
        .window_options(WindowOptions {
            resizable: true,
            min_size: Some((PHONE_W, WINDOW_H_MIN)),
            max_size: Some((PHONE_W, WINDOW_H_MAX)),
            ..Default::default()
        });
    // Startup IO belongs in on_ready, which headless snapshots skip. This keeps
    // fixture scenes from ever touching the real vault or its local key store.
    let handle = app.handle();
    let app = app.on_ready(move |window| {
        // Windows Hello needs the app window as the prompt's owner; without it the system
        // sheet can open behind the app, which reads as "frozen". Other targets ignore it.
        let parent = crate::gate::parent_handle(window);
        let handle = handle.clone();
        let window_handle = handle.clone();
        handle.update(move |s, tx| {
            s.camera_allowed = true; // only the live window may open a real camera
            s.screen_allowed = true; // ...and take a full-screen shot for a QR scan
            s.window = Some(window_handle.clone());
            s.gate_parent = parent;
            s.save_prefs(); // persist a freshly generated sync device id
            s.refresh_remember_ready(); // the "remembered" line needs the real marker
            s.start_gate_probe(); // off-thread; views never ask the platform themselves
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

        r.update(|_, tx| tx.scroll_to_y("settings/body", 80.0));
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
        r.update(|_, tx| tx.scroll_to_bottom_instant("settings/body"));
        r.frame(0.0);
        settle(&mut r);
        let [_, body_y, _, body_h] = r.presented("settings/body").unwrap().0;
        let [_, card_y, _, card_h] = r.presented("settings/card/backup").unwrap().0;
        let gap = body_y + body_h - (card_y + card_h);
        assert!(
            gap >= 12.0,
            "last card is {gap:.1}pt from the bottom nav; expected visible breathing room"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Settings' subpages are separate screens, so the list is destroyed when one opens.
    /// Coming back must land on the row it was left at, not at the top of the page.
    #[test]
    fn returning_from_a_settings_subpage_keeps_the_scroll_position() {
        // A phone shows the layout block, so the page is taller than the window; on
        // desktop everything fits and there is no position to lose.
        let (mut state, dir) = temp_fixture(Screen::Settings);
        state.mobile = true;
        let mut r = rt(state);
        let rest = r.presented("settings/backup").expect("backup card").0[1];
        r.update(|_, tx| tx.scroll_to_bottom_instant("settings/body"));
        settle(&mut r);
        let before = r.presented("settings/backup").expect("backup card").0[1];
        assert!(
            before < rest - 60.0,
            "the list did not scroll before opening About: {before} (rest {rest})"
        );

        tap(&mut r, "settings/about");
        assert_eq!(
            r.state.screen,
            Screen::About,
            "About must open from its row"
        );
        tap(&mut r, "header/back");
        assert_eq!(r.state.screen, Screen::Settings);

        let after = r.presented("settings/backup").expect("backup card").0[1];
        assert!(
            (after - before).abs() < 1.0,
            "back from About must restore the Settings scroll: {after} != {before}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn layout_slider_steps_and_persists() {
        let (mut state, dir) = temp_fixture(Screen::Settings);
        state.mobile = true;
        let prefs_path = state.prefs_path.clone();
        let mut r = rt(state);
        // The mobile block sits below the fold; a tall viewport keeps every control
        // inside the window so the pointer can reach it.
        r.set_viewport((PHONE_W, 2000.0), 2.0);
        settle(&mut r);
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
        r.set_viewport((PHONE_W, 2000.0), 2.0);
        settle(&mut r);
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

    #[test]
    fn a_closed_card_hides_its_swipe_strip() {
        let card = format!("code/{}", fixture_key(0));
        let reveal = format!("{card}/reveal");
        let mut r = rt(State::with_fixtures());
        r.settle_all();
        let (_, opacity) = r.presented(&reveal).expect("the strip is built");
        assert_eq!(
            opacity, 0.0,
            "a shut card must not paint the strip's red edge under its corner"
        );

        swipe_left(&mut r, &card, 110.0);
        let (_, opacity) = r.presented(&reveal).expect("the strip is still built");
        assert_eq!(opacity, 1.0, "an open card shows the strip");
    }

    #[test]
    fn the_card_menu_closes_on_a_press_outside_it() {
        let key = fixture_key(0);
        let mut r = rt(State::with_fixtures());
        tap(&mut r, &format!("code/{key}/menu"));
        assert_eq!(r.state.menu_key, Some(key));
        assert!(r.find("sheet/menu-panel").is_some());

        // Empty space under the list, far from the panel and from any card.
        r.pointer_down(20.0, 640.0);
        r.pointer_up(20.0, 640.0);
        r.frame(1.0 / 60.0);
        settle(&mut r);
        assert!(
            r.state.menu_key.is_none(),
            "a press outside dismisses the menu"
        );
        assert!(r.find("sheet/menu-panel").is_none());
    }

    #[test]
    fn add_flow_creates_a_valid_account() {
        let mut r = rt(State::with_fixtures());
        tap(&mut r, "nav/add");
        assert_eq!(r.state.screen, Screen::Add);
        r.state.add.name = rune::TextEdit::new("new@example.com");
        r.state.add.issuer = rune::TextEdit::new("Example");
        r.state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXQ");
        settle(&mut r);
        tap(&mut r, "add/save");
        assert_eq!(r.state.screen, Screen::Codes);
        assert_eq!(r.state.entries.len(), 4);
    }

    #[test]
    fn add_without_a_name_reports_the_missing_name() {
        let mut r = rt(State::with_fixtures());
        tap(&mut r, "nav/add");
        // Valid 32-byte Base32 key: the secret is fine, only the name is missing.
        r.state.add.secret =
            rune::TextEdit::new("2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q");
        settle(&mut r);
        tap(&mut r, "add/save");
        assert_eq!(r.state.screen, Screen::Add);
        assert_eq!(r.state.add.error, Some("add.name_required"));
        assert_eq!(r.state.entries.len(), 3, "nothing was added");
        let name = r.presented("add/name").unwrap().0;
        let issuer = r.presented("add/issuer").unwrap().0;
        let notice = r.presented("add/notice").expect("the notice is shown").0;
        assert!(
            issuer[1] < name[1],
            "the issuer row comes first, as on the codes list"
        );
        assert!(notice[1] > name[1] + name[3] - 1.0, "under the name field");
    }

    /// One QR PNG for the image-import tests. Exported through the app's own encoder, so the
    /// test also proves the decoded payload is what a real screenshot would carry.
    fn qr_png(uri: &str) -> Vec<u8> {
        let (w, h, rgba) = totpvault_qrimg::frame_to_rgba(uri, 6).unwrap();
        rune::ClipboardImage::from_rgba(w, h, &rgba)
            .unwrap()
            .png()
            .to_vec()
    }

    const IMAGE_URI: &str =
        "otpauth://totp/Example:alice%40example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example";

    /// A screenshot on the clipboard decodes off the UI thread and fills the form; a clipboard
    /// without an image reports that in the form's own notice instead of silently doing nothing.
    #[test]
    fn clipboard_image_fills_the_add_form() {
        let image = rune::ClipboardImage::from_png(qr_png(IMAGE_URI)).unwrap();
        let board = rune::clipboard::memory();
        board.set_content(rune::ClipboardContent::new("").with_image(image));

        let mut r = rt(State::with_fixtures());
        r.use_clipboard(&board);
        tap(&mut r, "nav/add");
        tap(&mut r, "add/from-clipboard");
        for _ in 0..120 {
            r.frame(1.0 / 60.0);
            if !r.state.add.secret.text.is_empty() {
                break;
            }
        }
        assert_eq!(r.state.screen, Screen::Add);
        assert_eq!(r.state.add.name.text, "alice@example.com");
        assert_eq!(r.state.add.issuer.text, "Example");
        assert_eq!(r.state.add.secret.text, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(r.state.add.error, None);

        let text_only = rune::clipboard::memory();
        text_only.set_text("no image here");
        let mut r = rt(State::with_fixtures());
        r.use_clipboard(&text_only);
        tap(&mut r, "nav/add");
        tap(&mut r, "add/from-clipboard");
        for _ in 0..60 {
            r.frame(1.0 / 60.0);
            if r.state.add.error.is_some() {
                break;
            }
        }
        assert_eq!(r.state.screen, Screen::Add, "the form stays put");
        assert_eq!(r.state.add.error, Some("scan.qr_missing"));
    }

    /// Picking an image file goes through the file dialog and the same decoder, so a chosen
    /// screenshot works where no camera exists.
    #[test]
    fn picked_image_file_fills_the_add_form() {
        let mut r = rt(State::with_fixtures());
        tap(&mut r, "nav/add");
        tap(&mut r, "add/from-file");
        assert!(
            r.file_dialog_handles(),
            "the picker must allow platform-neutral handles"
        );
        r.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
            "qr.png",
            qr_png(IMAGE_URI),
        )))
        .unwrap();
        for _ in 0..120 {
            r.frame(1.0 / 60.0);
            if !r.state.add.secret.text.is_empty() {
                break;
            }
        }
        assert_eq!(r.state.add.name.text, "alice@example.com");
        assert_eq!(r.state.add.secret.text, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn duplicate_secret_gets_its_own_notice() {
        let mut r = rt(State::with_fixtures());
        tap(&mut r, "nav/add");
        r.state.add.name = rune::TextEdit::new("GitHub copy");
        r.state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        settle(&mut r);
        tap(&mut r, "add/save");
        assert_eq!(r.state.screen, Screen::Add);
        assert_eq!(r.state.add.error, Some("add.duplicate"));
        assert_eq!(r.state.entries.len(), 3, "nothing was added");
    }

    /// The secret is the record identity: adding one that is in the trash brings the
    /// same record back instead of minting a second one with its own id.
    #[test]
    fn readding_a_trashed_secret_restores_the_same_record() {
        let mut state = State::with_fixtures();
        let key = fixture_key(1);
        state.soft_delete(&key, 0.0);
        let before = state.entries.len();
        state.add.name = rune::TextEdit::new("AWS again");
        state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
        assert_eq!(state.add_entry(), Ok(()));
        assert_eq!(state.entries.len(), before, "one secret is one record");
        let restored = state.entries.iter().find(|e| e.key == key).unwrap();
        assert!(restored.is_active());
        assert!(restored.dirty);
        assert_eq!(restored.plain.name, "AWS again");
    }

    /// A QR/photo import is authoritative: a duplicate secret overwrites the existing
    /// account instead of stopping on the duplicate notice.
    #[test]
    fn a_scanned_duplicate_overwrites_the_existing_account() {
        let mut state = State::with_fixtures();
        let key = fixture_key(0);
        let before = state.entries.len();
        let imported = totpvault_vault::v2::PlainRecord {
            name: "GitHub imported".into(),
            issuer: "Imported".into(),
            secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
            digits: 8,
            period: 30,
            algorithm: "SHA1".into(),
        };
        state.add.fill(&imported);
        // What `apply_add_qr` records when the payload came from a code.
        state.add.scanned_secret = Some(imported.secret.clone());
        assert_eq!(state.add_entry(), Ok(()));
        assert_eq!(
            state.entries.len(),
            before,
            "an import updates, it does not append"
        );
        let updated = state.entries.iter().find(|e| e.key == key).unwrap();
        assert_eq!(updated.plain.name, "GitHub imported");
        assert_eq!(updated.plain.digits, 8);
        assert!(updated.dirty);
    }

    #[test]
    fn an_added_account_is_keyed_by_its_secret() {
        let mut state = State::with_fixtures();
        state.add.name = rune::TextEdit::new("new@example.com");
        state.add.secret = rune::TextEdit::new("MFRGGZDFMZTWQ2LKMFRGGZDFMZTWQ2LK");
        assert_eq!(state.add_entry(), Err("add.duplicate"));
        state.add.secret =
            rune::TextEdit::new("2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q");
        assert_eq!(state.add_entry(), Ok(()));
        let added = state.entries.last().unwrap();
        assert_eq!(
            added.key,
            totpvault_vault::v2::account_key(
                "2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q"
            )
        );
    }

    #[test]
    fn delete_goes_to_trash_and_undo_restores() {
        let mut r = rt(State::with_fixtures());
        let key = fixture_key(1);
        r.state.soft_delete(&key, 0.0);
        settle(&mut r);
        assert_eq!(r.state.visible().len(), 2);
        assert_eq!(r.state.trashed().len(), 1);
        tap(&mut r, "toast/undo");
        assert_eq!(r.state.trashed().len(), 0);
        assert_eq!(r.state.visible().len(), 3);
    }

    /// The toast a restore shows expires on the window clock. Stamped with the wall
    /// clock its deadline was decades away and it stayed on screen forever.
    #[test]
    fn the_restore_toast_expires() {
        let mut r = rt(State::with_fixtures());
        let key = fixture_key(1);
        r.state.soft_delete(&key, 0.0);
        r.state.screen = Screen::Trash;
        settle(&mut r);
        tap(&mut r, &format!("trash/{key}/restore"));
        assert_eq!(r.state.screen, Screen::Codes);
        assert!(r.state.toast.is_some(), "restoring announces itself");

        for _ in 0..300 {
            r.frame(1.0 / 60.0);
        }
        assert!(r.state.toast.is_none(), "the toast goes away on its own");
    }

    #[test]
    fn wrong_pin_does_not_unlock() {
        let dir = unique_dir("wrong-pin");
        let cfg =
            crate::gate::configure_pin_at(&dir.join("gate.json"), "123456", "123456").unwrap();
        let mut r = rt(State::with_fixtures());
        r.state.screen = Screen::Unlock;
        r.state.vault = None;
        r.state.gate_config = Some(cfg);
        settle(&mut r);
        r.state.gate_pin = rune::TextEdit::new("000000");
        assert!(!r.state.unlock_with_gate());
        assert_eq!(r.state.auth_error, Some("gate.pin_error"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        unique_dir(tag)
    }

    /// A vault that still has a real password offers the cure on the spot: unlock and
    /// never ask again, without detouring through Settings.
    #[test]
    fn the_pin_unlocks_on_the_next_launch() {
        let (mut state, dir) = fresh_pin_state("pin-unlock");
        let key_store = state.key_store.clone();
        state.lock();
        let mut r = rt(state);
        settle(&mut r);
        r.state.gate_pin = rune::TextEdit::new("123456");
        tap(&mut r, "gate/unlock");
        assert!(r.state.vault.is_some());

        let mut restarted = State::new_at(dir.join("prefs.json"));
        restarted.vault_path = r.state.vault_path.clone();
        restarted.key_store = key_store;
        restarted.gate_pin = rune::TextEdit::new("123456");
        assert!(
            restarted.unlock_with_gate(),
            "the PIN opens the vault next launch"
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
        assert_eq!(restarted.theme_override, 1);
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

    /// First run must not ask for anything: the vault is created with a random key
    /// and that key is wrapped locally before the screen ever shows codes.
    #[test]
    fn a_fresh_device_binds_a_pin_before_creating_the_vault() {
        let dir = temp_dir("gate-create");
        let prefs = dir.join("prefs.json");
        let mut state = State::new_at(prefs.clone());
        state.vault_path = dir.join("vault.dat");
        state.creating = true;
        state.screen = Screen::Unlock;
        state.key_store = Arc::new(MemoryKeyStore::default());

        let mut r = rt(state);
        assert!(
            r.find("gate/pin").is_some(),
            "the gate is set up before anything else"
        );
        assert!(
            r.find("create/password").is_none(),
            "there is no password field anywhere"
        );
        r.state.gate_pin = rune::TextEdit::new("123456");
        r.state.gate_confirm = rune::TextEdit::new("123456");
        tap(&mut r, "gate/start");

        assert_eq!(r.state.screen, Screen::Codes);
        assert!(r.state.vault.is_some());
        assert!(dir.join("gate.json").exists(), "the gate is bound on disk");
        assert!(
            !dir.join("device.key").exists(),
            "no app-owned key file is left behind"
        );
        let vault_path = r.state.vault_path.clone();
        let key_store = r.state.key_store.clone();

        let mut restarted = State::new_at(prefs);
        restarted.vault_path = vault_path;
        restarted.key_store = key_store;
        restarted.gate_pin = rune::TextEdit::new("654321");
        assert!(!restarted.unlock_with_gate(), "a wrong PIN never opens it");
        restarted.gate_pin = rune::TextEdit::new("123456");
        assert!(restarted.unlock_with_gate(), "the right PIN does");
        assert_eq!(restarted.screen, Screen::Codes);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Locking hides the codes; getting them back always goes through the gate.
    #[test]
    fn a_locked_vault_requires_the_pin_again() {
        let (state, dir) = fresh_pin_state("gate-lock");
        let mut r = rt(state);
        r.state.lock();
        settle(&mut r);
        assert!(r.find("gate/pin").is_some());
        assert!(r.find("unlock/password").is_none());
        r.state.gate_pin = rune::TextEdit::new("123456");
        tap(&mut r, "gate/unlock");
        assert!(r.state.vault.is_some(), "the correct PIN unlocks");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A biometric gate must not make the user press "Verify" again after the idle
    /// timer locked the vault: the unlock page itself owes one system prompt.
    #[test]
    fn idle_auto_lock_raises_the_platform_prompt() {
        let (mut state, dir) = fresh_pin_state("auto-gate");
        gate_config(&mut state, GateKind::Biometric);
        state.auto_lock_min = 1;
        state.last_interaction = 0.0;
        state.window_focused = true;
        let mut r = rt(state);
        // Exactly the limit: one frame, one poll at the deadline, no follow-up poll
        // that could take the test stub's verdict and clear the job before we look.
        r.frame(60.0);
        assert!(r.state.vault.is_none(), "the idle timer locked the vault");
        assert_eq!(r.state.screen, Screen::Unlock);
        assert_eq!(
            r.state.gate_job,
            Some(model::GateJob::Unlock),
            "the OS prompt is raised while the unlock page is drawn"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same idle lock, while another app is in front, must not pull the user out
    /// of it: the prompt waits for the focus gain that brings the window back.
    #[test]
    fn idle_auto_lock_waits_for_focus_before_prompting() {
        let (mut state, dir) = fresh_pin_state("auto-gate-blur");
        gate_config(&mut state, GateKind::Biometric);
        state.auto_lock_min = 1;
        state.last_interaction = 0.0;
        state.window_focused = false;
        let mut r = rt(state);
        r.frame(60.0);
        assert!(r.state.vault.is_none(), "the idle timer locked the vault");
        assert!(
            r.state.gate_job.is_none(),
            "no prompt while another app is in front"
        );
        assert!(r.state.auto_unlock_pending);
        // The focus callback consumes the arm through this exact call.
        assert!(r.state.resume_gate_unlock());
        assert_eq!(r.state.gate_job, Some(model::GateJob::Unlock));
        assert!(!r.state.auto_unlock_pending);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The platform prompt runs on a worker, so its verdict decides the switch, not the
    /// button press. A refused prompt must leave the PIN gate exactly as it was.
    #[test]
    fn a_refused_platform_prompt_leaves_the_pin_gate_in_place() {
        let (mut state, dir) = fresh_pin_state("gate-switch");
        state.set_pin_open = true;
        state.remember_pin = true;
        state.prefs.remember_pin = true;

        state.gate_job = Some(model::GateJob::Switch);
        assert!(state.finish_gate_job(false, 0.0));
        assert_eq!(
            state.gate_config.as_ref().unwrap().kind,
            crate::gate::GateKind::Pin,
            "a refused prompt never replaces the gate"
        );
        assert_eq!(state.auth_error, Some(crate::gate::FAILED_BIOMETRIC));
        assert!(state.set_pin_open, "the sheet stays open for a retry");
        assert!(state.remember_pin, "nothing proved the old PIN changed");

        state.gate_job = Some(model::GateJob::Switch);
        assert!(state.finish_gate_job(true, 0.0));
        assert_eq!(
            state.gate_config.as_ref().unwrap().kind,
            crate::gate::GateKind::Biometric
        );
        assert!(!state.set_pin_open, "the sheet closes after the switch");
        assert!(
            state.toast.is_some(),
            "the user is told the switch happened"
        );
        assert!(
            !state.remember_pin,
            "the marker proved only the old PIN and is dropped"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn changing_the_pin_does_not_touch_the_vault_key() {
        let (state, dir) = fresh_pin_state("pin-change");
        let mut r = rt(state);
        r.state.screen = Screen::Settings;
        settle(&mut r);
        tap(&mut r, "settings/gate");
        assert!(r.find("settings/pin").is_some());
        r.state.gate_current = rune::TextEdit::new("123456");
        r.state.gate_pin = rune::TextEdit::new("654321");
        r.state.gate_confirm = rune::TextEdit::new("654321");
        tap(&mut r, "pin/save");
        assert!(!r.state.set_pin_open);
        r.state.lock();
        r.state.gate_pin = rune::TextEdit::new("654321");
        assert!(
            r.state.unlock_with_gate(),
            "the new PIN opens the same vault"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Remember PIN" writes a keystore marker only after the PIN was proved; an
    /// empty field then opens the gate with one press, and the marker never holds
    /// the PIN itself.
    #[test]
    fn a_remembered_pin_opens_without_typing_it_again() {
        let (mut state, dir) = fresh_pin_state("remember-pin");
        state.set_remember_pin(true);
        assert!(
            state
                .key_store
                .load_slot(crate::keystore::REMEMBER_SLOT)
                .unwrap()
                .is_none(),
            "ticking the box alone proves nothing and writes no marker"
        );
        state.lock();
        state.gate_pin = rune::TextEdit::new("");
        assert!(!state.unlock_with_gate());
        assert_eq!(state.auth_error, Some("gate.remember_missing"));

        // Prove the PIN once; that is what arms the marker.
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate());
        let marker = state
            .key_store
            .load_slot(crate::keystore::REMEMBER_SLOT)
            .unwrap()
            .expect("marker stored after the PIN was proved");
        assert!(!marker.contains("123456"), "the PIN is never stored");

        state.lock();
        state.gate_pin = rune::TextEdit::new("");
        assert!(
            state.unlock_with_gate(),
            "the marker opens the gate without the PIN"
        );
        assert_eq!(state.screen, Screen::Codes);

        // A restart keeps the preference and the marker: the next launch is one press.
        let vault_path = state.vault_path.clone();
        let store = state.key_store.clone();
        state.lock();
        let mut restarted = State::new_at(dir.join("prefs.json"));
        restarted.vault_path = vault_path;
        restarted.key_store = store;
        assert!(restarted.remember_pin);
        assert!(
            !restarted.remember_ready,
            "a new process must not assume the marker before reading it"
        );
        restarted.refresh_remember_ready();
        assert!(
            restarted.remember_ready,
            "the marker is still in the platform store"
        );
        restarted.gate_pin = rune::TextEdit::new("");
        assert!(restarted.unlock_with_gate(), "{:?}", restarted.auth_error);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unticking_remember_pin_drops_the_marker() {
        let (mut state, dir) = fresh_pin_state("remember-off");
        state.set_remember_pin(true);
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate());
        assert!(state
            .key_store
            .load_slot(crate::keystore::REMEMBER_SLOT)
            .unwrap()
            .is_some());

        state.set_remember_pin(false);
        assert!(!state.prefs.remember_pin);
        assert!(state
            .key_store
            .load_slot(crate::keystore::REMEMBER_SLOT)
            .unwrap()
            .is_none());
        state.lock();
        state.gate_pin = rune::TextEdit::new("");
        assert!(!state.unlock_with_gate(), "no marker, no free pass");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_wrong_pin_never_arms_the_remember_marker() {
        let (mut state, dir) = fresh_pin_state("remember-wrong");
        state.set_remember_pin(true);
        state.lock();
        state.gate_pin = rune::TextEdit::new("000000");
        assert!(!state.unlock_with_gate());
        assert!(state
            .key_store
            .load_slot(crate::keystore::REMEMBER_SLOT)
            .unwrap()
            .is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn changing_the_pin_forgets_the_remembered_marker() {
        let (mut state, dir) = fresh_pin_state("remember-change");
        state.set_remember_pin(true);
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate());
        assert!(state
            .key_store
            .load_slot(crate::keystore::REMEMBER_SLOT)
            .unwrap()
            .is_some());

        state.open_pin_sheet();
        state.gate_current = rune::TextEdit::new("123456");
        state.gate_pin = rune::TextEdit::new("654321");
        state.gate_confirm = rune::TextEdit::new("654321");
        assert!(state.change_pin());
        assert!(!state.remember_pin);
        assert!(!state.prefs.remember_pin);
        assert!(state
            .key_store
            .load_slot(crate::keystore::REMEMBER_SLOT)
            .unwrap()
            .is_none());

        state.lock();
        state.gate_pin = rune::TextEdit::new("");
        assert!(!state.unlock_with_gate());
        state.gate_pin = rune::TextEdit::new("654321");
        assert!(state.unlock_with_gate(), "the new PIN still opens it");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_unlock_screen_draws_the_remember_box_and_keeps_it_selected() {
        let (state, dir) = fresh_pin_state("remember-ui");
        let mut state = state;
        state.lock();
        let mut r = rt(state);
        assert!(r.find("gate/remember").is_some());
        assert!(r.find("gate/remember-note").is_none());

        tap(&mut r, "gate/remember");
        assert!(r.state.remember_pin);
        assert!(r.state.prefs.remember_pin);
        assert!(r.find("gate/remember-note").is_some());
        let (_, check_y) = r.find("gate/remember").unwrap();
        let (_, warn_y) = r.find("gate/remember-note").unwrap();
        assert!(
            (check_y - warn_y).abs() <= 8.0,
            "the shared-device warning sits on the checkbox row"
        );

        // Only a proved PIN writes the marker; from then on the field itself says it
        // is remembered instead of looking like nothing was saved.
        r.state.gate_pin = rune::TextEdit::new("123456");
        tap(&mut r, "gate/unlock");
        assert!(r.state.vault.is_some());
        assert!(r.state.remember_ready);
        r.state.lock();
        settle(&mut r);
        assert!(r.state.remember_ready);

        // The PREFS file carries the choice across a restart, not just the in-memory state.
        let saved = crate::prefs::load_from(&dir.join("prefs.json")).unwrap();
        assert!(saved.remember_pin);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A tick that never saw a successful unlock (or a wiped OS store) must not show
    /// the "remembered" line: the next empty press would fail with an error.
    #[test]
    fn a_stale_remember_flag_without_marker_does_not_promise_a_free_open() {
        let (mut state, dir) = fresh_pin_state("remember-stale");
        state.set_remember_pin(true);
        state.refresh_remember_ready();
        assert!(!state.remember_ready, "no marker, nothing to promise");
        state.lock();
        let mut r = rt(state);
        settle(&mut r);
        assert!(r.state.remember_pin);
        assert!(!r.state.remember_ready);

        r.state.gate_pin = rune::TextEdit::new("");
        tap(&mut r, "gate/unlock");
        assert!(!r.state.remember_ready);
        assert_eq!(r.state.auth_error, Some("gate.remember_missing"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A remembered marker makes the field display-only: clicking it or pasting
    /// cannot type over the PIN, until "remember" is unticked.
    #[test]
    fn a_remembered_pin_locks_the_field_until_the_box_is_cleared() {
        let (mut state, dir) = fresh_pin_state("remember-locked");
        state.set_remember_pin(true);
        state.lock();
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate());
        state.lock();
        let mut r = rt(state);
        settle(&mut r);
        assert!(r.state.remember_ready);

        tap(&mut r, "gate/pin");
        r.paste("abcdef");
        r.frame(1.0 / 60.0);
        assert!(
            r.state.gate_pin.text.is_empty(),
            "the remembered field takes no text"
        );

        // Clearing the box unlocks the field again (it also drops the marker).
        tap(&mut r, "gate/remember");
        assert!(!r.state.remember_pin);
        settle(&mut r);
        tap(&mut r, "gate/pin");
        r.paste("abc");
        r.frame(1.0 / 60.0);
        assert_eq!(r.state.gate_pin.text, "abc");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Return in the unlock page's PIN field is the Unlock button: no mouse needed.
    #[test]
    fn enter_in_the_pin_field_unlocks() {
        let (state, dir) = fresh_pin_state("pin-enter");
        let mut r = rt(state);
        r.state.lock();
        settle(&mut r);
        r.state.gate_pin = rune::TextEdit::new("123456");
        r.update(|_, tx| tx.focus("gate/pin", true));
        settle(&mut r);
        r.key(KeyEvent {
            key: Key::Enter,
            mods: Default::default(),
        });
        settle(&mut r);
        assert!(r.state.vault.is_some(), "Return confirms the PIN");
        assert_eq!(r.state.screen, Screen::Codes);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Return on the first-run PIN form starts the app, exactly like the button.
    #[test]
    fn enter_on_the_first_run_pin_form_creates_the_vault() {
        let dir = temp_dir("pin-enter-setup");
        let mut state = State::new_at(dir.join("prefs.json"));
        state.vault_path = dir.join("vault.dat");
        state.creating = true;
        state.screen = Screen::Unlock;
        state.key_store = Arc::new(MemoryKeyStore::default());

        let mut r = rt(state);
        assert!(r.find("gate/pin").is_some(), "the PIN form is up");
        r.update(|s, tx| {
            s.gate_pin = rune::TextEdit::new("123456");
            s.gate_confirm = rune::TextEdit::new("123456");
            tx.focus("gate/confirm", true);
        });
        settle(&mut r);
        r.key(KeyEvent {
            key: Key::Enter,
            mods: Default::default(),
        });
        settle(&mut r);
        assert!(r.state.vault.is_some(), "Return starts the app");
        assert_eq!(r.state.screen, Screen::Codes);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Return in the change-PIN sheet saves the new PIN without reaching for Save.
    #[test]
    fn enter_in_the_pin_sheet_saves() {
        let (state, dir) = fresh_pin_state("pin-sheet-enter");
        let mut r = rt(state);
        r.state.screen = Screen::Settings;
        settle(&mut r);
        tap(&mut r, "settings/gate");
        r.update(|s, tx| {
            s.gate_current = rune::TextEdit::new("123456");
            s.gate_pin = rune::TextEdit::new("654321");
            s.gate_confirm = rune::TextEdit::new("654321");
            tx.focus("settings/pin-confirm", true);
        });
        settle(&mut r);
        r.key(KeyEvent {
            key: Key::Enter,
            mods: Default::default(),
        });
        settle(&mut r);
        assert!(!r.state.set_pin_open, "Return saves the new PIN");
        r.state.lock();
        r.state.gate_pin = rune::TextEdit::new("654321");
        assert!(
            r.state.unlock_with_gate(),
            "the new PIN opens the same vault"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn slash_focuses_search_and_escape_clears_it() {
        let mut r = rt(State::with_fixtures());
        r.key(KeyEvent {
            key: Key::Text("/".into()),
            mods: Default::default(),
        });
        r.frame(1.0 / 60.0);
        settle(&mut r);
        assert!(
            r.state.search.focused,
            "slash must focus the always-visible search field"
        );
        r.paste("git");
        settle(&mut r);
        assert_eq!(r.state.visible().len(), 1);
        r.key(KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        });
        r.frame(1.0 / 60.0);
        settle(&mut r);
        assert!(r.state.search.text.is_empty());
        assert_eq!(r.state.visible().len(), 3);
    }

    /// "解锁后 → 立即同步一次". The gap this guards: opening a vault that had
    /// cloud credentials configured used to leave everything at `Pending` until the user
    /// found the Cloud screen and pressed "sync now" by hand.
    #[test]
    fn opening_the_vault_with_credentials_owes_one_sync_round() {
        let (mut state, dir, _rk) = state_with_vault("gate-sync", 0);
        let cfg =
            crate::gate::configure_pin_at(&dir.join("gate.json"), "123456", "123456").unwrap();
        state.gate_config = Some(cfg);
        state.vault = None;
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate());
        assert!(state.credentials.is_none());
        assert!(
            !state.sync_due_after_unlock(),
            "a local-only vault must not schedule a round"
        );

        let creds = model::Credentials {
            account_id: "account-fixture".into(),
            database_id: "database-fixture".into(),
            database_name: "totp-vault-998".into(),
        };
        crate::cloud::save_credentials(
            &state.credential_path(),
            state.vault.as_ref().unwrap(),
            &creds,
            "cf-token-fixture",
        )
        .unwrap();

        state.lock();
        assert!(!state.unlock_sync, "locking drops the round that never ran");
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate());
        assert!(state.credentials.is_some());
        assert!(
            state.sync_due_after_unlock(),
            "a configured device owes a round on unlock"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unlock_round_is_skipped_when_fresh_or_already_running() {
        let dir = temp_dir("unlock-sync-policy");
        let vault_path = dir.join("vault.dat");
        let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault = Some(vault);
        state.credentials = Some(model::Credentials {
            account_id: "account-fixture".into(),
            database_id: "database-fixture".into(),
            database_name: "totp-vault-998".into(),
        });
        state.unlock_sync = true;

        state.last_sync_ms = model::now_ms();
        assert!(
            !state.sync_due_after_unlock(),
            "auto-lock then straight back in is not a new round"
        );

        state.last_sync_ms = 0;
        state.sync = model::SyncState::Running;
        assert!(
            !state.sync_due_after_unlock(),
            "a round in flight absorbs the request"
        );

        state.sync = model::SyncState::Idle;
        assert!(state.sync_due_after_unlock());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The cloud screen shows the device count and last-sync time of the last round,
    /// so opening it asks for one fresh round — throttled by the same 30 s gap as
    /// unlock and focus, and never in local-only mode.
    #[test]
    fn opening_the_cloud_screen_schedules_a_round() {
        let dir = temp_dir("cloud-open-sync");
        let vault_path = dir.join("vault.dat");
        let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault_path = vault_path;
        state.vault = Some(vault);
        state.credentials = Some(model::Credentials {
            account_id: "account-fixture".into(),
            database_id: "database-fixture".into(),
            database_name: "totp-vault-998".into(),
        });
        state.last_sync_ms = 0;
        state.open_cloud();
        assert_eq!(state.screen, Screen::Cloud);
        assert!(
            state.sync_due_after_unlock(),
            "entering the page asks for fresh numbers"
        );

        state.unlock_sync = false;
        state.last_sync_ms = model::now_ms();
        state.open_cloud();
        assert!(
            !state.sync_due_after_unlock(),
            "a round just landed; the page is already fresh"
        );

        state.credentials = None;
        state.unlock_sync = false;
        state.last_sync_ms = 0;
        state.open_cloud();
        assert!(
            !state.sync_due_after_unlock(),
            "local-only mode never dials out"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The bug this guards: `request_import`/`request_sync` used to run every Cloudflare
    /// round trip on the UI thread, so the OS drew an "application is not responding"
    /// dialog until the last database had been probed.
    #[test]
    fn import_returns_before_any_network_work_and_lands_through_poll() {
        let dir = temp_dir("import-async");
        let vault_path = dir.join("vault.dat");
        let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault_path = vault_path;
        state.vault = Some(vault);
        state.screen = Screen::Cloud;
        // Whitespace only: rejected without a single request, so the test never dials out.
        state.cloud_token = rune::TextEdit::new("   ");
        let mut r = rt(state);

        r.state.request_import(0.0);
        assert!(
            r.state.cloud_busy,
            "the handler must return with the job still in flight"
        );
        assert!(
            r.state.sync_error.is_none(),
            "no request may be attempted on the UI thread"
        );
        assert!(
            r.state.net_progress.is_some(),
            "a running job must publish its stage"
        );
        assert!(r.state.net_busy());
        assert!(
            !r.state.net_label().is_empty(),
            "the stage must have a human label"
        );

        for _ in 0..240 {
            r.frame(1.0 / 60.0);
            if r.state.sync_error.is_some() {
                break;
            }
        }
        assert_eq!(
            r.state.sync_error,
            Some("cloud.invalid_token"),
            "the worker's answer lands in poll"
        );
        assert!(!r.state.cloud_busy);
        assert!(r.state.net_progress.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Pasting a token is a request for the cloud's data: a successful import must start
    /// a round at once instead of waiting for the next unlock/focus trigger. The fixture
    /// has no credentials file on disk, so that round blocks at the local decrypt step
    /// before dialing — that block is the observable proof the round was scheduled.
    #[test]
    fn a_successful_import_schedules_a_round_immediately() {
        let dir = temp_dir("import-sync");
        let vault_path = dir.join("vault.dat");
        let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault_path = vault_path;
        state.vault = Some(vault);
        state.screen = Screen::Cloud;
        state.import_latest.request((), |_| {
            Ok(model::Credentials {
                account_id: "account-fixture".into(),
                database_id: "database-fixture".into(),
                database_name: "totp-vault-998".into(),
            })
        });
        let mut r = rt(state);
        for _ in 0..240 {
            r.frame(1.0 / 60.0);
            if r.state.sync_error.is_some() {
                break;
            }
        }
        assert!(
            r.state.credentials.is_some(),
            "the import answer lands in poll"
        );
        assert_eq!(
            r.state.sync_error,
            Some("cloud.invalid_token"),
            "a round started at once; it blocked on the missing local credential file"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Adding or deleting a key is a user action: with cloud credentials configured the
    /// round starts right away instead of waiting for the next unlock/focus trigger.
    #[test]
    fn editing_the_vault_schedules_a_cloud_round() {
        let dir = temp_dir("sync-after-edit");
        let vault_path = dir.join("vault.dat");
        let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault_path = vault_path;
        state.vault = Some(vault);
        state.credentials = Some(model::Credentials {
            account_id: "a".into(),
            database_id: "d".into(),
            database_name: "db".into(),
        });
        state.add.name = rune::TextEdit::new("new@example.com");
        state.add.secret =
            rune::TextEdit::new("2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q");
        state.add_entry().unwrap();
        state.persist().unwrap();
        assert!(state.edit_sync, "an add asks for a round");

        let mut r = rt(state);
        // No readable credentials on this device: the round blocks without dialing out.
        for _ in 0..3 {
            r.frame(1.0 / 60.0);
        }
        assert!(!r.state.edit_sync, "the ask is consumed exactly once");
        assert_eq!(r.state.sync, model::SyncState::Blocked);

        r.state.soft_delete(&fixture_key(1), 0.0);
        r.state.persist().unwrap();
        assert!(r.state.edit_sync, "a delete asks for a round too");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A round that started before a delete/undo landed must not resurrect its own
    /// snapshot: the persisted edit is newer and is pushed by the next round instead.
    #[test]
    fn a_round_does_not_undo_an_edit_persisted_while_it_ran() {
        let dir = temp_dir("stale-round");
        let (vault, _key) = totpvault_vault::v2::Vault::create(&dir.join("vault.dat")).unwrap();
        let mut state = State::with_fixtures_at(dir.join("prefs.json"));
        state.vault = Some(vault);
        state.sync = model::SyncState::Running;
        state.sync_seq = 1;
        state.edit_seq = 2;
        let mut stale = state.entries[1].clone();
        stale.hlc.wall = 1;
        let mut local = state.entries[1].clone();
        local.plain.name = "renamed".into();
        local.hlc.wall = 9;
        state.entries[1] = local;
        state.sync_latest.request((), move |_| {
            Ok(crate::cloud::SyncReport {
                entries: vec![stale],
                deleted: Vec::new(),
                records: Vec::new(),
                device_count: 1,
                pushed: 1,
                pulled: 0,
                conflicts: 0,
            })
        });
        let mut r = rt(state);
        for _ in 0..120 {
            r.frame(1.0 / 60.0);
            if r.state.sync == model::SyncState::Idle {
                break;
            }
        }
        assert_eq!(
            r.state.sync,
            model::SyncState::Idle,
            "the injected round landed"
        );
        assert_eq!(
            r.state.entries[1].plain.name, "renamed",
            "the stale snapshot must not win"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A round's merged records must be written to the vault file. Before this a
    /// pulled account only lived in memory, so the next unlock rebuilt the list from
    /// the old file and the account vanished; a remote delete came back the same way.
    #[test]
    fn a_synced_round_is_persisted_across_a_relock() {
        let (mut state, dir) = fresh_pin_state("sync-land");
        let plain = totpvault_vault::v2::PlainRecord {
            name: "remote@example.com".into(),
            issuer: "Example".into(),
            secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        };
        let account = totpvault_vault::v2::account_key(&plain.secret);
        let record = state
            .vault
            .as_ref()
            .unwrap()
            .encrypt(&plain, &account, 1, (900, 0, "other-device".into()))
            .unwrap();
        let entry = model::Entry::from_record(state.vault.as_ref().unwrap(), &record).unwrap();
        state.sync = model::SyncState::Running;
        state.sync_seq = state.edit_seq;
        let landed = account.clone();
        state.sync_latest.request((), move |_| {
            Ok(crate::cloud::SyncReport {
                entries: vec![entry],
                deleted: Vec::new(),
                records: vec![record],
                device_count: 2,
                pushed: 0,
                pulled: 1,
                conflicts: 0,
            })
        });
        let mut r = rt(state);
        for _ in 0..120 {
            r.frame(1.0 / 60.0);
            if r.state.sync == model::SyncState::Idle {
                break;
            }
        }
        assert_eq!(
            r.state.sync,
            model::SyncState::Idle,
            "the injected round landed"
        );
        assert_eq!(r.state.entries.len(), 1);

        // A relock rebuilds everything from the file: only what was saved survives.
        r.state.lock();
        r.state.gate_pin = rune::TextEdit::new("123456");
        assert!(r.state.unlock_with_gate(), "{:?}", r.state.auth_error);
        let restored = r
            .state
            .entries
            .iter()
            .find(|e| e.key == landed)
            .expect("a pulled account must survive the relock");
        assert_eq!(
            restored.plain.name, "remote@example.com",
            "the payload, not just metadata"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_remote_delete_is_not_resurrected_by_the_local_file() {
        let (mut state, dir) = fresh_pin_state("sync-delete");
        state.add.name = rune::TextEdit::new("alice@example.com");
        state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        state.add_entry().unwrap();
        state.persist().unwrap();
        let key = state.entries[0].key.clone();
        state.sync = model::SyncState::Running;
        state.sync_seq = state.edit_seq;
        let deleted = key.clone();
        state.sync_latest.request((), move |_| {
            Ok(crate::cloud::SyncReport {
                entries: Vec::new(),
                deleted: vec![deleted],
                records: Vec::new(),
                device_count: 1,
                pushed: 0,
                pulled: 0,
                conflicts: 0,
            })
        });
        let mut r = rt(state);
        for _ in 0..120 {
            r.frame(1.0 / 60.0);
            if r.state.sync == model::SyncState::Idle {
                break;
            }
        }
        assert!(r.state.entries.is_empty(), "the remote tombstone wins");
        r.state.lock();
        r.state.gate_pin = rune::TextEdit::new("123456");
        assert!(r.state.unlock_with_gate(), "{:?}", r.state.auth_error);
        assert!(
            r.state.entries.iter().all(|e| e.key != key),
            "a hard delete that was never written down comes back on the next unlock"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A trashed entry is loaded without its secret, keeping only the name and issuer
    /// the trash shows. Restoring it must decrypt the retained payload; writing the
    /// display-only placeholder back would erase the account on this device and push
    /// the erasure to every other one.
    #[test]
    fn restoring_a_trashed_entry_brings_its_payload_back() {
        let (mut state, dir) = fresh_pin_state("restore-payload");
        state.add.name = rune::TextEdit::new("alice@example.com");
        state.add.issuer = rune::TextEdit::new("Example");
        state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        state.add_entry().unwrap();
        state.persist().unwrap();
        let key = state.entries[0].key.clone();
        state.soft_delete(&key, 0.0);
        state.persist().unwrap();

        state.lock();
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate(), "{:?}", state.auth_error);
        assert!(state
            .entries
            .iter()
            .find(|e| e.key == key)
            .unwrap()
            .is_trashed());
        let trashed = state.entries.iter().find(|e| e.key == key).unwrap();
        assert_eq!(
            trashed.plain.name, "alice@example.com",
            "the trash can still name the account"
        );
        assert_eq!(trashed.plain.issuer, "Example");
        assert!(
            trashed.plain.secret.is_empty(),
            "but its secret is not kept in memory"
        );

        assert!(state.restore(&key));
        state.persist().unwrap();
        let restored = state.entries.iter().find(|e| e.key == key).unwrap();
        assert_eq!(
            restored.plain.name, "alice@example.com",
            "the payload came back"
        );

        state.lock();
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate(), "{:?}", state.auth_error);
        let again = state.entries.iter().find(|e| e.key == key).unwrap();
        assert_eq!(
            again.plain.name, "alice@example.com",
            "and it was written down"
        );
        assert!(again.is_active());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A permanent delete keeps a tombstone with no payload. It must still save and
    /// push (so the other devices learn about it) and must not break the next unlock.
    #[test]
    fn purging_a_trashed_entry_leaves_an_empty_tombstone() {
        let (mut state, dir) = fresh_pin_state("purge-tombstone");
        state.add.name = rune::TextEdit::new("alice@example.com");
        state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        state.add_entry().unwrap();
        state.persist().unwrap();
        let key = state.entries[0].key.clone();
        state.soft_delete(&key, 0.0);
        state.persist().unwrap();
        state.purge(&key);
        state.persist().unwrap();

        state.lock();
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate(), "{:?}", state.auth_error);
        let tombstone = state.entries.iter().find(|e| e.key == key).unwrap();
        assert!(tombstone.is_purged(), "a permanent delete stays a marker");
        assert!(!tombstone.is_trashed(), "and is not listed in the trash");
        assert!(tombstone.plain.name.is_empty());
        assert!(state.trashed().iter().all(|e| e.key != key));
        let record = state
            .vault
            .as_ref()
            .unwrap()
            .records()
            .iter()
            .find(|r| r.key == key)
            .unwrap();
        assert!(
            record.ct.is_empty(),
            "no payload is kept for a permanent delete"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A new edit must sort above every HLC this device has already persisted, even
    /// after a restart or a wall clock that moved backwards; otherwise the cloud's
    /// conditional upsert rejects it and the remote copy keeps winning.
    #[test]
    fn reopening_the_vault_keeps_the_hlc_high_water_mark() {
        let (mut state, dir) = fresh_pin_state("hlc-watermark");
        let future = model::now_ms() + 86_400_000;
        let plain = totpvault_vault::v2::PlainRecord {
            name: "future@example.com".into(),
            issuer: "Example".into(),
            secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        };
        let account = totpvault_vault::v2::account_key(&plain.secret);
        let record = state
            .vault
            .as_ref()
            .unwrap()
            .encrypt(&plain, &account, 1, (future, 0, "other".into()))
            .unwrap();
        state.vault.as_mut().unwrap().save(vec![record]).unwrap();

        state.lock();
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate(), "{:?}", state.auth_error);
        state.add.name = rune::TextEdit::new("alice@example.com");
        state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
        state.add_entry().unwrap();
        state.persist().unwrap();

        let created = state
            .entries
            .iter()
            .find(|e| e.plain.name == "alice@example.com")
            .unwrap();
        assert!(
            created.hlc.wall >= future,
            "a fresh edit took an HLC below the persisted high-water mark"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn progress_card_names_the_stage_and_warns_when_slow() {
        let mut state = State::with_fixtures();
        scene_cloud_syncing(&mut state);
        let mut r = rt(state);
        assert!(r.find("cloud/progress").is_some());
        assert_eq!(r.state.net_label(), crate::i18n::t("cloud.step_push"));
        assert!(
            r.find("cloud/progress/slow").is_some(),
            "a 14s wait must say it is still working"
        );

        r.state.net_started_ms = model::now_ms();
        settle(&mut r);
        assert!(
            r.find("cloud/progress/slow").is_none(),
            "a fresh job shows no slow note"
        );
    }

    #[test]
    fn probe_stage_counts_databases() {
        let mut state = State::with_fixtures();
        scene_cloud_importing(&mut state);
        let label = state.net_label();
        assert!(
            label.contains("2/5"),
            "probe progress must show n of m, got {label}"
        );
        assert_eq!(state.net_elapsed(), 9);
    }

    #[test]
    fn backup_dot_reflects_cloud_state() {
        use crate::theme::theme;
        let mut state = State::with_fixtures();
        let t = theme(true);
        let e = &state.entries[0];
        assert_eq!(state.backup_color(e, &t), t.line_strong);
        state.credentials = Some(model::Credentials {
            account_id: "a".into(),
            database_id: "d".into(),
            database_name: "db".into(),
        });
        assert_eq!(state.backup_color(e, &t), t.ok);
        let mut dirty = state.entries[1].clone();
        dirty.dirty = true;
        assert_eq!(state.backup_color(&dirty, &t), t.warn);
        state.sync = model::SyncState::Blocked;
        assert_eq!(state.backup_color(e, &t), t.danger);
    }

    #[test]
    fn google_transfer_previews_before_it_writes_anything() {
        let (mut state, _dir) = fresh_pin_state("google-preview");
        let before = state.entries.len();
        state.read_google_transfer(GOOGLE_SAMPLE_URI);
        assert_eq!(state.google_import.accounts.len(), 1);
        assert_eq!(
            state.entries.len(),
            before,
            "a scan must not add accounts by itself"
        );
        assert!(state.google_import.error.is_none());
    }

    #[test]
    fn google_transfer_rejects_bad_images_and_keeps_the_vault_intact() {
        let (mut state, _dir) = fresh_pin_state("google-bad");
        let before = state.entries.len();
        state.read_google_transfer("otpauth://totp/x?secret=JBSWY3DPEB3W64TMMQ");
        assert_eq!(state.google_import.error, Some("google.invalid"));
        assert!(state.google_import.accounts.is_empty());
        assert_eq!(state.entries.len(), before);
    }

    #[test]
    fn google_transfer_imports_accounts_and_overwrites_a_second_scan() {
        let (mut state, _dir) = fresh_pin_state("google-import");
        let before = state.entries.len();
        state.read_google_transfer(GOOGLE_SAMPLE_URI);
        assert_eq!(state.import_google_accounts(), 1);
        assert_eq!(state.entries.len(), before + 1);
        let added = state.entries.last().unwrap().clone();
        assert_eq!(added.plain.name, "alice@google.com");
        assert_eq!(added.plain.issuer, "Example");
        assert!(added.dirty, "the new record must be written on persist");
        // The secret is the identity: re-scanning the same code refreshes that one
        // record instead of adding a second one (and the count still reports it).
        state.read_google_transfer(GOOGLE_SAMPLE_URI);
        assert_eq!(state.import_google_accounts(), 1);
        assert_eq!(
            state.entries.len(),
            before + 1,
            "the duplicate overwrote the same record"
        );
        state.persist().unwrap();
        // A fresh unlock sees exactly the imported account.
        let mut reopened = State::with_fixtures_at(state.prefs_path.clone());
        reopened.vault_path = state.vault_path.clone();
        reopened.key_store = state.key_store.clone();
        reopened.gate_config = state.gate_config.clone();
        reopened.gate_pin = rune::TextEdit::new("123456");
        assert!(reopened.unlock_with_gate(), "{:?}", reopened.auth_error);
        assert!(reopened
            .entries
            .iter()
            .any(|e| e.plain.name == "alice@google.com"));
    }

    #[test]
    fn google_transfer_locks_discard_pending_seeds() {
        let (mut state, _dir) = fresh_pin_state("google-lock");
        state.read_google_transfer(GOOGLE_SAMPLE_URI);
        assert!(!state.google_import.accounts.is_empty());
        state.lock();
        assert!(state.google_import.accounts.is_empty());
    }

    #[test]
    fn google_import_screen_paste_and_confirm_end_to_end() {
        let (mut state, _dir, _rk) = state_with_vault("google-ui", 0);
        state.screen = Screen::ImportGoogle;
        state.read_google_transfer(GOOGLE_SAMPLE_URI);
        let mut r = rt(state);
        assert!(r.find("google/paste").is_some());
        assert!(r.find("google/preview").is_some());
        tap(&mut r, "google/import");
        assert_eq!(
            r.state.entries.len(),
            1,
            "the confirm button must write the preview"
        );
        assert_eq!(r.state.screen, Screen::Codes);
        assert!(r.state.toast.is_some());
    }

    // ---- camera QR scan ----------------------------------------------------------------

    #[test]
    fn scanning_headless_degrades_without_opening_a_device() {
        // fixtures have camera_allowed = false: the camera screen must degrade, not panic.
        let mut state = State::with_fixtures();
        state.open_scan(crate::model::ScanTarget::AddAccount);
        assert_eq!(state.screen, Screen::Scan);
        assert_eq!(
            state.scan.phase,
            crate::model::ScanPhase::Error("scan.no_camera")
        );
        let r = rt(state);
        assert!(
            r.find("scan/preview").is_some(),
            "the preview panel always renders"
        );
        assert!(
            r.find("scan/preview-empty").is_some(),
            "a degraded scan shows the empty preview"
        );
        assert!(
            r.find("scan/from-image").is_none(),
            "the image picker lives on the add-account page, not the scan screen"
        );
    }

    #[test]
    fn camera_hit_fills_the_add_form_and_fails_closed_on_garbage() {
        let mut state = State::with_fixtures();
        state.open_scan(crate::model::ScanTarget::AddAccount);
        state.apply_scan_text(
            "otpauth://totp/Example:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example",
        );
        assert_eq!(
            state.screen,
            Screen::Add,
            "a good URI lands on the prefilled form"
        );
        assert_eq!(state.add.name.text, "alice@example.com");
        assert_eq!(state.add.issuer.text, "Example");
        assert_eq!(state.add.error, None);

        // A Google export code is recognised from the same add-account scan and goes to its
        // preview screen: many seeds must never be written without confirmation.
        let mut google = State::with_fixtures();
        google.open_scan(crate::model::ScanTarget::AddAccount);
        google.apply_scan_text(GOOGLE_SAMPLE_URI);
        assert_eq!(google.screen, Screen::ImportGoogle);
        assert!(!google.google_import.accounts.is_empty());

        // A different, non-matching code must not leak into the form.
        let mut bad = State::with_fixtures();
        bad.open_scan(crate::model::ScanTarget::AddAccount);
        bad.apply_scan_text("https://example.com/not-a-code");
        assert_eq!(bad.screen, Screen::Add);
        assert_eq!(bad.add.error, Some("add.invalid"));
    }

    /// The add-account scanner must tell this app's plaintext transfer code apart from
    /// Google's migration code and from a single provisioning URI.
    #[test]
    fn add_page_distinguishes_app_transfer_google_and_single_codes() {
        let records: Vec<_> = State::with_fixtures()
            .entries
            .iter()
            .map(|e| e.plain.clone())
            .collect();
        let transfer_uri = totpvault_vault::transfer::build(&records).unwrap().batches[0].clone();

        let mut app = State::with_fixtures();
        app.open_scan(crate::model::ScanTarget::AddAccount);
        app.apply_scan_text(&transfer_uri);
        assert_eq!(app.screen, Screen::ImportTransfer);
        assert_eq!(app.transfer_import.accounts, records);
        assert_eq!(app.transfer_import.error, None);

        let mut google = State::with_fixtures();
        google.open_scan(crate::model::ScanTarget::AddAccount);
        google.apply_scan_text(GOOGLE_SAMPLE_URI);
        assert_eq!(google.screen, Screen::ImportGoogle);
        assert!(!google.google_import.accounts.is_empty());

        let mut single = State::with_fixtures();
        single.open_scan(crate::model::ScanTarget::AddAccount);
        single.apply_scan_text(
            "otpauth://totp/Example:alice@example.com?secret=JBSWY3DPEHPK3PXP&issuer=Example",
        );
        assert_eq!(single.screen, Screen::Add);
        assert_eq!(single.add.name.text, "alice@example.com");
    }

    /// A targeted scan of the wrong format fails closed on its own preview, rather than
    /// silently importing the other app's payload.
    #[test]
    fn transfer_and_google_targets_do_not_cross_import() {
        let records: Vec<_> = State::with_fixtures()
            .entries
            .iter()
            .map(|e| e.plain.clone())
            .collect();
        let transfer_uri = totpvault_vault::transfer::build(&records).unwrap().batches[0].clone();

        let mut app = State::with_fixtures();
        app.open_scan(crate::model::ScanTarget::VaultTransfer);
        app.apply_scan_text(GOOGLE_SAMPLE_URI);
        assert_eq!(app.screen, Screen::ImportTransfer);
        assert_eq!(app.transfer_import.error, Some("transfer.invalid"));

        let mut google = State::with_fixtures();
        google.open_scan(crate::model::ScanTarget::GoogleTransfer);
        google.apply_scan_text(&transfer_uri);
        assert_eq!(google.screen, Screen::ImportGoogle);
        assert_eq!(google.google_import.error, Some("google.invalid"));
    }

    /// Importing a same-app code keeps a period Google's format cannot carry.
    #[test]
    fn transfer_import_preserves_period() {
        let mut state = State::with_fixtures();
        let mut records: Vec<_> = state.entries.iter().map(|e| e.plain.clone()).collect();
        records[0].period = 60;
        let uri = totpvault_vault::transfer::build(&records).unwrap().batches[0].clone();

        state.entries.clear();
        state.read_transfer(&uri);
        assert_eq!(state.transfer_import.accounts, records);
        assert_eq!(state.import_transfer_accounts(), records.len());
        let imported = state
            .entries
            .iter()
            .find(|e| e.key == totpvault_vault::v2::account_key(&records[0].secret))
            .unwrap();
        assert_eq!(imported.plain.period, 60);
    }

    /// Duplicate secrets inside one batch are dropped before the preview, so a repeated
    /// account is not counted twice.
    #[test]
    fn transfer_import_drops_duplicates_in_one_batch() {
        let mut state = State::with_fixtures();
        let record = state.entries[0].plain.clone();
        let uri = totpvault_vault::transfer::build(&[record.clone(), record.clone()])
            .unwrap()
            .batches[0]
            .clone();
        state.entries.clear();
        state.read_transfer(&uri);
        assert_eq!(state.transfer_import.accounts.len(), 1);
        assert_eq!(state.transfer_import.skipped_duplicate, 1);
    }

    /// The secret field takes a Base32 key or a pasted otpauth URI: a URI unpacks into the
    /// name/issuer fields so the user reviews what will actually be saved.
    #[test]
    fn pasting_a_uri_unpacks_it_into_the_add_form() {
        let mut r = rt(State::with_fixtures());
        tap(&mut r, "nav/add");
        tap(&mut r, "add/secret");
        r.paste("otpauth://totp/Example:alice@example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXQ&issuer=Example");
        settle(&mut r);
        assert_eq!(r.state.add.secret.text, "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXQ");
        assert_eq!(r.state.add.name.text, "alice@example.com");
        assert_eq!(r.state.add.issuer.text, "Example");
        assert_eq!(r.state.add.error, None);
        tap(&mut r, "add/save");
        assert_eq!(r.state.screen, Screen::Codes);
        assert_eq!(r.state.entries.len(), 4);
    }

    /// The edit form's key is the account's identity: it is disabled, so a press takes no
    /// focus or caret and a paste cannot change it.
    #[test]
    fn the_edit_key_takes_no_focus_or_paste() {
        let mut state = State::with_fixtures();
        scene_edit(&mut state);
        let before = state.add.secret.text.clone();
        let mut r = rt(state);
        tap(&mut r, "add/secret");
        r.paste("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
        settle(&mut r);
        assert!(
            !r.state.add.secret.focused,
            "the disabled key takes no focus"
        );
        assert_eq!(r.state.add.secret.text, before);
    }

    #[test]
    fn camera_hit_routes_google_targets_to_their_preview() {
        let mut a = State::with_fixtures();
        a.open_scan(crate::model::ScanTarget::GoogleTransfer);
        a.apply_scan_text(GOOGLE_SAMPLE_URI);
        assert_eq!(
            a.screen,
            Screen::ImportGoogle,
            "Google code goes to its preview"
        );
        assert!(!a.google_import.accounts.is_empty());

        // The Google target accepts migration payloads only; a single account URI fails
        // closed instead of being imported through the wrong path.
        let mut b = State::with_fixtures();
        b.open_scan(crate::model::ScanTarget::GoogleTransfer);
        b.apply_scan_text("otpauth://totp/x?secret=JBSWY3DPEB3W64TMMQ");
        assert_eq!(b.screen, Screen::ImportGoogle);
        assert_eq!(b.google_import.error, Some("google.invalid"));
        assert!(b.google_import.accounts.is_empty());
    }

    /// Desktop only: one press starts the automatic capture. Headless runs must never reach
    /// for the portal or a screenshot tool; they explain on the add form instead.
    #[test]
    fn screen_scan_is_a_desktop_option_and_never_runs_headless() {
        if !crate::screen::supported() {
            return;
        }
        let mut state = State::with_fixtures();
        state.screen = Screen::Add;
        let mut r = rt(state);
        assert!(
            r.find("add/from-screen").is_some(),
            "desktop entry is visible"
        );
        tap(&mut r, "add/from-screen");
        assert_eq!(r.state.add.error, Some("scan.screen_unavailable"));
        assert_eq!(r.state.screen, Screen::Add);
    }

    /// Both automatic steps are visible on the form: the first shot, then the retry that moves
    /// the window aside when the code was covered.
    #[test]
    fn the_screen_scan_shows_each_step_on_the_form() {
        let mut state = State::with_fixtures();
        state.screen = Screen::Add;
        state.scan.phase = crate::model::ScanPhase::Capturing;
        let mut r = rt(state);
        let [_, y, _, h] = r.presented("add/screen-hint").unwrap().0;
        assert!(y > 0.0 && h > 0.0, "the capturing step is on the form");

        r.update(|s, tx| {
            s.scan.phase = crate::model::ScanPhase::Retrying;
            tx.instant();
        });
        r.frame(0.0);
        settle(&mut r);
        assert!(
            r.presented("add/screen-hint").is_some(),
            "the retry step replaces the first one"
        );
        assert_eq!(r.state.screen, Screen::Add);
    }

    /// A screen hit goes through the same strict parser as a camera frame, so a non-TOTP QR on
    /// the desktop fails closed instead of filling the form.
    #[test]
    fn a_screen_hit_fills_the_add_form_and_rejects_garbage() {
        let mut state = State::with_fixtures();
        state.screen = Screen::Add;
        state.scan.phase = crate::model::ScanPhase::Capturing;
        let mut r = rt(state);
        r.update(|s, tx| {
            s.finish_screen_scan(
                Ok("otpauth://totp/Example:alice?secret=JBSWY3DPEHPK3PXP&issuer=Example".into()),
                tx,
            )
        });
        r.frame(0.0);
        assert_eq!(r.state.screen, Screen::Add);
        assert_eq!(r.state.add.name.text, "alice");

        let mut bad = State::with_fixtures();
        bad.screen = Screen::Add;
        // A result that lands after the retry started must still be accepted.
        bad.scan.phase = crate::model::ScanPhase::Retrying;
        let mut r = rt(bad);
        r.update(|s, tx| s.finish_screen_scan(Ok("https://example.com".into()), tx));
        r.frame(0.0);
        assert_eq!(r.state.add.error, Some("add.invalid"));
        assert_eq!(r.state.screen, Screen::Add);
    }

    /// The same screen entry also accepts a Google Authenticator multi-account transfer code,
    /// which opens the preview instead of filling the single-account form.
    #[test]
    fn a_screen_hit_opens_the_google_preview_for_a_migration_code() {
        let mut state = State::with_fixtures();
        state.screen = Screen::Add;
        state.scan.phase = crate::model::ScanPhase::Capturing;
        let mut r = rt(state);
        r.update(|s, tx| s.finish_screen_scan(Ok(GOOGLE_SAMPLE_URI.into()), tx));
        r.frame(0.0);
        assert_eq!(r.state.screen, Screen::ImportGoogle);
        assert!(!r.state.google_import.accounts.is_empty());
    }

    /// A failed screen capture explains itself on the add form and stays there.
    #[test]
    fn a_failed_screen_capture_explains_itself() {
        let mut state = State::with_fixtures();
        state.screen = Screen::Add;
        state.scan.phase = crate::model::ScanPhase::Capturing;
        let mut r = rt(state);
        r.update(|s, tx| s.finish_screen_scan(Err("scan.screen_missing"), tx));
        r.frame(0.0);
        assert_eq!(r.state.add.error, Some("scan.screen_missing"));
        assert_eq!(r.state.screen, Screen::Add);
    }

    #[test]
    fn leaving_the_scan_screen_stops_the_capture_session() {
        let mut state = State::with_fixtures();
        state.open_scan(crate::model::ScanTarget::AddAccount);
        // Simulate the thread having started even though capture is disabled in tests.
        state
            .scan
            .stop
            .store(false, std::sync::atomic::Ordering::Relaxed);
        state.go(Screen::Codes);
        assert!(state.scan.stop.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(state.scan.phase, crate::model::ScanPhase::Idle);
    }

    /// A permanent delete is not a longer trash timer: it disappears from the trash
    /// immediately, cannot be restored, and keeps only a no-payload marker.
    #[test]
    fn a_permanent_delete_leaves_the_trash_and_cannot_be_restored() {
        let mut state = State::with_fixtures();
        let key = fixture_key(1);
        state.soft_delete(&key, 0.0);
        assert_eq!(state.trashed().len(), 1);

        state.purge(&key);
        assert!(
            state.trashed().iter().all(|e| e.key != key),
            "a purged account is not a trash row"
        );
        assert!(!state.restore(&key), "there is no restore path from purged");
        let marker = state.entries.iter().find(|e| e.key == key).unwrap();
        assert!(marker.is_purged());
        assert!(marker.plain.name.is_empty() && marker.plain.secret.is_empty());
        assert!(
            state.undo_key.is_none(),
            "the old undo toast must not resurrect it"
        );
        assert!(state.confirm_purge.is_none());
    }

    /// Re-adding the same secret is the one explicit way back from a permanent delete.
    /// It must set the one-shot `force` marker that lets a newer row beat the tombstone.
    #[test]
    fn a_purged_key_can_be_readded_explicitly() {
        let mut state = State::with_fixtures();
        let key = fixture_key(1);
        let secret = state
            .entries
            .iter()
            .find(|e| e.key == key)
            .unwrap()
            .plain
            .secret
            .clone();
        state.soft_delete(&key, 0.0);
        state.purge(&key);
        assert!(state
            .entries
            .iter()
            .find(|e| e.key == key)
            .unwrap()
            .is_purged());

        state.add.name = rune::TextEdit::new("AWS again");
        state.add.secret = rune::TextEdit::new(&secret);
        assert_eq!(state.add_entry(), Ok(()));
        let readded = state.entries.iter().find(|e| e.key == key).unwrap();
        assert!(readded.is_active());
        assert!(readded.force, "an explicit re-add may beat the older purge");
        assert_eq!(readded.plain.name, "AWS again");
    }

    /// A failed vault write must not clear the pending flag. Before this, the loop in
    /// `persist` cleared it before `Vault::save`, so a disk error silently dropped the
    /// edit from every later save while the bumped `rev` could still reach the cloud.
    #[test]
    fn a_failed_save_keeps_the_edit_pending_and_retries() {
        let (mut state, dir, _) = state_with_vault("persist-retry", 1);
        let entries: Vec<model::Entry> = {
            let vault = state.vault.as_ref().unwrap();
            vault
                .records()
                .iter()
                .map(|r| model::Entry::from_record(vault, r).unwrap())
                .collect()
        };
        state.entries = entries;
        let path = state.vault_path.clone();
        let key = state.entries[0].key.clone();
        state.entries[0].plain.name = "renamed@example.com".into();
        state.entries[0].dirty = true;

        // Another writer touched the file: the session fingerprint no longer matches.
        let original = std::fs::read(&path).unwrap();
        let mut tampered = original.clone();
        tampered.push(0);
        std::fs::write(&path, &tampered).unwrap();
        assert!(state.persist().is_err(), "a changed file must fail closed");
        assert!(
            state.entries[0].dirty,
            "a failed save must leave the entry pending for the next attempt"
        );

        // Put the exact bytes back; the retry must now write the edit.
        std::fs::write(&path, &original).unwrap();
        state.persist().unwrap();
        assert!(!state.entries[0].dirty);
        let vault = state.vault.as_ref().unwrap();
        let rec = vault.records().iter().find(|r| r.key == key).unwrap();
        assert_eq!(vault.decrypt(rec).unwrap().name, "renamed@example.com");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Expiry on unlock clears the local payload without minting a new HLC. A restore
    /// made on an offline device inside the 90-day window must not lose to "now".
    #[test]
    fn expired_trash_is_cleared_on_unlock_without_bumping_the_hlc() {
        let (mut state, dir) = fresh_pin_state("expire-local");
        state.add.name = rune::TextEdit::new("alice@example.com");
        state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        state.add_entry().unwrap();
        state.persist().unwrap();
        let key = state.entries[0].key.clone();
        state.soft_delete(&key, 0.0);
        state.entries[0].deleted_at = model::now_ms() - 91 * 86_400_000;
        state.entries[0].dirty = true;
        state.persist().unwrap();
        let before = state.entries[0].hlc.clone();

        state.lock();
        state.gate_pin = rune::TextEdit::new("123456");
        assert!(state.unlock_with_gate(), "{:?}", state.auth_error);
        let marker = state.entries.iter().find(|e| e.key == key).unwrap();
        assert!(marker.is_purged());
        assert!(state.trashed().is_empty());
        assert_eq!(marker.hlc, before, "expiry is not a user edit");
        let record = state
            .vault
            .as_ref()
            .unwrap()
            .records()
            .iter()
            .find(|r| r.key == key)
            .unwrap();
        assert!(record.ct.is_empty(), "the local payload is gone");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A purge that lands while the edit sheet is open must close it. Saving then would
    /// create a newer row and silently resurrect the account.
    #[test]
    fn a_remote_purge_closes_the_open_editor() {
        let mut state = State::with_fixtures();
        let key = fixture_key(1);
        state.screen = Screen::Edit;
        state.edit_key = Some(key.clone());
        state.selected_key = Some(key.clone());
        let entries = state.entries.clone();
        state.apply_sync(crate::cloud::SyncReport {
            entries,
            deleted: vec![key.clone()],
            records: Vec::new(),
            device_count: 0,
            pushed: 0,
            pulled: 0,
            conflicts: 0,
        });
        assert!(state.edit_key.is_none());
        assert!(state.selected_key.is_none());
        assert_eq!(state.screen, Screen::Codes);
    }

    /// A transfer is an account transfer: trash and permanent markers never travel in it.
    #[test]
    fn transfer_excludes_trash_and_purged_records() {
        let (mut state, dir) = fresh_pin_state("transfer-active-only");
        state.add.name = rune::TextEdit::new("keep@example.com");
        state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        state.add_entry().unwrap();
        state.add.name = rune::TextEdit::new("gone@example.com");
        state.add.secret = rune::TextEdit::new("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP");
        state.add_entry().unwrap();
        state.persist().unwrap();
        let gone = state
            .entries
            .iter()
            .find(|e| e.plain.name == "gone@example.com")
            .unwrap()
            .key
            .clone();
        state.soft_delete(&gone, 0.0);
        state.purge(&gone);
        state.persist().unwrap();

        assert!(state.build_transfer_export());
        let frames = state.transfer_qr_frames.clone();
        assert_eq!(frames.len(), 1);
        let batch = totpvault_vault::transfer::parse_uri(&frames[0]).unwrap();
        assert_eq!(
            batch.accounts.len(),
            1,
            "only the active account is exported"
        );
        assert_eq!(batch.accounts[0].name, "keep@example.com");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Pseudo-localisation wraps every English string in `[!! … !!]` (~30% wider). A
    /// layout that clips a German or French translation fails here, in CI, instead of
    /// on someone's phone.
    #[test]
    fn pseudo_localised_text_does_not_overflow_its_container() {
        let dir = temp_dir("pseudo-overflow");
        let _pseudo = crate::i18n::pseudo::enable();
        for &(name, scene) in SCENES {
            let mut state = State::with_fixtures_at(dir.join(format!("{name}.json")));
            scene(&mut state);
            let mut r = rt(state);
            settle(&mut r);
            let elements = r.elements();
            let mut rects = std::collections::HashMap::new();
            for element in &elements {
                rects.insert(element.path.as_str(), element.rect);
            }
            for element in elements.iter().filter(|e| e.text.is_some()) {
                let Some((parent, _)) = element.path.rsplit_once('/') else {
                    continue;
                };
                let Some(container) = rects.get(parent) else {
                    continue;
                };
                let right = element.rect[0] + element.rect[2];
                let limit = container[0] + container[2] + 0.5;
                assert!(
                    right <= limit,
                    "{name}: `{}` overflows its container ({right:.1} > {limit:.1})",
                    element.text.as_deref().unwrap_or("")
                );
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
