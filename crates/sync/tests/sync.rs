use totpvault_sync::{
    batch_size, classify_http, sync_round, Clock, Cursor, FakeTransport, Hlc, HlcClock, Meta, Row,
    SyncError, SyncOptions, SyncTransport, TestClock, ROWS_COLS,
};

fn hlc(wall: i64, ctr: u32, dev: &str) -> Hlc {
    Hlc {
        wall,
        ctr,
        dev: dev.to_string(),
    }
}

fn row(key: &str, wall: i64, dev: &str) -> Row {
    Row {
        key: key.to_string(),
        rev: 1,
        hlc: hlc(wall, 0, dev),
        base_hlc: None,
        deleted_at: 0,
        state: 0,
        purged_at: 0,
        force: false,
        nonce: format!("nonce-{key}"),
        ct: format!("ct-{key}"),
        dirty: false,
        max_seen_hlc: None,
    }
}

fn opts(now_ms: i64) -> SyncOptions {
    SyncOptions {
        now_ms,
        ..Default::default()
    }
}

fn device_opts(device_id: &str, now_ms: i64) -> SyncOptions {
    SyncOptions {
        device_id: device_id.to_string(),
        device_name: device_id.to_string(),
        now_ms,
        ..Default::default()
    }
}

// ── 基础类型 / 时钟 ──────────────────────────────────────────────

#[test]
fn hlc_is_total_order_and_serde() {
    assert!(hlc(10, 0, "a") < hlc(11, 0, "a"));
    assert!(hlc(10, 0, "a") < hlc(10, 1, "a"));
    assert!(hlc(10, 1, "a") < hlc(10, 1, "b"));
    assert_eq!(hlc(10, 1, "a"), hlc(10, 1, "a"));

    fn assert_traits<
        T: Clone + std::fmt::Debug + PartialEq + Eq + serde::Serialize + serde::de::DeserializeOwned,
    >() {
    }
    assert_traits::<Hlc>();
    assert_traits::<Row>();
    assert_traits::<Meta>();
    assert_traits::<Cursor>();
}

#[test]
fn hlc_local_normalizes_slow_clock() {
    let clock = HlcClock::new("A");
    let last = hlc(1_000_000, 7, "B");
    // 本地时钟慢 10 分钟：wall 被 last 拽住，ctr 递增。
    let got = clock.local(1_000_000 - 600_000, Some(&last));
    assert_eq!(got, hlc(1_000_000, 8, "A"));
    let fresh = clock.local(42, None);
    assert_eq!(fresh, hlc(42, 0, "A"));
    // 本地时钟追平后 ctr 归零。
    assert_eq!(clock.local(1_000_001, Some(&last)), hlc(1_000_001, 0, "A"));
}

#[test]
fn hlc_observe_semantics_from_plan_6_2() {
    let clock = HlcClock::new("B");
    let local = hlc(1_000, 5, "B");
    let remote = hlc(2_000, 999, "A");

    // wall 被推到远端那一拍 → ctr 归 0（不是 remote.ctr + 1）。
    let observed = clock.observe(500, Some(&local), &remote);
    assert_eq!(observed, hlc(2_000, 0, "B"));

    // 远端旧于本地 wall，wall 与 local 同毫秒 → ctr = local.ctr + 1。
    let observed_same_ms = clock.observe(900, Some(&local), &hlc(500, 0, "A"));
    assert_eq!(observed_same_ms, hlc(1_000, 6, "B"));

    // now 比两边都大 → ctr 归 0。
    assert_eq!(
        clock.observe(3_000, Some(&local), &remote),
        hlc(3_000, 0, "B")
    );
    assert_eq!(clock.observe(3_000, None, &remote), hlc(3_000, 0, "B"));
}

#[test]
fn test_clock_can_be_moved_both_ways() {
    let clock = TestClock::new(100);
    assert_eq!(clock.now_ms(), 100);
    clock.advance(50);
    assert_eq!(clock.now_ms(), 150);
    clock.set(-10);
    assert_eq!(clock.now_ms(), -10);
}

#[test]
fn batch_size_and_classify_http() {
    assert_eq!(ROWS_COLS, 14);
    assert_eq!(batch_size(ROWS_COLS), 7);
    assert_eq!(batch_size(13), 7);
    assert_eq!(batch_size(0), 0);
    assert_eq!(SyncOptions::default().batch_limit, 7);
    assert_eq!(SyncOptions::default().page_limit, 200);
    assert_eq!(SyncOptions::default().safety_window_ms, 600_000);
    assert_eq!(SyncOptions::default().trash_ttl_ms, 90 * 24 * 3600 * 1000);

    assert_eq!(classify_http(401, None), Some(SyncError::Auth));
    assert_eq!(classify_http(403, None), Some(SyncError::Auth));
    assert_eq!(classify_http(404, None), Some(SyncError::NotFound));
    assert_eq!(
        classify_http(429, Some(1234)),
        Some(SyncError::RateLimited { retry_ms: 1234 })
    );
    assert_eq!(
        classify_http(429, None),
        Some(SyncError::RateLimited { retry_ms: 0 })
    );
    assert_eq!(classify_http(500, None), Some(SyncError::Server));
    assert_eq!(classify_http(503, None), Some(SyncError::Server));
    assert_eq!(classify_http(200, None), None);
    assert_eq!(classify_http(302, None), None);
}

#[test]
fn cursor_rewind_only_moves_wall_and_clears_rest() {
    let cursor = Cursor {
        wall: 1_000_000,
        ctr: 7,
        dev: "A".into(),
        key: "u1".into(),
    };
    assert_eq!(
        cursor.rewind_ms(600_000),
        Cursor {
            wall: 400_000,
            ctr: 0,
            dev: String::new(),
            key: String::new(),
        }
    );
}

// ── §6.9 首次连接四态 ───────────────────────────────────────────

#[test]
fn first_connect_with_local_data_writes_meta_and_pushes() {
    let transport = FakeTransport::new();
    let mut local = vec![row("u1", 1_000, "A")];
    local[0].dirty = true;

    let outcome = sync_round(&mut local, &transport, &opts(2_000)).unwrap();
    assert_eq!(outcome.pushed, 1);
    assert!(!local[0].dirty);
    assert_eq!(local[0].base_hlc, Some(hlc(1_000, 0, "A")));
    let meta = transport.remote_meta().expect("meta 应被创建");
    assert_eq!(meta.vault_id, Meta::default().vault_id);
    assert_eq!(meta.app_tag, "totp-vault/4");
    assert_eq!(transport.remote_row_count(), 1);
}

#[test]
fn first_connect_both_empty_is_ok() {
    let transport = FakeTransport::new();
    let mut local: Vec<Row> = Vec::new();
    let outcome = sync_round(&mut local, &transport, &opts(0)).unwrap();
    assert_eq!(outcome.pushed, 0);
    assert_eq!(outcome.pulled, 0);
    assert!(transport.remote_meta().is_none());
    assert_eq!(transport.list_devices().unwrap(), vec!["dev-default"]);
}

#[test]
fn a_meta_from_another_vault_does_not_block_sync() {
    // Records use the app-wide key, so a database left by another install is usable
    // as-is: entering the API token is enough to pull everything.
    let mut transport = FakeTransport::new();
    transport.set_meta(Meta {
        vault_id: "another-vault".into(),
        ..Default::default()
    });
    let mut local = vec![row("u1", 1_000, "A")];
    local[0].dirty = true;

    let outcome = sync_round(&mut local, &transport, &opts(2_000)).unwrap();
    assert_eq!(outcome.pushed, 1);
    assert!(!local[0].dirty);
}

#[test]
fn schema_mismatch_is_rejected() {
    let mut transport = FakeTransport::new();
    transport.set_meta(Meta {
        app_tag: "someone-else/1".into(),
        ..Default::default()
    });
    let mut local: Vec<Row> = Vec::new();
    assert!(matches!(
        sync_round(&mut local, &transport, &opts(0)),
        Err(SyncError::Schema { .. })
    ));
}

#[test]
fn an_old_schema_is_rejected_without_any_migration() {
    let mut transport = FakeTransport::new();
    transport.set_meta(Meta {
        schema_ver: 1,
        ..Default::default()
    });
    let mut local: Vec<Row> = Vec::new();
    assert!(matches!(
        sync_round(&mut local, &transport, &opts(0)),
        Err(SyncError::Schema { .. })
    ));
    assert_eq!(transport.ops(), 1, "only the meta read, no ALTER/backfill");
}

// ── #1 / #2 / #3 并发、慢钟、删除优先 ─────────────────────────────

#[test]
fn a_newer_remote_edit_overwrites_the_local_row_without_a_copy() {
    let mut local = vec![row("u1", 2_000, "B")];
    local[0].base_hlc = Some(hlc(1_000, 0, "A"));
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "A"));
    local[0].dirty = true;

    let mut cloud_row = row("u1", 2_100, "A");
    cloud_row.base_hlc = Some(hlc(1_000, 0, "A"));
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let now = 1_700_000_000_000;
    let outcome = sync_round(&mut local, &transport, &device_opts("C", now)).unwrap();
    assert_eq!(
        outcome.conflicts, 0,
        "last-writer-wins never manufactures a copy"
    );
    assert_eq!(
        outcome.pushed, 0,
        "the cloud's newer row absorbs the local edit"
    );
    assert_eq!(local.len(), 1, "one account key, one record");

    let primary = &local[0];
    assert_eq!(primary.key, "u1");
    assert_eq!(primary.hlc, hlc(2_100, 0, "A"));
    assert!(!primary.dirty);
    assert_eq!(primary.base_hlc, Some(hlc(2_100, 0, "A")));
}

#[test]
fn slow_clock_device_still_wins_through_hlc() {
    // A 的墙钟慢 10 分钟，但 HLC 由上一次同步的高水位推着走，编辑仍能胜出。
    let clock_a = HlcClock::new("A");
    let last = hlc(1_000_000, 3, "B");
    let edit = clock_a.local(1_000_000 - 600_000, Some(&last));
    assert_eq!(edit, hlc(1_000_000, 4, "A"));
    assert!(edit > last);

    let mut transport = FakeTransport::new();
    let mut local = vec![row("u1", 1_000_000, "B")];
    local[0].hlc = last.clone();
    local[0].base_hlc = Some(last.clone());
    local[0].max_seen_hlc = Some(last.clone());
    local[0].dirty = false;

    let mut incoming = local[0].clone();
    incoming.hlc = edit.clone();
    incoming.dirty = true;
    incoming.base_hlc = Some(last);
    transport.insert_row(incoming);

    sync_round(&mut local, &transport, &opts(1_000_000)).unwrap();
    assert_eq!(local[0].hlc, edit);
    assert!(!local[0].dirty);
}

#[test]
fn a_newer_remote_delete_states_the_row_as_deleted() {
    let mut local = vec![row("u1", 2_000, "B")];
    local[0].base_hlc = Some(hlc(1_000, 0, "A"));
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "A"));
    local[0].dirty = true;

    let mut cloud_row = row("u1", 2_100, "A");
    cloud_row.state = totpvault_sync::STATE_TRASHED;
    cloud_row.deleted_at = 2_100;
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let outcome = sync_round(&mut local, &transport, &opts(2_200)).unwrap();
    assert_eq!(
        local.len(),
        1,
        "deletion is a state field, not a hard delete"
    );
    assert!(!local[0].is_active(), "the newer tombstone wins the row");
    assert_eq!(local[0].deleted_at, 2_100);
    assert_eq!(outcome.conflicts, 0);
}

#[test]
fn a_newer_local_edit_beats_an_older_remote_tombstone() {
    let mut local = vec![row("u1", 2_200, "B")];
    local[0].base_hlc = Some(hlc(1_000, 0, "A"));
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "A"));
    local[0].dirty = true;

    let mut cloud_row = row("u1", 2_100, "A");
    cloud_row.state = totpvault_sync::STATE_TRASHED;
    cloud_row.deleted_at = 2_100;
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let outcome = sync_round(&mut local, &transport, &opts(2_300)).unwrap();
    assert_eq!(local.len(), 1);
    assert!(
        local[0].is_active(),
        "the newer local edit restores the row"
    );
    assert_eq!(outcome.conflicts, 0);
    let cloud = transport.remote_row("u1").unwrap();
    assert!(
        cloud.is_active(),
        "the restored version was pushed back to the cloud"
    );
}

// ── #5 部分成功 / 幂等重放 ───────────────────────────────────────

#[test]
fn partial_push_retries_never_create_conflict_copies() {
    for rounds in [1, 3, 10] {
        let mut transport = FakeTransport::new();
        transport.partial_push = 3; // 每次只接受前 3 行（一轮仍只有一次分批）
        let mut local: Vec<Row> = (0..7)
            .map(|i| {
                let mut r = row(&format!("u{i}"), 1_000 + i as i64, "A");
                r.dirty = true;
                r
            })
            .collect();
        let before = local.clone();

        for _ in 0..rounds {
            let outcome = sync_round(&mut local, &transport, &opts(2_000)).unwrap();
            assert_eq!(outcome.conflicts, 0, "rounds={rounds}");
        }
        assert_eq!(local.len(), 7);
        assert!(transport.remote_row_count() <= 7);
        if rounds >= 3 {
            assert_eq!(transport.remote_row_count(), 7, "rounds={rounds}");
        }

        // Rows the cloud has not accepted yet stay pending and are never lost.
        let dirty = local.iter().filter(|r| r.dirty).count();
        let expected = 7usize.saturating_sub(3 * rounds as usize);
        assert_eq!(dirty, expected, "rounds={rounds}");
        assert!(local.iter().all(|r| r.base_hlc.is_some() || r.dirty));
        assert_eq!(
            local.iter().map(|r| r.key.clone()).collect::<Vec<_>>(),
            before.iter().map(|r| r.key.clone()).collect::<Vec<_>>(),
            "不得出现重复或额外副本"
        );
    }
}

#[test]
fn offline_at_push_is_retried_idempotently() {
    let transport = FakeTransport::new();
    let mut local: Vec<Row> = (0..8)
        .map(|i| {
            let mut r = row(&format!("u{i}"), 1_000 + i as i64, "A");
            r.dirty = true;
            r
        })
        .collect();
    let before = local.clone();

    // meta(1) → ensure_schema(2) → put_meta(3) → pull(4) → push(5)
    let mut transport = transport;
    transport.fail_after = Some(5);
    let err = sync_round(&mut local, &transport, &opts(2_000)).unwrap_err();
    assert_eq!(err, SyncError::Offline);
    assert_eq!(local, before, "失败时本地零改动");
    assert_eq!(transport.remote_row_count(), 0);

    transport.fail_after = None;
    for _ in 0..3 {
        let outcome = sync_round(&mut local, &transport, &opts(2_000)).unwrap();
        assert_eq!(outcome.conflicts, 0);
    }
    assert_eq!(transport.remote_row_count(), 8);
    assert!(local.iter().all(|r| !r.dirty));
}

#[test]
fn auth_failure_leaves_local_data_untouched() {
    let mut transport = FakeTransport::new();
    transport.fail_auth = true;
    let mut local = vec![row("u1", 1_000, "A")];
    local[0].dirty = true;
    let before = local.clone();

    assert_eq!(
        sync_round(&mut local, &transport, &opts(2_000)),
        Err(SyncError::Auth)
    );
    assert_eq!(local, before);
    assert_eq!(transport.ops(), 1);
}

#[test]
fn rate_limit_and_server_errors_are_propagated() {
    let mut local = vec![row("u1", 1_000, "A")];
    local[0].dirty = true;

    let mut transport = FakeTransport::new();
    transport.fail_rate = Some(300_000);
    assert_eq!(
        sync_round(&mut local, &transport, &opts(2_000)),
        Err(SyncError::RateLimited { retry_ms: 300_000 })
    );

    let mut transport = FakeTransport::new();
    transport.fail_server = true;
    assert_eq!(
        sync_round(&mut local, &transport, &opts(2_000)),
        Err(SyncError::Server)
    );
}

// ── #4 / #11 / #12 / #13 墓碑、回收站、恢复 ──────────────────────

#[test]
fn tombstone_is_pulled_into_trash_not_main_list() {
    let now = 1_700_000_000_000;
    let mut cloud_row = row("u1", 1_000, "A");
    cloud_row.state = totpvault_sync::STATE_TRASHED;
    cloud_row.deleted_at = now - 10 * 24 * 3600 * 1000;
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let mut local = Vec::new();
    let outcome = sync_round(&mut local, &transport, &opts(now)).unwrap();
    assert_eq!(outcome.pulled, 1);
    assert_eq!(local.len(), 1);
    assert!(!local[0].is_active());
    assert_eq!(local[0].state, totpvault_sync::STATE_TRASHED);
    assert_eq!(local[0].deleted_at, now - 10 * 24 * 3600 * 1000);
    assert!(!local[0].nonce.is_empty(), "90 天内载荷保留以支持恢复");
}

/// The trash is a restore window, not a privacy scrub: a soft delete keeps the
/// encrypted payload on the cloud row until the window closes.
#[test]
fn a_soft_delete_keeps_the_cloud_payload_for_restore() {
    let mut local = vec![row("u1", 2_000, "B")];
    local[0].state = totpvault_sync::STATE_TRASHED;
    local[0].deleted_at = 2_000;
    local[0].dirty = true;

    let transport = FakeTransport::new();
    sync_round(&mut local, &transport, &opts(3_000)).unwrap();

    let cloud = transport.remote_row("u1").unwrap();
    assert_eq!(cloud.state, totpvault_sync::STATE_TRASHED);
    assert!(
        !cloud.nonce.is_empty() && !cloud.ct.is_empty(),
        "the encrypted payload stays until the 90-day window closes"
    );
}

#[test]
fn stale_local_row_is_suppressed_by_remote_tombstone() {
    let mut cloud_row = row("u1", 2_000, "A");
    cloud_row.state = totpvault_sync::STATE_TRASHED;
    cloud_row.deleted_at = 2_000;
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let mut local = vec![row("u1", 1_000, "B")];
    local[0].base_hlc = Some(hlc(1_000, 0, "B"));
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "B"));

    sync_round(&mut local, &transport, &opts(3_000)).unwrap();
    assert_eq!(local.len(), 1);
    assert!(!local[0].is_active(), "墓碑压制，不复活");
}

#[test]
fn restore_beats_older_remote_tombstone() {
    let mut cloud_row = row("u1", 1_000, "A");
    cloud_row.state = totpvault_sync::STATE_TRASHED;
    cloud_row.deleted_at = 1_000;
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let mut local = vec![row("u1", 2_000, "B")]; // 恢复：新 HLC、state=0
    local[0].base_hlc = Some(hlc(1_000, 0, "A"));
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "A"));
    local[0].dirty = true;

    for _ in 0..2 {
        let outcome = sync_round(&mut local, &transport, &opts(3_000)).unwrap();
        assert_eq!(outcome.conflicts, 0);
        assert_eq!(outcome.deleted_local.len(), 0);
    }
    assert_eq!(local.len(), 1);
    assert!(local[0].is_active());
    let cloud = transport.remote_row("u1").unwrap();
    assert!(cloud.is_active(), "云端也应恢复");
}

#[test]
fn expired_payload_is_purged_without_bumping_the_hlc() {
    let now = 1_700_000_000_000;
    let mut local = vec![row("u1", 1_000, "A")];
    local[0].state = totpvault_sync::STATE_TRASHED;
    local[0].deleted_at = now - 91 * 24 * 3600 * 1000;
    local[0].base_hlc = Some(hlc(1_000, 0, "A"));

    let transport = FakeTransport::new();
    let outcome = sync_round(&mut local, &transport, &opts(now)).unwrap();
    assert_eq!(outcome.tombstones_purged, 1);
    assert_eq!(outcome.deleted_local, vec!["u1".to_string()]);
    assert_eq!(local[0].state, totpvault_sync::STATE_PURGED);
    assert_eq!(local[0].nonce, "");
    assert_eq!(local[0].ct, "");
    assert!(!local[0].dirty, "the state change still reaches the cloud");
    let cloud = transport.remote_row("u1").unwrap();
    assert_eq!(cloud.state, totpvault_sync::STATE_PURGED);
    assert!(
        cloud.nonce.is_empty() && cloud.ct.is_empty(),
        "the cloud payload is cleared, not just the state"
    );
    assert_eq!(
        local[0].hlc,
        hlc(1_000, 0, "A"),
        "expiry is a clock, not a new user edit: never beat an in-window restore"
    );
    assert_eq!(
        local[0].purged_at,
        local[0].deleted_at + 90 * 24 * 3600 * 1000
    );
    assert!(!local[0].is_active(), "墓碑行保留");
}

#[test]
fn expired_record_cannot_be_restored_halfway() {
    let now = 1_700_000_000_000;
    let mut cloud_row = row("u1", 2_000, "A");
    cloud_row.state = totpvault_sync::STATE_PURGED;
    cloud_row.deleted_at = now - 180 * 24 * 3600 * 1000;
    cloud_row.nonce.clear();
    cloud_row.ct.clear();
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let mut local = vec![row("u1", 2_000, "A")];
    local[0].state = totpvault_sync::STATE_PURGED;
    local[0].deleted_at = now - 180 * 24 * 3600 * 1000;
    local[0].nonce.clear();
    local[0].ct.clear();
    local[0].base_hlc = Some(hlc(2_000, 0, "A"));
    local[0].max_seen_hlc = Some(hlc(2_000, 0, "A"));

    let outcome = sync_round(&mut local, &transport, &opts(now)).unwrap();
    assert_eq!(outcome.deleted_local.len(), 0);
    assert_eq!(outcome.conflicts, 0);
    assert_eq!(local.len(), 1);
    assert_eq!(local[0].state, totpvault_sync::STATE_PURGED);
    assert!(local[0].nonce.is_empty() && local[0].ct.is_empty());
    assert_eq!(outcome.tombstones_purged, 0, "已经是墓碑，不重复清理");
}

#[test]
fn offline_180_days_tombstone_still_suppresses_resurrection() {
    let now = 1_700_000_000_000;
    let mut cloud_row = row("u1", 1_000, "A");
    cloud_row.state = totpvault_sync::STATE_PURGED;
    cloud_row.deleted_at = now - 180 * 24 * 3600 * 1000;
    cloud_row.nonce.clear();
    cloud_row.ct.clear();
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    // 离线设备仍以为这条账号存在（旧版本）。
    let mut local = vec![row("u1", 500, "B")];
    local[0].base_hlc = Some(hlc(500, 0, "B"));
    local[0].max_seen_hlc = Some(hlc(500, 0, "B"));

    let outcome = sync_round(&mut local, &transport, &opts(now)).unwrap();
    assert_eq!(local.len(), 1);
    assert_eq!(local[0].state, totpvault_sync::STATE_PURGED);
    assert!(local[0].nonce.is_empty() && local[0].ct.is_empty());
    assert_eq!(outcome.deleted_local, vec!["u1".to_string()]);
    assert_eq!(outcome.conflicts, 0);
    assert_eq!(transport.remote_row_count(), 1, "墓碑永久保留，不 GC 死锁");
}

// ── #9 旧副本永不覆盖本地较新的行 ────────────────────────────────

#[test]
fn an_older_remote_copy_never_overwrites_the_newer_local_row() {
    let mut local = vec![row("u1", 2_000, "B")];
    local[0].base_hlc = Some(hlc(500, 0, "B"));
    local[0].max_seen_hlc = Some(hlc(2_000, 0, "B"));

    let transport = FakeTransport::remote_rows(vec![row("u1", 1_500, "A")]); // 旧副本

    let outcome = sync_round(&mut local, &transport, &opts(3_000)).unwrap();
    assert_eq!(outcome.conflicts, 0);
    assert_eq!(local.len(), 1);
    assert_eq!(
        local[0].hlc,
        hlc(2_000, 0, "B"),
        "the newer local time wins"
    );
    assert!(!local[0].dirty);
    assert_eq!(
        transport.remote_row("u1").unwrap().hlc,
        hlc(2_000, 0, "B"),
        "the newer local row is pushed back over the stale cloud copy"
    );
}

#[test]
fn a_merge_takes_the_newer_time_per_row() {
    let mut local = vec![row("u1", 2_000, "B"), row("u2", 1_000, "B")];
    local[0].base_hlc = Some(hlc(500, 0, "B"));
    local[0].max_seen_hlc = Some(hlc(2_000, 0, "B"));
    local[1].base_hlc = Some(hlc(500, 0, "B"));
    local[1].max_seen_hlc = Some(hlc(500, 0, "B"));

    let transport = FakeTransport::remote_rows(vec![row("u1", 1_500, "A"), row("u2", 3_000, "A")]);
    sync_round(&mut local, &transport, &opts(4_000)).unwrap();

    let u1 = local.iter().find(|r| r.key == "u1").unwrap();
    let u2 = local.iter().find(|r| r.key == "u2").unwrap();
    assert_eq!(u1.hlc, hlc(2_000, 0, "B"), "本地较新的行保持");
    assert_eq!(u2.hlc, hlc(3_000, 0, "A"), "云端较新的行覆盖本地");
}

// ── #7 / #10 / #15 分页、游标空洞、属性收敛 ──────────────────────

#[test]
fn pull_paginates_until_short_page_and_advances_cursor() {
    let rows: Vec<Row> = (0..5)
        .map(|i| row(&format!("u{i}"), 1_000 + i as i64, "A"))
        .collect();
    let transport = FakeTransport::remote_rows(rows);
    let mut local = Vec::new();

    let mut o = opts(2_000);
    o.page_limit = 2;
    let outcome = sync_round(&mut local, &transport, &o).unwrap();
    assert_eq!(outcome.pulled, 5);
    assert_eq!(local.len(), 5);
    assert_eq!(outcome.cursor.wall, 1_004 - 600_000);
}

#[test]
fn safety_window_recovers_row_missing_from_stale_replica() {
    let rows: Vec<Row> = (0..3)
        .map(|i| row(&format!("u{i}"), 1_000 + i as i64, "A"))
        .collect();
    let mut transport = FakeTransport::remote_rows(rows);
    transport.stale_skip = vec!["u1".to_string()]; // 旧副本缺中间一行
    let mut local = Vec::new();

    let first = sync_round(&mut local, &transport, &opts(2_000)).unwrap();
    assert_eq!(first.pulled, 2);
    assert_eq!(local.len(), 2);
    assert!(local.iter().all(|r| r.key != "u1"));
    assert_eq!(first.cursor.wall, 1_002 - 600_000, "游标必须回退安全窗口");

    // 副本追上后，下一轮靠安全窗口把 u1 重新拉回。
    transport.clear_stale_skip();
    let second = sync_round(&mut local, &transport, &opts(2_000)).unwrap();
    assert_eq!(second.pulled, 3);
    assert_eq!(local.len(), 3);
    assert!(local.iter().any(|r| r.key == "u1"));
    assert_eq!(
        local.iter().filter(|r| r.key == "u1").count(),
        1,
        "不产生重复行"
    );
    assert_eq!(second.conflicts, 0);
}

#[test]
fn property_lcg_interleaved_edits_converge() {
    let transport = FakeTransport::new();
    let mut dev_a: Vec<Row> = Vec::new();
    let mut dev_b: Vec<Row> = Vec::new();
    let clock_a = HlcClock::new("A");
    let clock_b = HlcClock::new("B");
    let mut rng = 12_345_678u64;
    let mut now = 1_700_000_000_000i64;
    let keys = ["u0", "u1", "u2", "u3", "u4"];

    for step in 0..120 {
        rng = rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let use_a = (rng >> 33) & 1 == 0;
        let idx = ((rng >> 40) as usize) % keys.len();
        let key = keys[idx];
        now += 1_000;

        let (local, clock, device, other) = if use_a {
            (&mut dev_a, &clock_a, "A", &mut dev_b)
        } else {
            (&mut dev_b, &clock_b, "B", &mut dev_a)
        };
        let last = local.iter().find(|r| r.key == key).map(|r| r.hlc.clone());
        let new_hlc = clock.local(now, last.as_ref());
        let nonce = format!("nonce-{step}-{device}");
        if let Some(existing) = local.iter_mut().find(|r| r.key == key) {
            existing.hlc = new_hlc;
            existing.dirty = true;
            existing.nonce = nonce;
        } else {
            local.push(Row {
                key: key.to_string(),
                rev: 1,
                hlc: new_hlc,
                base_hlc: last,
                deleted_at: 0,
                state: 0,
                purged_at: 0,
                nonce,
                ct: "ct".to_string(),
                dirty: true,
                max_seen_hlc: None,
                force: false,
            });
        }

        // 每次只有一个设备编辑，并在切换到另一台前立即收敛。
        sync_round(local, &transport, &device_opts(device, now)).unwrap();
        sync_round(
            other,
            &transport,
            &device_opts(if use_a { "B" } else { "A" }, now),
        )
        .unwrap();
    }

    sync_round(&mut dev_a, &transport, &device_opts("A", now + 1_000)).unwrap();
    sync_round(&mut dev_b, &transport, &device_opts("B", now + 2_000)).unwrap();

    assert_eq!(dev_a.len(), keys.len());
    assert_eq!(dev_b.len(), keys.len());
    for a in &dev_a {
        let b = dev_b.iter().find(|r| r.key == a.key).unwrap();
        assert_eq!(a.hlc, b.hlc, "key {} 的 HLC 必须收敛", a.key);
        assert_eq!(a.nonce, b.nonce, "key {} 的载荷必须收敛", a.key);
        assert_eq!(a.state, b.state);
        assert!(!a.dirty && !b.dirty);
    }
    assert_eq!(transport.remote_row_count(), keys.len());
}

// ── 分批边界与额外幂等性 ─────────────────────────────────────────

#[test]
fn batch_boundary_7_rows_fit_and_8_rows_are_split() {
    assert_eq!(7 * ROWS_COLS, 98);
    assert_eq!(8 * ROWS_COLS, 112);

    let transport = FakeTransport::new();
    let mut o = opts(2_000);
    o.batch_limit = batch_size(ROWS_COLS);

    // 7 行：一批搞定，只调用一次 push。
    let mut local: Vec<Row> = (0..7)
        .map(|i| {
            let mut r = row(&format!("a{i}"), 1_000 + i as i64, "A");
            r.dirty = true;
            r
        })
        .collect();
    let before = transport.ops();
    sync_round(&mut local, &transport, &o).unwrap();
    assert_eq!(transport.ops() - before, 7); // meta/ensure_schema/put_meta/pull/push/put_device/purge
    assert!(local.iter().all(|r| !r.dirty));

    // 8 行：切成 7 + 1 两批，不报错。
    let transport = FakeTransport::new();
    let mut local: Vec<Row> = (0..8)
        .map(|i| {
            let mut r = row(&format!("b{i}"), 2_000 + i as i64, "A");
            r.dirty = true;
            r
        })
        .collect();
    let before = transport.ops();
    sync_round(&mut local, &transport, &o).unwrap();
    assert_eq!(transport.ops() - before, 8);
    assert_eq!(transport.remote_row_count(), 8);
    assert!(local.iter().all(|r| !r.dirty));
}

#[test]
fn a_losing_edit_never_leaves_a_copy_behind() {
    let mut local = vec![row("u1", 2_000, "B")];
    local[0].base_hlc = Some(hlc(1_000, 0, "A"));
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "A"));
    local[0].dirty = true;

    let mut cloud_row = row("u1", 2_100, "A");
    cloud_row.base_hlc = Some(hlc(1_000, 0, "A"));
    let transport = FakeTransport::remote_rows(vec![cloud_row]);

    let first = sync_round(&mut local, &transport, &device_opts("C", 1_700_000_000_000)).unwrap();
    assert_eq!(first.conflicts, 0);
    let rows_after_first = local.len();
    for _ in 0..5 {
        let outcome =
            sync_round(&mut local, &transport, &device_opts("C", 1_700_000_000_000)).unwrap();
        assert_eq!(outcome.conflicts, 0);
        assert_eq!(local.len(), rows_after_first);
    }
    assert_eq!(local.len(), 1, "one account key stays one record");
}

// ── permanent delete (state 2) ────────────────────────────────────

fn purged(key: &str, wall: i64, dev: &str) -> Row {
    let mut row = row(key, wall, dev);
    row.deleted_at = wall;
    row.state = totpvault_sync::STATE_PURGED;
    row.purged_at = wall;
    row.nonce.clear();
    row.ct.clear();
    row
}

/// A permanent delete must scrub the cloud copy too: the tombstone row stays, the
/// encrypted name/issuer/secret payload does not.
#[test]
fn a_local_purge_replaces_the_cloud_payload_with_an_empty_tombstone() {
    let transport = FakeTransport::remote_rows(vec![row("u1", 1_000, "A")]);
    let mut local = vec![purged("u1", 2_000, "B")];
    local[0].dirty = true;
    local[0].base_hlc = Some(hlc(500, 0, "B"));
    local[0].max_seen_hlc = Some(hlc(500, 0, "B"));

    let outcome = sync_round(&mut local, &transport, &opts(3_000)).unwrap();
    assert_eq!(outcome.pushed, 1);
    assert_eq!(outcome.conflicts, 0);
    assert_eq!(local[0].state, totpvault_sync::STATE_PURGED);
    assert!(local[0].nonce.is_empty() && local[0].ct.is_empty());
    assert!(!local[0].dirty, "the scrub reached the cloud");

    let cloud = transport.remote_row("u1").unwrap();
    assert_eq!(cloud.state, totpvault_sync::STATE_PURGED);
    assert!(
        cloud.nonce.is_empty() && cloud.ct.is_empty(),
        "a purge must replace the cloud payload, not just flip the state"
    );
}

#[test]
fn a_purge_suppresses_a_stale_newer_copy_that_never_saw_it() {
    let transport = FakeTransport::remote_rows(vec![purged("u1", 1_000, "A")]);
    // Clock is ahead, and this device never observed the purge. It must not win.
    let mut local = vec![row("u1", 5_000, "B")];
    local[0].dirty = true;
    local[0].max_seen_hlc = Some(hlc(500, 0, "B"));

    let outcome = sync_round(&mut local, &transport, &opts(6_000)).unwrap();
    assert_eq!(local[0].state, totpvault_sync::STATE_PURGED);
    assert!(local[0].nonce.is_empty() && local[0].ct.is_empty());
    assert_eq!(outcome.deleted_local, vec!["u1".to_string()]);
    assert_eq!(
        transport.remote_row("u1").unwrap().state,
        totpvault_sync::STATE_PURGED,
        "the stale copy must not overwrite the cloud tombstone"
    );
}

#[test]
fn a_device_that_saw_the_purge_may_explicitly_readd_it() {
    let transport = FakeTransport::remote_rows(vec![purged("u1", 1_000, "A")]);
    let mut local = vec![row("u1", 2_000, "B")]; // a real re-add after observing the purge
    local[0].dirty = true;
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "A"));
    local[0].force = true;

    let outcome = sync_round(&mut local, &transport, &opts(3_000)).unwrap();
    assert!(local[0].is_active());
    assert_eq!(local[0].state, totpvault_sync::STATE_ACTIVE);
    assert_eq!(outcome.deleted_local.len(), 0);
    let cloud = transport.remote_row("u1").unwrap();
    assert_eq!(cloud.state, totpvault_sync::STATE_ACTIVE);
    assert!(!cloud.force, "force is a one-shot local marker");
}

#[test]
fn a_forced_readd_wins_even_on_a_fresh_device() {
    let transport = FakeTransport::remote_rows(vec![purged("u1", 1_000, "A")]);
    let mut local = vec![row("u1", 2_000, "C")];
    local[0].dirty = true;
    local[0].force = true; // user typed/scanned the key again on a new device

    sync_round(&mut local, &transport, &opts(3_000)).unwrap();
    assert_eq!(local[0].state, totpvault_sync::STATE_ACTIVE);
    assert_eq!(
        transport.remote_row("u1").unwrap().state,
        totpvault_sync::STATE_ACTIVE
    );
}

#[test]
fn a_later_soft_delete_never_downgrades_a_purge() {
    let mut cloud = row("u1", 2_000, "A");
    cloud.state = totpvault_sync::STATE_TRASHED;
    cloud.deleted_at = 2_000;
    let transport = FakeTransport::remote_rows(vec![cloud]);

    let mut local = vec![purged("u1", 1_000, "B")];
    local[0].max_seen_hlc = Some(hlc(1_000, 0, "B"));

    let outcome = sync_round(&mut local, &transport, &opts(3_000)).unwrap();
    assert_eq!(local[0].state, totpvault_sync::STATE_PURGED);
    assert!(
        local[0].hlc > hlc(2_000, 0, "A"),
        "the purge is re-asserted above the soft delete"
    );
    assert_eq!(local[0].deleted_at, 1_000, "the 90-day anchor is not moved");
    assert!(outcome.conflicts >= 1);
    let cloud = transport.remote_row("u1").unwrap();
    assert_eq!(cloud.state, totpvault_sync::STATE_PURGED);
    assert!(cloud.ct.is_empty());
}

#[test]
fn a_purged_tombstone_is_never_dropped_from_the_cloud() {
    let transport = FakeTransport::remote_rows(vec![purged("u1", 1_000, "A")]);
    let mut local = Vec::new();
    for _ in 0..3 {
        sync_round(&mut local, &transport, &opts(1_700_000_000_000)).unwrap();
    }
    assert_eq!(transport.remote_row_count(), 1);
    assert_eq!(
        transport.remote_row("u1").unwrap().state,
        totpvault_sync::STATE_PURGED
    );
}
