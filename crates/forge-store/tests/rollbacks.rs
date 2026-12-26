use artisan_api::{CreateProject, CreateThread, EngineConfig, EngineId, ProjectId, ThreadId};
use forge_store::{BlobCollection, OpenStoreError, Store};
use std::path::Path;

const NEWER: usize = 1000;

async fn thread(store: &Store, title: &str) {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .expect("create the project");
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: Some(title.into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .expect("create the thread");
}

async fn titles(store: &Store) -> Vec<String> {
    store
        .state()
        .await
        .expect("read the state")
        .threads
        .into_iter()
        .filter_map(|thread| thread.title)
        .collect()
}

fn raw(dir: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.join("forge.sqlite3")).expect("open the database directly")
}

fn version(dir: &Path) -> usize {
    raw(dir)
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read the schema version")
}

async fn upgraded_by_a_newer_forge(dir: &Path) {
    thread(
        &Store::open(dir).expect("this Forge creates its database"),
        "Before the upgrade",
    )
    .await;
    let backup = dir.join(format!("forge.sqlite3.schema-{}", Store::schema_version()));
    raw(dir)
        .execute(
            include_str!("rollbacks/back_up.sql"),
            [backup.to_str().expect("a Unicode temp path")],
        )
        .expect("the newer Forge backs up the older schema");
    thread(&Store::open(dir).expect("reopen"), "After the upgrade").await;
    raw(dir)
        .execute_batch(include_str!("rollbacks/newer.sql"))
        .expect("the newer Forge stamps its schema");
}

#[tokio::test(flavor = "multi_thread")]
async fn ae_and_other_openers_refuse_a_newer_database_and_leave_it_alone() {
    let dir = tempfile::tempdir().expect("create the data folder");
    upgraded_by_a_newer_forge(dir.path()).await;

    let refused = Store::open(dir.path()).expect_err("a plain open refuses");
    assert!(
        matches!(refused, OpenStoreError::Migrate { .. }),
        "{refused:?}"
    );
    let refused = Store::open_current(dir.path()).expect_err("ae's open refuses");
    assert!(
        matches!(refused, OpenStoreError::Mismatch { found: NEWER, .. }),
        "{refused:?}"
    );
    assert_eq!(version(dir.path()), NEWER, "the newer database stays");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .expect("list the data folder")
        .map(|entry| {
            entry
                .expect("read an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        !names.iter().any(|name| name.contains("rolled-back")),
        "nothing was rolled back: {names:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn forge_rolls_back_a_newer_database_and_reports_it_until_dismissed() {
    let dir = tempfile::tempdir().expect("create the data folder");
    upgraded_by_a_newer_forge(dir.path()).await;
    let lock = forge_store::DataLock::acquire(dir.path()).expect("hold the data lock");

    let store = Store::open_restoring(&lock).expect("Forge rolls back");
    assert_eq!(titles(&store).await, ["Before the upgrade"]);
    let rollback = store
        .state()
        .await
        .expect("read the state")
        .database_rollback
        .expect("the state says the database was rolled back");
    assert_eq!(
        (rollback.found, rollback.restored),
        (
            u32::try_from(NEWER).expect("small"),
            u32::try_from(Store::schema_version()).expect("small")
        )
    );
    assert!(
        Path::new(&rollback.set_aside).is_file(),
        "the newer data is kept at {}",
        rollback.set_aside
    );
    drop(store);

    let store = Store::open_restoring(&lock).expect("Forge starts again");
    let state = store.state().await.expect("read the state");
    assert!(
        state.database_rollback.is_some(),
        "the notice survives a restart"
    );
    let (reloaded, cursor) = store.resume_state(state.head).await.unwrap();
    assert_eq!(cursor, None);
    assert_eq!(reloaded.database_rollback, state.database_rollback);
    assert_eq!(reloaded.threads, state.threads);
    let thread = &state.threads[0].id;
    assert!(
        !store
            .transcript_unchanged(thread, state.head)
            .await
            .unwrap()
    );
    store.dismiss_rollback().await.expect("dismiss the notice");
    assert!(
        store
            .transcript_unchanged(thread, state.head)
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .state()
            .await
            .expect("read the state")
            .database_rollback,
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_only_the_set_aside_database_uses_survives_blob_collection() {
    use artisan_api::{ItemId, SendMessage};
    use std::time::{Duration, SystemTime};
    let dir = tempfile::tempdir().expect("create the data folder");
    let store = Store::open(dir.path()).expect("this Forge creates its database");
    thread(&store, "Before the upgrade").await;
    let id = store.state().await.expect("read the state").threads[0]
        .id
        .clone();
    drop(store);
    let backup = dir
        .path()
        .join(format!("forge.sqlite3.schema-{}", Store::schema_version()));
    raw(dir.path())
        .execute(
            include_str!("rollbacks/back_up.sql"),
            [backup.to_str().expect("a Unicode temp path")],
        )
        .expect("the newer Forge backs up the older schema");
    let store = Store::open(dir.path()).expect("the newer Forge opens");
    let image = webp::Encoder::from_rgb(&[9, 9, 9], 1, 1)
        .encode_lossless()
        .to_vec();
    let hash = store.put_blob(image).await.expect("store the image").hash;
    store
        .send_message(
            id,
            SendMessage {
                id: ItemId::new(),
                text: "Look at this".into(),
                images: vec![hash.clone()],
                config: None,
                draft: None,
                steer: artisan_api::Steer::Queue,
            },
            forge_store::Acceptance::default(),
        )
        .await
        .expect("send the image after the upgrade");
    drop(store);
    raw(dir.path())
        .execute_batch(include_str!("rollbacks/newer.sql"))
        .expect("the newer Forge stamps its schema");

    let lock = forge_store::DataLock::acquire(dir.path()).expect("hold the data lock");
    let store = Store::open_restoring(&lock).expect("Forge rolls back");
    std::fs::File::options()
        .write(true)
        .open(store.blob_path(&hash).expect("the image is still on disk"))
        .expect("open the image")
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .expect("age the image past the collection grace");
    let unused = store
        .put_blob(
            webp::Encoder::from_rgb(&[7, 7, 7], 1, 1)
                .encode_lossless()
                .to_vec(),
        )
        .await
        .expect("store an image nothing uses")
        .hash;
    std::fs::File::options()
        .write(true)
        .open(store.blob_path(&unused).expect("the image is on disk"))
        .expect("open the image")
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .expect("age the image past the collection grace");

    assert!(
        matches!(
            store.gc_blobs().await.expect("collect unreferenced images"),
            BlobCollection::Awaits { kept } if kept.len() == 1
        ),
        "no image goes while the set-aside database's images aren't listed"
    );
    assert!(store.blob_path(&hash).is_some());
    assert!(store.blob_path(&unused).is_some());

    store
        .list_kept_images()
        .await
        .expect("list what the set-aside database uses");
    assert_eq!(
        store.gc_blobs().await.expect("collect unreferenced images"),
        BlobCollection::Removed(1)
    );
    assert!(
        store.blob_path(&hash).is_some(),
        "the image the set-aside database shows is still on disk"
    );
    assert!(store.blob_path(&unused).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_backup_is_reported_and_does_not_keep_unused_images_forever() {
    use std::time::{Duration, SystemTime};
    let dir = tempfile::tempdir().expect("create the data folder");
    let store = Store::open(dir.path()).expect("this Forge creates its database");
    let backup = dir
        .path()
        .join(format!("forge.sqlite3.schema-{}", Store::schema_version()));
    std::fs::write(&backup, "a disk lost this backup".repeat(400)).expect("damage a backup");
    let image = webp::Encoder::from_rgb(&[9, 9, 9], 1, 1)
        .encode_lossless()
        .to_vec();
    let hash = store.put_blob(image).await.expect("store the image").hash;
    std::fs::File::options()
        .write(true)
        .open(store.blob_path(&hash).expect("the image is on disk"))
        .expect("open the image")
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .expect("age the image past the collection grace");

    store
        .list_kept_images()
        .await
        .expect("find the backup damaged");

    assert_eq!(
        store.gc_blobs().await.expect("collect unreferenced images"),
        BlobCollection::Removed(1)
    );
    let damaged = forge_store::admin::unreadable_kept_databases(dir.path())
        .expect("name the damaged databases");
    assert_eq!(
        damaged.iter().map(|kept| &kept.path).collect::<Vec<_>>(),
        [&backup]
    );
}

#[cfg(unix)]
fn permit(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .expect("change who may read the backup");
}

#[cfg(unix)]
async fn put_unused(store: &Store, shade: u8) {
    use std::time::{Duration, SystemTime};
    let image = webp::Encoder::from_rgb(&[shade; 3], 1, 1)
        .encode_lossless()
        .to_vec();
    let hash = store.put_blob(image).await.expect("store the image").hash;
    std::fs::File::options()
        .write(true)
        .open(store.blob_path(&hash).expect("the image is on disk"))
        .expect("open the image")
        .set_modified(SystemTime::now() - Duration::from_hours(2))
        .expect("age the image past the collection grace");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_forge_cannot_read_keeps_unused_images_for_a_day_and_is_listed_once_it_can() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};
    const HOUR: i64 = 60 * 60 * 1000;
    let dir = tempfile::tempdir().expect("create the data folder");
    drop(Store::open(dir.path()).expect("this Forge creates its database"));
    let backup = dir
        .path()
        .join(format!("forge.sqlite3.schema-{}", Store::schema_version()));
    raw(dir.path())
        .execute(
            include_str!("rollbacks/back_up.sql"),
            [backup.to_str().expect("a Unicode temp path")],
        )
        .expect("an upgrade leaves a backup");
    let clock = Arc::new(AtomicI64::new(1_000 * HOUR));
    let reading = Arc::clone(&clock);
    let lock = forge_store::DataLock::acquire(dir.path()).expect("hold the data lock");
    let store = Store::open_restoring_in(
        &lock,
        forge_store::Environment {
            clock: artisan_api::WallClock::new(move || reading.load(Ordering::SeqCst)),
            ..forge_store::Environment::system()
        },
    )
    .expect("Forge opens");
    put_unused(&store, 9).await;
    permit(&backup, 0o000);
    if std::fs::File::open(&backup).is_ok() {
        test_support::skipped(format_args!("this user may read every file"));
        return;
    }
    let unreadable = || {
        forge_store::admin::unreadable_kept_databases(dir.path())
            .expect("name the unreadable databases")
            .into_iter()
            .map(|kept| kept.path)
            .collect::<Vec<_>>()
    };

    for _hourly in 0..2 {
        store.list_kept_images().await.expect("look at the backup");
        assert!(
            matches!(
                store.gc_blobs().await.expect("collect unreferenced images"),
                BlobCollection::Awaits { .. }
            ),
            "a disk that fails for an hour loses no image a backup may use"
        );
        assert_eq!(
            unreadable(),
            std::slice::from_ref(&backup),
            "`ae status` names it at once"
        );
        clock.fetch_add(HOUR, Ordering::SeqCst);
    }
    clock.fetch_add(24 * HOUR, Ordering::SeqCst);
    store.list_kept_images().await.expect("look a day later");
    assert_eq!(
        store.gc_blobs().await.expect("collect unreferenced images"),
        BlobCollection::Removed(1)
    );

    permit(&backup, 0o600);
    clock.fetch_add(24 * HOUR, Ordering::SeqCst);
    store.list_kept_images().await.expect("look again");
    assert_eq!(unreadable(), Vec::<std::path::PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_never_starts_while_another_forge_holds_the_data() {
    let dir = tempfile::tempdir().expect("create the data folder");
    thread(
        &Store::open(dir.path()).expect("this Forge creates its database"),
        "Kept as it was",
    )
    .await;
    let older = Store::schema_version() - 1;
    raw(dir.path())
        .pragma_update(None, "user_version", older)
        .expect("stamp the schema of an older Forge");
    let held = forge_store::DataLock::acquire(dir.path()).expect("another Forge holds the data");

    let refused = Store::open(dir.path()).expect_err("the upgrade waits for the other Forge");

    assert!(
        matches!(refused, OpenStoreError::HoldUpgrade { .. }),
        "{refused:?}"
    );
    assert_eq!(version(dir.path()), older);
    drop(held);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_done_for_an_older_forge_is_reported_by_the_next_forge() {
    let dir = tempfile::tempdir().expect("create the data folder");
    upgraded_by_a_newer_forge(dir.path()).await;
    let lock = forge_store::DataLock::acquire(dir.path()).expect("hold the data lock");

    let rolled_back = forge_store::admin::roll_back_for(&lock, Store::schema_version())
        .expect("ae rolls back for the older Forge");
    assert!(
        matches!(
            rolled_back,
            forge_store::admin::RolledBack::Restored { found: NEWER, .. }
        ),
        "{rolled_back:?}"
    );
    assert_eq!(version(dir.path()), Store::schema_version());

    let store = Store::open_restoring(&lock).expect("the next Forge starts");
    assert!(
        store
            .state()
            .await
            .expect("read the state")
            .database_rollback
            .is_some(),
        "the next Forge tells the user what was set aside"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_whose_swap_failed_is_not_reported_by_the_forge_that_keeps_the_database() {
    let dir = tempfile::tempdir().expect("create the data folder");
    thread(
        &Store::open(dir.path()).expect("this Forge creates its database"),
        "Kept as it was",
    )
    .await;
    let older = Store::schema_version() - 1;
    let backup = dir.path().join(format!("forge.sqlite3.schema-{older}"));
    let database = raw(dir.path());
    database
        .execute(
            include_str!("rollbacks/back_up.sql"),
            [backup.to_str().expect("a Unicode temp path")],
        )
        .expect("an earlier upgrade left a backup for the older Forge");
    database
        .execute_batch(include_str!("rollbacks/rollback_journal.sql"))
        .expect("leave the database outside write-ahead logging");
    drop(database);
    let blocker = dir.path().join("forge.sqlite3-shm");
    std::fs::create_dir(&blocker).expect("plant what stops the swap");
    let lock = forge_store::DataLock::acquire(dir.path()).expect("hold the data lock");

    let failed = forge_store::admin::roll_back_for(&lock, older)
        .expect_err("the swap to the older database fails");
    std::fs::remove_dir(&blocker).expect("clear the blocker");
    assert_eq!(version(dir.path()), Store::schema_version(), "{failed:?}");

    let store = Store::open_restoring(&lock).expect("this Forge starts again");
    let state = store.state().await.expect("read the state");
    assert_eq!(
        state.database_rollback, None,
        "nothing was rolled back, so nothing is reported"
    );
    assert_eq!(titles(&store).await, ["Kept as it was"]);
}
