use super::*;
use crate::keystore::{KeyStore, MemoryKeyStore};
use std::sync::Arc;

const RK: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRSTUV";
use rune::{Env, KeyEvent, Runtime};

/// The record key of a built-in fixture account (its secret's digest).

use super::*;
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
    state.vault =
        Some(totpvault_vault::v2::Vault::unlock_with_key(&state.vault_path, &key).unwrap());
    state.entries.clear();
    (state, dir, RK.to_string())
}

/// A gated device with a real vault and an in-memory keystore.
fn fresh_gated_state(tag: &str) -> (State, std::path::PathBuf) {
    let dir = unique_dir(tag);
    let mut state = State::new_at(dir.join("prefs.json"));
    state.vault_path = dir.join("vault.dat");
    state.key_store = Arc::new(MemoryKeyStore::default());
    state.platform_gate = Some(true);
    assert!(state.create_vault());
    (state, dir)
}

/// Land a successful OS verification, exactly as `poll` does after the prompt.
fn open_with_os(state: &mut State) -> bool {
    state.gate_job = Some(model::GateJob::Unlock);
    state.finish_gate_job(true, 0.0)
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

/// One QR PNG for the image-import tests. Exported through the app's own encoder, so the
/// test also proves the decoded payload is what a real screenshot would carry.
fn qr_png(uri: &str) -> Vec<u8> {
    let (w, h, rgba) = totpvault_qrimg::frame_to_rgba(uri, 6).unwrap();
    rune::ClipboardImage::from_rgba(w, h, &rgba)
        .unwrap()
        .png()
        .to_vec()
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    unique_dir(tag)
}

mod scenes;
mod transfer;
mod layout;
mod codes;
mod entry;
mod gate;
mod sync;
mod scan;
mod trash;
