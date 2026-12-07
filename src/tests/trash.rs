use super::*;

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
    let (mut state, dir) = fresh_gated_state("expire-local");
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
    state.gate.platform = model::PlatformGate::Present;
    assert!(open_with_os(&mut state), "{:?}", state.gate.auth_error);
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
