use super::*;

/// "解锁后 → 立即同步一次". The gap this guards: opening a vault that had
/// cloud credentials configured used to leave everything at `Pending` until the user
/// found the Cloud screen and pressed "sync now" by hand.
#[test]
fn opening_the_vault_with_credentials_owes_one_sync_round() {
    let (mut state, dir, _rk) = state_with_vault("gate-sync", 0);
    state.vault = None;
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state));
    assert!(state.net.credentials.is_none());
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
    assert!(
        !state.net.unlock_sync,
        "locking drops the round that never ran"
    );
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state));
    assert!(state.net.credentials.is_some());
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
    state.net.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
    state.net.unlock_sync = true;

    state.net.last_sync_ms = model::now_ms();
    assert!(
        !state.sync_due_after_unlock(),
        "auto-lock then straight back in is not a new round"
    );

    state.net.last_sync_ms = 0;
    state.net.sync = model::SyncState::Running;
    assert!(
        !state.sync_due_after_unlock(),
        "a round in flight absorbs the request"
    );

    state.net.sync = model::SyncState::Idle;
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
    state.net.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
    state.net.last_sync_ms = 0;
    state.open_cloud();
    assert_eq!(state.screen, Screen::Cloud);
    assert!(
        state.sync_due_after_unlock(),
        "entering the page asks for fresh numbers"
    );

    state.net.unlock_sync = false;
    state.net.last_sync_ms = model::now_ms();
    state.open_cloud();
    assert!(
        !state.sync_due_after_unlock(),
        "a round just landed; the page is already fresh"
    );

    state.net.credentials = None;
    state.net.unlock_sync = false;
    state.net.last_sync_ms = 0;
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
    state.net.cloud_token = rune::TextEdit::new("   ");
    let mut r = rt(state);

    r.state.request_import(0.0);
    assert!(
        r.state.net.cloud_busy,
        "the handler must return with the job still in flight"
    );
    assert!(
        r.state.net.sync_error.is_none(),
        "no request may be attempted on the UI thread"
    );
    assert!(
        r.state.net.net_progress.is_some(),
        "a running job must publish its stage"
    );
    assert!(r.state.net_busy());
    assert!(
        !r.state.net_label().is_empty(),
        "the stage must have a human label"
    );

    for _ in 0..240 {
        r.frame(1.0 / 60.0);
        if r.state.net.sync_error.is_some() {
            break;
        }
    }
    assert_eq!(
        r.state.net.sync_error,
        Some("cloud.invalid_token"),
        "the worker's answer lands in poll"
    );
    assert!(!r.state.net.cloud_busy);
    assert!(r.state.net.net_progress.is_none());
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
    state.net.import_latest.request((), |_| {
        Ok(model::Credentials {
            account_id: "account-fixture".into(),
            database_id: "database-fixture".into(),
            database_name: "totp-vault-998".into(),
        })
    });
    let mut r = rt(state);
    for _ in 0..240 {
        r.frame(1.0 / 60.0);
        if r.state.net.sync_error.is_some() {
            break;
        }
    }
    assert!(
        r.state.net.credentials.is_some(),
        "the import answer lands in poll"
    );
    assert_eq!(
        r.state.net.sync_error,
        Some("cloud.credentials"),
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
    state.net.credentials = Some(model::Credentials {
        account_id: "a".into(),
        database_id: "d".into(),
        database_name: "db".into(),
    });
    state.add.name = rune::TextEdit::new("new@example.com");
    state.add.secret = rune::TextEdit::new("2YTY6NRJGDXKKMKUWAW6GC4SBY53YEGY4RTWSZ4DTEAP4OOERK6Q");
    state.add_entry().unwrap();
    state.persist().unwrap();
    assert!(state.net.edit_sync, "an add asks for a round");

    let mut r = rt(state);
    // No readable credentials on this device: the round blocks without dialing out.
    for _ in 0..3 {
        r.frame(1.0 / 60.0);
    }
    assert!(!r.state.net.edit_sync, "the ask is consumed exactly once");
    assert_eq!(r.state.net.sync, model::SyncState::Blocked);

    r.state.soft_delete(&fixture_key(1), 0.0);
    r.state.persist().unwrap();
    assert!(r.state.net.edit_sync, "a delete asks for a round too");
    let _ = std::fs::remove_dir_all(dir);
}

/// A round can die at the socket layer for a reason the network fixes on its own: a
/// kept-alive connection the edge had already closed. That one is retried without the
/// user, and the banner shows the short reason instead of the raw transport string with
/// the api url in it.
#[test]
fn a_network_failure_retries_itself_and_keeps_the_raw_error_off_screen() {
    let dir = temp_dir("sync-retry");
    let vault_path = dir.join("vault.dat");
    let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
    let mut state = State::with_fixtures_at(dir.join("prefs.json"));
    state.vault_path = vault_path;
    state.vault = Some(vault);
    state.net.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
    state.net.sync = model::SyncState::Running;
    state.net.sync_latest.request((), |_| {
        Err("network error: https://api.cloudflare.com/client/v4/accounts/a/query: \
             Network Error: Socket is not connected (os error 57)"
            .to_string())
    });
    let mut r = rt(state);
    for _ in 0..60 {
        r.frame(1.0 / 60.0);
        if r.state.net.sync == model::SyncState::Blocked {
            break;
        }
    }
    assert_eq!(r.state.net.sync, model::SyncState::Blocked);
    assert_eq!(r.state.net.sync_error, Some("cloud.offline"));
    assert!(
        r.state.net.error_detail.is_none(),
        "the transport string belongs in the log, not on the screen"
    );
    assert_eq!(r.state.net.sync_retry_n, 1, "one automatic retry is owed");
    assert!(r.state.net.sync_retry_at > 0.0);

    // Walk past the delay: the retry really runs another round. This fixture has no
    // credentials file on disk, so that round stops at the local decrypt step — which is
    // exactly how the test sees the second attempt without touching a network.
    for _ in 0..300 {
        r.frame(1.0 / 30.0);
        if r.state.net.sync_error == Some("cloud.credentials") {
            break;
        }
    }
    assert_eq!(
        r.state.net.sync_error,
        Some("cloud.credentials"),
        "the scheduled retry ran another round"
    );
    assert_eq!(r.state.net.sync_retry_at, 0.0);
    let _ = std::fs::remove_dir_all(dir);
}

/// A refusal the user has to fix — a token Cloudflare does not accept — schedules
/// nothing: a retry would repeat the same answer, so the banner waits for the next
/// explicit action.
#[test]
fn a_refusal_the_user_must_fix_is_not_retried() {
    let dir = temp_dir("sync-no-retry");
    let vault_path = dir.join("vault.dat");
    let (vault, _key) = totpvault_vault::v2::Vault::create(&vault_path).unwrap();
    let mut state = State::with_fixtures_at(dir.join("prefs.json"));
    state.vault_path = vault_path;
    state.vault = Some(vault);
    state.net.credentials = Some(model::Credentials {
        account_id: "account-fixture".into(),
        database_id: "database-fixture".into(),
        database_name: "totp-vault-998".into(),
    });
    state.net.sync = model::SyncState::Running;
    state.net.sync_latest.request((), |_| {
        Err("authentication failed: token is invalid or expired".to_string())
    });
    let mut r = rt(state);
    for _ in 0..60 {
        r.frame(1.0 / 60.0);
        if r.state.net.sync == model::SyncState::Blocked {
            break;
        }
    }
    assert_eq!(r.state.net.sync_error, Some("cloud.invalid_token"));
    assert_eq!(r.state.net.sync_retry_at, 0.0);
    assert_eq!(r.state.net.sync_retry_n, 0);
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
    state.net.sync = model::SyncState::Running;
    state.net.sync_seq = 1;
    state.net.edit_seq = 2;
    let mut stale = state.entries[1].clone();
    stale.hlc.wall = 1;
    let mut local = state.entries[1].clone();
    local.plain.name = "renamed".into();
    local.hlc.wall = 9;
    state.entries[1] = local;
    state.net.sync_latest.request((), move |_| {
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
        if r.state.net.sync == model::SyncState::Idle {
            break;
        }
    }
    assert_eq!(
        r.state.net.sync,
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
    let (mut state, dir) = fresh_gated_state("sync-land");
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
    state.net.sync = model::SyncState::Running;
    state.net.sync_seq = state.net.edit_seq;
    let landed = account.clone();
    state.net.sync_latest.request((), move |_| {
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
        if r.state.net.sync == model::SyncState::Idle {
            break;
        }
    }
    assert_eq!(
        r.state.net.sync,
        model::SyncState::Idle,
        "the injected round landed"
    );
    assert_eq!(r.state.entries.len(), 1);

    // A relock rebuilds everything from the file: only what was saved survives.
    r.state.lock();
    r.state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut r.state), "{:?}", r.state.gate.auth_error);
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
    let (mut state, dir) = fresh_gated_state("sync-delete");
    state.add.name = rune::TextEdit::new("alice@example.com");
    state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    state.add_entry().unwrap();
    state.persist().unwrap();
    let key = state.entries[0].key.clone();
    state.net.sync = model::SyncState::Running;
    state.net.sync_seq = state.net.edit_seq;
    let deleted = key.clone();
    state.net.sync_latest.request((), move |_| {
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
        if r.state.net.sync == model::SyncState::Idle {
            break;
        }
    }
    assert!(r.state.entries.is_empty(), "the remote tombstone wins");
    r.state.lock();
    r.state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut r.state), "{:?}", r.state.gate.auth_error);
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
    let (mut state, dir) = fresh_gated_state("restore-payload");
    state.add.name = rune::TextEdit::new("alice@example.com");
    state.add.issuer = rune::TextEdit::new("Example");
    state.add.secret = rune::TextEdit::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    state.add_entry().unwrap();
    state.persist().unwrap();
    let key = state.entries[0].key.clone();
    state.soft_delete(&key, 0.0);
    state.persist().unwrap();

    state.lock();
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state), "{:?}", state.gate.auth_error);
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
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state), "{:?}", state.gate.auth_error);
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
    let (mut state, dir) = fresh_gated_state("purge-tombstone");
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
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state), "{:?}", state.gate.auth_error);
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
    let (mut state, dir) = fresh_gated_state("hlc-watermark");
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
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state), "{:?}", state.gate.auth_error);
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

    r.state.net.net_started_ms = model::now_ms();
    settle(&mut r);
    assert!(
        r.find("cloud/progress/slow").is_none(),
        "a fresh job shows no slow note"
    );
}

/// The two linked-vault actions share one row at the same height: removing credentials
/// stays on the left, syncing on the right.
#[test]
fn cloud_actions_share_one_row() {
    let mut state = State::with_fixtures();
    scene_cloud_on(&mut state);
    let r = rt(state);
    let (remove, _) = r.presented("cloud/remove").expect("cloud/remove is drawn");
    let (sync, _) = r.presented("cloud/sync").expect("cloud/sync is drawn");
    assert_eq!(remove[1], sync[1], "both actions sit on the same line");
    assert_eq!(remove[3], 44.0);
    assert_eq!(sync[3], 44.0);
    assert!(remove[0] < sync[0], "remove is the left action");
    assert!(
        remove[0] + remove[2] < sync[0],
        "the two rows do not overlap"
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
    state.net.credentials = Some(model::Credentials {
        account_id: "a".into(),
        database_id: "d".into(),
        database_name: "db".into(),
    });
    assert_eq!(state.backup_color(e, &t), t.ok);
    let mut dirty = state.entries[1].clone();
    dirty.dirty = true;
    assert_eq!(state.backup_color(&dirty, &t), t.warn);
    state.net.sync = model::SyncState::Blocked;
    assert_eq!(state.backup_color(e, &t), t.danger);
}
