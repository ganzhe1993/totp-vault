//! Named headless states: the fixture behind every snapshot and scene test.

use crate::i18n;
use crate::model::{self, Screen, State};

pub(crate) type Scene = (&'static str, fn(&mut State));

pub(crate) const SCENES: &[Scene] = &[
    ("unlock", scene_unlock),
    ("unlock-locked-out", scene_unlock_locked_out),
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
    ("codes-no-matches", scene_codes_no_matches),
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
    ("settings-lock-open", scene_settings_lock_open),
    ("settings-lang-open", scene_settings_lang_open),
    ("settings-mobile", scene_settings_mobile),
    ("settings-biometric", scene_settings_biometric),
    ("settings-cloud-error", scene_settings_cloud_error),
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

pub(crate) fn scene_unlock(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Unlock;
    s.vault = None;
    s.entries.clear();
    s.gate.auth_error = None;
    s.gate.platform = model::PlatformGate::Present;
}

/// The sensor is locked out: a gate that refuses, with the long explanation in the
/// note slot and the button still offering a retry.
pub(crate) fn scene_unlock_locked_out(s: &mut State) {
    scene_unlock(s);
    s.gate.platform = model::PlatformGate::Refused(crate::gate::LOCKED_OUT);
}

pub(crate) fn scene_create(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Unlock;
    s.creating = true;
    s.gate.platform = model::PlatformGate::Present;
    s.gate.auth_error = None;
}

pub(crate) fn scene_codes(s: &mut State) {
    *s = State::with_fixtures();
}

pub(crate) fn scene_codes_empty(s: &mut State) {
    scene_codes(s);
    s.entries.clear();
}

pub(crate) fn scene_codes_search(s: &mut State) {
    scene_codes(s);
    s.search = rune::TextEdit::new("git");
}

pub(crate) fn scene_codes_no_matches(s: &mut State) {
    scene_codes(s);
    s.search = rune::TextEdit::new("alp");
}

pub(crate) fn scene_codes_menu(s: &mut State) {
    scene_codes(s);
    s.menu_key = Some(s.entries[0].key.clone());
}

pub(crate) fn scene_codes_swiped(s: &mut State) {
    scene_codes(s);
    s.swipe = Some(model::Swipe {
        key: s.entries[0].key.clone(),
        at: -model::Swipe::REVEAL,
    });
}

pub(crate) fn scene_codes_uri_sheet(s: &mut State) {
    scene_codes(s);
    i18n::set_locale(0);
    s.locale = 0;
    s.confirm_uri = Some(s.entries[0].key.clone());
}

pub(crate) fn scene_codes_uri_sheet_zh(s: &mut State) {
    scene_codes_uri_sheet(s);
    i18n::set_locale(1);
    s.locale = 1;
}

pub(crate) fn scene_add(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Add;
}

/// The add form while the automatic screen scan is running.
pub(crate) fn scene_add_screen_scan(s: &mut State) {
    scene_add(s);
    s.scan.phase = crate::model::ScanPhase::Capturing;
}

pub(crate) fn scene_edit(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Edit;
    s.edit_key = Some(s.entries[0].key.clone());
    s.add.fill(&s.entries[0].plain);
}

pub(crate) fn scene_settings(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Settings;
    // The shipped default: a device with an enrolled platform gate.
    s.gate.platform = model::PlatformGate::Present;
}

pub(crate) fn scene_settings_hi(s: &mut State) {
    scene_locale(s, 7);
    s.screen = Screen::Settings;
    s.lang_open = true;
}

pub(crate) fn scene_settings_zht(s: &mut State) {
    scene_locale(s, 8);
    s.screen = Screen::Settings;
    s.lang_open = true;
}

pub(crate) fn scene_settings_lock_open(s: &mut State) {
    scene_settings(s);
    s.lock_open = true;
}

pub(crate) fn scene_settings_lang_open(s: &mut State) {
    scene_settings(s);
    s.lang_open = true;
}

/// The phone-only layout row and status-bar band, shown on a desktop host so the
/// mobile state can be screenshotted without a device.
pub(crate) fn scene_settings_mobile(s: &mut State) {
    scene_settings(s);
    s.mobile = true;
    s.prefs.phone_top_pad = crate::prefs::DEFAULT_PHONE_TOP_PAD;
}

/// Settings on a phone whose gate is biometric: auto-lock is stated, not pickable.
pub(crate) fn scene_settings_biometric(s: &mut State) {
    scene_settings_mobile(s);
    s.gate.platform = model::PlatformGate::Present;
    s.auto_lock_min = crate::prefs::AUTO_LOCK_IMMEDIATE;
    s.prefs.auto_lock_min = crate::prefs::AUTO_LOCK_IMMEDIATE;
}

pub(crate) fn scene_trash(s: &mut State) {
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

pub(crate) fn scene_cloud_off(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Cloud;
}

/// The settings page in the state a failed round leaves — the exact state from the
/// report where the raw transport string ran off the card: banner, short reason, and
/// nothing derived from the request.
pub(crate) fn scene_settings_cloud_error(s: &mut State) {
    scene_settings(s);
    s.net.sync = model::SyncState::Blocked;
    s.net.sync_message = Some("cloud.blocked");
    s.net.sync_error = Some("cloud.offline");
    // The banner sits at the end of the list; the page restores this offset on mount
    // (clamped), so the snapshot shows the state the report was about.
    s.settings_scroll.set(10_000.0);
}

pub(crate) fn scene_cloud_error(s: &mut State) {
    scene_cloud_off(s);
    // The state a failed round actually leaves: the banner, the short reason in the
    // app's own words, and never the transport string.
    s.net.sync = model::SyncState::Blocked;
    s.net.sync_message = Some("cloud.blocked");
    s.net.sync_error = Some("cloud.offline");
}

pub(crate) fn scene_cloud_on(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Cloud;
    s.net.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
    s.net.last_sync_ms = model::now_ms() - 120_000;
    s.net.device_count = 3;
}

pub(crate) fn scene_cloud_blocked(s: &mut State) {
    scene_cloud_on(s);
    s.net.sync = model::SyncState::Blocked;
}

/// Import in flight: the progress card stands in for the old silent freeze.
pub(crate) fn scene_cloud_importing(s: &mut State) {
    scene_cloud_off(s);
    s.net.cloud_token = rune::TextEdit::new("cf-token-fixture");
    s.net.cloud_busy = true;
    start_progress(s, crate::cloud::stage::PROBE, 2, 5, 9);
}

/// "Sync now" in flight on a linked vault, past the slow threshold.
pub(crate) fn scene_cloud_syncing(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.screen = Screen::Cloud;
    s.net.last_sync_ms = model::now_ms() - 120_000;
    s.net.device_count = 3;
    s.net.sync = model::SyncState::Running;
    start_progress(s, crate::cloud::stage::PUSH, 0, 0, 14);
}

/// A fixture progress handle, so headless scenes show the same card a real job produces.
pub(crate) fn start_progress(s: &mut State, stage: u8, index: u8, total: u8, elapsed_secs: i64) {
    let progress = crate::cloud::Progress::new();
    progress.set_counted(stage, index, total);
    s.net.net_progress = Some(progress);
    s.net.net_step = (stage, index, total);
    s.net.net_started_ms = model::now_ms() - elapsed_secs * 1000;
}

pub(crate) fn scene_backup(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Backup;
    s.build_transfer_export();
}

pub(crate) fn scene_backup_qr_multi(s: &mut State) {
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

pub(crate) fn scene_backup_google(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::Backup;
    s.build_google_export();
}

/// A published Google Authenticator migration payload (three accounts), used to
/// exercise the preview/confirm UI without a clipboard or camera.
pub(crate) const GOOGLE_SAMPLE_URI: &str = "otpauth-migration://offline?data=CjEKCkhlbGxvId6tvu8SGEV4YW1wbGU6YWxpY2VAZ29vZ2xlLmNvbRoHRXhhbXBsZTAC";

pub(crate) fn scene_google_import(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::ImportGoogle;
}

pub(crate) fn scene_google_import_preview(s: &mut State) {
    scene_google_import(s);
    s.read_google_transfer(GOOGLE_SAMPLE_URI);
}

pub(crate) fn scene_transfer_import(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::ImportTransfer;
}

pub(crate) fn scene_transfer_import_preview(s: &mut State) {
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
pub(crate) fn scene_scan_add(s: &mut State) {
    scene_codes(s);
    s.open_scan(crate::model::ScanTarget::AddAccount);
}

pub(crate) fn scene_scan_google(s: &mut State) {
    scene_codes(s);
    s.open_scan(crate::model::ScanTarget::GoogleTransfer);
}

pub(crate) fn scene_scan_transfer(s: &mut State) {
    scene_codes(s);
    s.open_scan(crate::model::ScanTarget::VaultTransfer);
}

pub(crate) fn scene_backup_hi(s: &mut State) {
    scene_backup(s);
    i18n::set_locale(7);
    s.locale = 7;
}

pub(crate) fn scene_backup_zht(s: &mut State) {
    scene_backup(s);
    i18n::set_locale(8);
    s.locale = 8;
}

pub(crate) fn scene_about_hi(s: &mut State) {
    scene_about(s);
    i18n::set_locale(7);
    s.locale = 7;
}

pub(crate) fn scene_about_zht(s: &mut State) {
    scene_about(s);
    i18n::set_locale(8);
    s.locale = 8;
}

pub(crate) fn scene_cloud_on_hi(s: &mut State) {
    scene_cloud_on(s);
    i18n::set_locale(7);
    s.locale = 7;
}

pub(crate) fn scene_about(s: &mut State) {
    scene_codes(s);
    s.screen = Screen::About;
}

pub(crate) fn linked_cloud(s: &mut State) {
    s.net.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
}

pub(crate) fn scene_sync_idle(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.net.sync = model::SyncState::Idle;
}

pub(crate) fn scene_sync_pending(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.net.sync = model::SyncState::Pending(1);
    s.entries[1].dirty = true;
}

pub(crate) fn scene_sync_conflict(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.net.sync = model::SyncState::Conflict(2);
}

pub(crate) fn scene_sync_offline(s: &mut State) {
    scene_codes(s);
    linked_cloud(s);
    s.net.sync = model::SyncState::Blocked;
}

pub(crate) fn scene_zh(s: &mut State) {
    scene_codes(s);
    i18n::set_locale(1);
    s.locale = 1;
}

pub(crate) fn scene_unlock_locale(s: &mut State, idx: usize) {
    scene_unlock(s);
    i18n::set_locale(idx);
    s.locale = idx;
}

pub(crate) fn scene_unlock_de(s: &mut State) {
    scene_unlock_locale(s, 2);
}

pub(crate) fn scene_unlock_el(s: &mut State) {
    scene_unlock_locale(s, 3);
}

pub(crate) fn scene_unlock_es(s: &mut State) {
    scene_unlock_locale(s, 4);
}

pub(crate) fn scene_unlock_fr(s: &mut State) {
    scene_unlock_locale(s, 5);
}

pub(crate) fn scene_unlock_it(s: &mut State) {
    scene_unlock_locale(s, 6);
}

pub(crate) fn scene_unlock_hi(s: &mut State) {
    scene_unlock_locale(s, 7);
}

pub(crate) fn scene_unlock_zht(s: &mut State) {
    scene_unlock_locale(s, 8);
}

pub(crate) fn scene_unlock_zh(s: &mut State) {
    scene_unlock_locale(s, 1);
}

pub(crate) fn scene_locale(s: &mut State, idx: usize) {
    scene_codes(s);
    i18n::set_locale(idx);
    s.locale = idx;
}

pub(crate) fn scene_de(s: &mut State) {
    scene_locale(s, 2);
}

pub(crate) fn scene_el(s: &mut State) {
    scene_locale(s, 3);
}

pub(crate) fn scene_es(s: &mut State) {
    scene_locale(s, 4);
}

pub(crate) fn scene_fr(s: &mut State) {
    scene_locale(s, 5);
}

pub(crate) fn scene_it(s: &mut State) {
    scene_locale(s, 6);
}

pub(crate) fn scene_hi(s: &mut State) {
    scene_locale(s, 7);
}

pub(crate) fn scene_zht(s: &mut State) {
    scene_locale(s, 8);
}
