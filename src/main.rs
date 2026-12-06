//! Desktop entry point. Everything lives in the library so the same code can also be built as
//! the Android `cdylib` that `rune::android_main!` exports.

// A release launch from Explorer is a desktop app, not a console program: hide the console
// window. Debug builds keep it so `--snap`, `--tree` and `--list-scenes` still print while
// developing (the same split Rune's own GUI examples use).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    // One window per user. The first process claims the app id; a later launch hands its
    // arguments to it and exits, which reopens (and focuses) the running window instead of
    // opening a second one. Headless runs (--snap / --tree / --script / --list-scenes …) only
    // render and exit, so they skip the claim and stay usable beside a live window.
    if !rune::is_headless() && !rune::single_instance("dev.totpvault.app") {
        return;
    }
    totp_vault::start();
    // Let a launch that arrived while this one was quitting start immediately instead of
    // waiting for the process to disappear (Windows/Linux; no-op elsewhere).
    rune::release_instance();
}
