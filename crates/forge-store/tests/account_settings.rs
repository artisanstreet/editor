use forge_store::{AccountSettings, Connections, Environment, Store};
use rusqlite::Connection;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[tokio::test]
async fn switching_accounts_cannot_pair_one_cursor_with_another_accounts_entries() {
    let dir = tempfile::tempdir().unwrap();
    let switch = Arc::new(AtomicBool::new(false));
    let pending = Arc::clone(&switch);
    let connections = Connections::new(move |path| {
        let mut conn = Connection::open(path)?;
        let path = path.to_owned();
        let pending = Arc::clone(&pending);
        conn.authorizer(Some(move |context: AuthContext<'_>| {
            if let AuthAction::Read {
                table_name: "account_settings",
                ..
            } = context.action
                && pending.swap(false, Ordering::SeqCst)
            {
                Connection::open(&path)
                    .unwrap()
                    .execute_batch(include_str!("account_settings/switch.sql"))
                    .unwrap();
            }
            Authorization::Allow
        }))?;
        Ok(conn)
    });
    let store = Store::open_in(
        dir.path(),
        Environment {
            connections,
            ..Environment::system()
        },
    )
    .unwrap();
    store
        .hold_account_settings("alice", BTreeMap::new(), Some(1))
        .await
        .unwrap();

    switch.store(true, Ordering::SeqCst);
    let alice = store.account_settings("alice").await.unwrap();
    assert!(
        alice.held.is_empty(),
        "Alice should never see Bob's entries"
    );
    assert_eq!(
        store.account_settings("alice").await.unwrap(),
        AccountSettings::default()
    );
    let bob = store.account_settings("bob").await.unwrap();
    assert_eq!(bob.cursor, Some(2));
    assert_eq!(bob.held["bob-key"].revision, 2);
}

#[tokio::test]
async fn sync_keeps_empty_cursors_and_local_pushes_before_the_first_pull() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .hold_account_settings("alice", BTreeMap::new(), Some(4))
        .await
        .unwrap();
    let alice = store.account_settings("alice").await.unwrap();
    assert_eq!(alice.cursor, Some(4));
    assert!(alice.held.is_empty());
    let changes = BTreeMap::from([(
        "removed".to_owned(),
        forge_store::HeldSetting {
            revision: 8,
            standing: forge_store::Standing::Removed,
        },
    )]);
    store
        .hold_account_settings("bob", changes.clone(), None)
        .await
        .unwrap();
    let bob = store.account_settings("bob").await.unwrap();
    assert_eq!(bob.cursor, None);
    assert_eq!(bob.held, changes);
    assert_eq!(
        store.account_settings("alice").await.unwrap(),
        AccountSettings::default()
    );
}

#[tokio::test]
async fn local_pushes_and_old_pages_save_entries_without_rewinding_the_pull_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut expected = BTreeMap::new();
    for (revision, reached, cursor) in [
        (8, Some(8), 8),
        (9, None, 8),
        (7, Some(7), 8),
        (6, Some(8), 8),
        (10, Some(10), 10),
    ] {
        let changes = BTreeMap::from([(
            format!("entry-{revision}"),
            forge_store::HeldSetting {
                revision,
                standing: forge_store::Standing::Removed,
            },
        )]);
        expected.extend(changes.clone());
        store
            .hold_account_settings("alice", changes, reached)
            .await
            .unwrap();
        let saved = store.account_settings("alice").await.unwrap();
        assert_eq!(saved.cursor, Some(cursor));
        assert_eq!(saved.held, expected);
    }
}
