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
mod scenes;
mod screen;
mod theme;
mod ui;
mod view;

use rune::{App, AppSpec, Key, KeyEvent, Tx, WindowOptions};

use model::{Screen, State, PHONE_H, PHONE_W, TITLEBAR_H, WINDOW_H_MAX, WINDOW_H_MIN};
use scenes::*;

fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let gate = s.take_gate_verdict(tx);
    let probe = s.take_gate_probe(tx);
    let import = s.take_import_result(tx);
    let sync = s.take_sync_result(tx);
    let scan = s.take_scan_result(tx);
    let image = s.take_add_image_result(tx);
    let started = s.poll_scan_started();
    let ticked = s.tick(clock, tx);
    // Android hands the prompt to Rune's presence API after this frame's work, so a
    // prompt requested by the idle lock, a button or the probe is sent exactly once.
    let _ = s.issue_gate_prompt(tx);
    gate || probe || import || sync || scan || image || started || ticked
}

/// returning to the window is a sync trigger, throttled inside the model so
/// alt-tabbing never turns into a request loop. Focus loss is ignored. On a
/// phone that locked on the way out, the same focus gain re-asks the biometric
/// gate: the app is active by then, so the system prompt can open.
fn on_focus(s: &mut State, focused: bool, tx: &mut Tx) {
    // The idle auto-lock reads this to decide whether it may raise the OS
    // prompt now or must wait for the next focus gain.
    s.gate.window_focused = focused;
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
            if s.menu_key.is_some() {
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
                && (s.transfer.qr_frames.len() > 1
                    || s.transfer.google_export.batches.len() > 1) =>
        {
            let dir = if matches!(ev.key, Key::Left) { -1 } else { 1 };
            if s.transfer.qr_frames.len() > 1 {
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
            s.net.import_latest.set_waker(waker.clone());
            s.net.sync_latest.set_waker(waker.clone());
            s.add_image_latest.set_waker(waker.clone());
            s.gate.verdict.set_waker(waker.clone());
            s.gate.probe.set_waker(waker.clone());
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
    app.on_ready(move |window| {
        // Windows Hello needs the app window as the prompt's owner; without it the system
        // sheet can open behind the app, which reads as "frozen". Other targets ignore it.
        let parent = crate::gate::parent_handle(window);
        let handle = handle.clone();
        let window_handle = handle.clone();
        handle.update(move |s, tx| {
            s.camera_allowed = true; // only the live window may open a real camera
            s.screen_allowed = true; // ...and take a full-screen shot for a QR scan
            s.window = Some(window_handle.clone());
            s.gate.parent = parent;
            s.save_prefs(); // persist a freshly generated sync device id
            s.start_gate_probe(); // off-thread; views never ask the platform themselves
            s.try_gate_unlock();
            tx.instant();
        });
        // Rune's first frame is on screen; reveal it.
        #[cfg(target_os = "ios")]
        crate::ios_host::hide_splash();
    })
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

#[cfg(test)]
mod tests;
