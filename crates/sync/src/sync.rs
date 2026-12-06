use std::collections::HashSet;

use crate::clock::HlcClock;
use crate::error::SyncError;
use crate::model::{
    Cursor, Hlc, Meta, Row, SyncOptions, SyncOutcome, DEFAULT_APP_TAG, SCHEMA_VER, STATE_ACTIVE,
    STATE_PURGED, STATE_TRASHED,
};
use crate::transport::SyncTransport;

fn higher_hlc(seen: &Option<Hlc>, candidate: &Hlc) -> Option<Hlc> {
    match seen {
        Some(current) if current >= candidate => Some(current.clone()),
        _ => Some(candidate.clone()),
    }
}

fn cursor_of_row(row: &Row) -> Cursor {
    Cursor {
        wall: row.hlc.wall,
        ctr: row.hlc.ctr,
        dev: row.hlc.dev.clone(),
        key: row.key.clone(),
    }
}

fn max_remote_cursor(rows: &[Row]) -> Option<Cursor> {
    rows.iter()
        .map(cursor_of_row)
        .max_by(|a, b| (a.wall, a.ctr, &a.dev, &a.key).cmp(&(b.wall, b.ctr, &b.dev, &b.key)))
}

/// Push every row whose local state has not reached the cloud yet.
///
/// A rejected row stays dirty: the cloud holds a newer time, and the merge below
/// decides whether that newer state should replace the local copy. `force` is a
/// one-shot local marker: once the cloud accepted the re-add, it is no longer needed.
fn push_dirty<T: SyncTransport>(
    local: &mut [Row],
    transport: &T,
    opts: &SyncOptions,
    outcome: &mut SyncOutcome,
) -> Result<(), SyncError> {
    let dirty: Vec<Row> = local.iter().filter(|row| row.dirty).cloned().collect();
    let batch_limit = opts.batch_limit.max(1);
    for batch in dirty.chunks(batch_limit) {
        let accepted = transport.push(batch)?;
        let accepted: HashSet<&str> = accepted.iter().map(String::as_str).collect();
        for row in local.iter_mut() {
            if row.dirty && accepted.contains(row.key.as_str()) {
                row.dirty = false;
                row.base_hlc = Some(row.hlc.clone());
                row.force = false;
                outcome.pushed += 1;
            }
        }
    }
    Ok(())
}

/// One sync round: last-writer-wins for edits, but a permanent delete is terminal.
///
/// The identity of a record is its key (one account key, one record); an ordinary edit
/// and a soft delete are decided by the record's last-modified HLC. A purged record is
/// different: a stale copy that never saw the purge must not resurrect it, even when its
/// wall clock is ahead. Only a device that has already observed the purge (or an explicit
/// user re-add, carried by `force`) may bring the key back.
///
/// The round pulls before it pushes. A stale device therefore reads the purge first and
/// never overwrites the cloud tombstone before learning about it. Every round pulls the
/// whole vault, so a row the cloud lost is detected and pushed back.
///
/// On error `local` is fully restored: pull may already have merged halfway, so the
/// snapshot covers the whole round.
pub fn sync_round<T: SyncTransport>(
    local: &mut Vec<Row>,
    transport: &T,
    opts: &SyncOptions,
) -> Result<SyncOutcome, SyncError> {
    let snapshot = local.clone();
    match sync_round_inner(local, transport, opts) {
        Ok(outcome) => Ok(outcome),
        Err(err) => {
            *local = snapshot;
            Err(err)
        }
    }
}

fn sync_round_inner<T: SyncTransport>(
    local: &mut Vec<Row>,
    transport: &T,
    opts: &SyncOptions,
) -> Result<SyncOutcome, SyncError> {
    let mut outcome = SyncOutcome {
        pushed: 0,
        pulled: 0,
        conflicts: 0,
        cursor: Cursor::default(),
        tombstones_purged: 0,
        deleted_local: Vec::new(),
    };
    let clock = HlcClock::new(opts.device_id.clone());

    // ── 首次连接 / schema 迁移 ────────────────────────────────
    match transport.meta()? {
        Some(meta) => {
            if meta.app_tag != DEFAULT_APP_TAG {
                return Err(SyncError::Schema {
                    detail: format!("unexpected app_tag: {}", meta.app_tag),
                });
            }
            if meta.schema_ver != SCHEMA_VER {
                // No in-place migration by design: an old database is recreated by
                // the operator, not silently altered by a client.
                return Err(SyncError::Schema {
                    detail: format!(
                        "unsupported schema_ver: {} (recreate the database)",
                        meta.schema_ver
                    ),
                });
            }
        }
        None => {
            transport.ensure_schema()?;
            if !local.is_empty() {
                transport.put_meta(&Meta::default())?;
            }
        }
    }

    // ── ① pull：整库拉取，翻页直到不足 page_limit ─────────────
    let mut cursor = Cursor {
        wall: i64::MIN,
        ctr: 0,
        dev: String::new(),
        key: String::new(),
    };
    let page_limit = opts.page_limit.max(1);
    let mut remote_rows: Vec<Row> = Vec::new();
    let mut max_remote: Option<Cursor> = None;
    loop {
        let page = transport.pull(cursor.clone(), page_limit)?;
        if page.is_empty() {
            break;
        }
        let next = max_remote_cursor(&page).unwrap();
        max_remote = Some(match max_remote.take() {
            Some(current) if current > next => current,
            _ => next.clone(),
        });
        let last_page = page.len() < page_limit;
        remote_rows.extend(page);
        if last_page {
            break;
        }
        // 防止 transport 返回重复页导致死循环。
        if next <= cursor {
            break;
        }
        cursor = next;
    }

    // ── ② merge：编辑按 HLC 双向覆盖；彻底删除是终态 ──────────
    let mut remote_keys: HashSet<String> = HashSet::new();
    for remote in remote_rows {
        remote_keys.insert(remote.key.clone());
        outcome.pulled += 1;

        let idx = match local.iter().position(|r| r.key == remote.key) {
            Some(idx) => idx,
            None => {
                // 本地没有、云端有：下载。彻底删除只落一个无载荷 marker，回收站
                // 和列表都不会显示它，但旧副本从此有东西可以压制。
                let mut inserted = remote.clone();
                inserted.dirty = false;
                inserted.base_hlc = Some(remote.hlc.clone());
                inserted.max_seen_hlc = Some(remote.hlc.clone());
                if inserted.is_purged() {
                    outcome.deleted_local.push(inserted.key.clone());
                }
                local.push(inserted);
                continue;
            }
        };

        let current = &mut local[idx];
        let seen = higher_hlc(&current.max_seen_hlc, &remote.hlc);
        let remote_state = remote.state;
        let local_state = current.state;

        if remote_state == STATE_PURGED {
            // A purge is authoritative unless the local row is strictly newer and can
            // prove it already observed the purge (or the user explicitly re-added it).
            if local_state == STATE_PURGED {
                if remote.hlc > current.hlc {
                    *current = remote;
                    current.dirty = false;
                    current.base_hlc = Some(current.hlc.clone());
                } else if current.hlc > remote.hlc {
                    current.dirty = true;
                }
                current.max_seen_hlc = seen;
            } else if remote.hlc > current.hlc {
                *current = remote;
                current.dirty = false;
                current.base_hlc = Some(current.hlc.clone());
                current.force = false;
                current.max_seen_hlc = seen;
                outcome.deleted_local.push(current.key.clone());
            } else if current.hlc > remote.hlc {
                let saw = current
                    .max_seen_hlc
                    .as_ref()
                    .is_some_and(|h| h >= &remote.hlc);
                if current.force || saw {
                    current.dirty = true;
                    current.max_seen_hlc = seen;
                } else {
                    // Clock skew / an old backup: it never saw the delete, so its
                    // "newer" time does not win.
                    *current = remote;
                    current.dirty = false;
                    current.base_hlc = Some(current.hlc.clone());
                    current.force = false;
                    current.max_seen_hlc = seen;
                    outcome.deleted_local.push(current.key.clone());
                }
            } else {
                // Same HLC: the purge wins. It is the terminal state.
                *current = remote;
                current.dirty = false;
                current.base_hlc = Some(current.hlc.clone());
                current.force = false;
                current.max_seen_hlc = seen;
                outcome.deleted_local.push(current.key.clone());
            }
        } else if local_state == STATE_PURGED {
            // A local marker stays terminal against a soft delete. An active row is
            // accepted only when it is strictly newer (an explicit re-add elsewhere).
            if remote_state == STATE_ACTIVE && remote.hlc > current.hlc {
                *current = remote;
                current.dirty = false;
                current.base_hlc = Some(current.hlc.clone());
                current.force = false;
                current.max_seen_hlc = seen;
            } else {
                if remote_state == STATE_TRASHED && remote.hlc > current.hlc {
                    // Another device soft-deleted after our purge and still carries the
                    // payload. Re-assert the purge with a fresh HLC, without touching
                    // the delete timestamp that the 90-day window is anchored to.
                    let last = current.hlc.clone().max(remote.hlc.clone());
                    let h = clock.local(opts.now_ms, Some(&last));
                    current.hlc = h;
                    current.rev = current.rev.saturating_add(1);
                    current.base_hlc = None;
                    current.dirty = true;
                    current.force = false;
                    outcome.conflicts += 1;
                } else if current.hlc > remote.hlc {
                    current.dirty = true;
                }
                current.max_seen_hlc = higher_hlc(&seen, &remote.hlc);
            }
        } else {
            // Neither side is purged: ordinary last-writer-wins.
            if remote.hlc > current.hlc {
                *current = remote;
                current.dirty = false;
                current.base_hlc = Some(current.hlc.clone());
                current.force = false;
                current.max_seen_hlc = seen;
            } else if current.hlc > remote.hlc {
                current.max_seen_hlc = seen;
                current.dirty = true;
            } else {
                current.max_seen_hlc = seen;
            }
        }
    }

    // 云端没有、本地有：重新上传（库被清空或旧副本丢了这一行）。
    for row in local.iter_mut() {
        if !remote_keys.contains(row.key.as_str()) {
            row.dirty = true;
        }
    }

    // ── ③ 90 天到期：清载荷并转为终态，但不改 HLC ────────────
    // 到期是时间的函数，不是一次新的用户编辑。用旧 HLC 推一次 `state=2`，云端
    // 的条件写 `>=` 会接受；这样窗口内最后一天在离线设备上做的恢复不会被一个
    // 「现在」的 HLC 压过去。
    let cutoff = opts.now_ms.saturating_sub(opts.trash_ttl_ms);
    for row in local.iter_mut() {
        if row.is_trashed() && row.deleted_at > 0 && row.deleted_at < cutoff {
            row.state = STATE_PURGED;
            row.purged_at = row.deleted_at.saturating_add(opts.trash_ttl_ms);
            row.nonce.clear();
            row.ct.clear();
            row.force = false;
            row.dirty = true;
            outcome.tombstones_purged += 1;
            outcome.deleted_local.push(row.key.clone());
        }
    }

    // ── ④ 把本地较新的行写回云端（包含刚转终态的墓碑）────────
    push_dirty(local, transport, opts, &mut outcome)?;

    // ── ⑤ 整批成功才推进游标 + put_device ──────────────────────
    let end_cursor = match max_remote {
        Some(max) => max.rewind_ms(opts.safety_window_ms),
        None => cursor,
    };
    outcome.cursor = end_cursor.clone();
    transport.put_device(&opts.device_id, &opts.device_name, opts.now_ms, &end_cursor)?;

    // ── ⑥ 云端过期载荷清理（没有本地副本的行也照顾到）──────────
    transport.purge_expired(cutoff, opts.trash_ttl_ms)?;

    // ⑦ 幂等由 push 的接受集 + merge 的 HLC 判据共同保证。
    outcome.deleted_local.sort();
    outcome.deleted_local.dedup();
    Ok(outcome)
}
