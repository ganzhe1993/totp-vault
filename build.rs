//! Windows: embed `assets/icons/totp-vault.ico` into the executable so Explorer, the taskbar
//! and Alt+Tab show the app icon even before `rune::set_app_icon` runs. Other targets build
//! nothing here; the runtime icon covers Linux and macOS.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/totp-vault.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icons/totp-vault.ico");
    res.set("ProductName", "TOTP Vault");
    res.set(
        "FileDescription",
        "TOTP Vault — private offline-first TOTP authenticator",
    );
    res.set("OriginalFilename", "totp-vault.exe");
    res.set("LegalCopyright", "MIT License");
    res.compile().expect("embed the Windows icon resource");
}
