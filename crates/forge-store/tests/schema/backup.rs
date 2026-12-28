use super::ahead::{copy_ahead_with, hold_checkpoints_pausing};
use super::clone::Cloning;
use super::*;
use crate::retained::KeptImages;
use crate::schema::{MIGRATIONS, Upgrade, apply, migrate_to};
use rusqlite::config::DbConfig;
use std::cell::RefCell;
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

thread_local! {
    static CLONES: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "stands in for a file system call that can fail"
)]
fn refusing(_source: &File, target: &Path) -> std::io::Result<Cloning> {
    CLONES.with_borrow_mut(|clones| clones.push(target.to_owned()));
    Ok(Cloning::Refused(std::io::Error::from(
        std::io::ErrorKind::Unsupported,
    )))
}

fn copied_in_full() -> Vec<String> {
    CLONES.with_borrow_mut(|clones| {
        clones
            .drain(..)
            .map(|target| {
                target
                    .file_name()
                    .expect("a copy has a name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    })
}

fn hold(database: &Path) -> DataLock {
    DataLock::acquire(database.parent().expect("the database is in a folder"))
        .expect("hold the data folder")
}

fn every() -> Progress {
    Progress::every(Duration::from_secs(5))
}

fn upgrade() -> Upgrade {
    Upgrade::of(&crate::Environment::system())
}

fn back_to(database: &Path, supported: usize) -> Result<Rollback, RollbackError> {
    roll_back(database, supported, 1, &every())
}

fn interrupted_upgrade(database: &Path, from: usize, committed: usize) {
    let mut conn = open(database);
    safeguard(&hold(database), database, from, &every())
        .expect("the newer Forge backs up the release");
    for (index, steps) in MIGRATIONS.iter().enumerate().take(committed).skip(from) {
        apply(&mut conn, index + 1, steps, 1).expect("a migration commits");
    }
}

fn open(path: &Path) -> Connection {
    let conn = Connection::open(path).expect("open the database");
    conn.pragma_update(None, "journal_mode", "WAL")
        .expect("enable WAL");
    conn
}

fn remember(conn: &Connection, key: &str) {
    conn.execute(include_str!("backup/remember.sql"), [key])
        .expect("write a setting");
}

fn version(path: &Path) -> usize {
    Connection::open(path)
        .expect("open the database")
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read the schema version")
}

fn keys(path: &Path) -> Vec<String> {
    let conn = Connection::open(path).expect("open the database");
    let mut select = conn
        .prepare(include_str!("backup/keys.sql"))
        .expect("prepare");
    select
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("read keys")
}

#[test]
fn reinstalling_the_previous_forge_restores_its_data_and_sets_newer_data_aside() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let previous = MIGRATIONS.len() - 1;
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, previous, &upgrade()).expect("previous Forge creates its database");
        remember(&conn, "before upgrade");
    }
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade()).expect("newer Forge upgrades");
        remember(&conn, "after upgrade");
    }
    match roll_back(&database, previous, 1, &every()).expect("roll back") {
        Rollback::Restored {
            found,
            restored,
            aside,
        } => {
            assert_eq!((found, restored), (MIGRATIONS.len(), previous));
            assert_eq!(version(&aside), MIGRATIONS.len());
            assert_eq!(keys(&aside), ["after upgrade", "before upgrade"]);
        }
        Rollback::Current => panic!("a newer database was left in place"),
    }
    assert_eq!(version(&database), previous);
    assert_eq!(keys(&database), ["before upgrade"]);
    let mut conn = open(&database);
    migrate_to(&mut conn, previous, &upgrade())
        .expect("previous Forge opens its restored database");
    assert_eq!(
        back_to(&database, previous).expect("second start"),
        Rollback::Current
    );
}

#[test]
fn a_newer_database_without_a_backup_is_refused_and_left_untouched() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade())
            .expect("newer Forge creates its database");
        remember(&conn, "newer");
    }
    let error = back_to(&database, MIGRATIONS.len() - 1).expect_err("no backup");
    assert!(matches!(error, RollbackError::NoBackup { .. }), "{error}");
    assert_eq!(version(&database), MIGRATIONS.len());
    assert_eq!(keys(&database), ["newer"]);
}

#[test]
fn a_newer_database_with_its_log_still_on_disk_is_rolled_back_keeping_the_logged_writes() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let previous = MIGRATIONS.len() - 1;
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, previous, &upgrade()).expect("previous Forge creates its database");
        remember(&conn, "before upgrade");
    }
    let mut crashed = open(&database);
    crashed
        .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .expect("leave the log unchecked on close, as a crash does");
    migrate_to(&mut crashed, MIGRATIONS.len(), &upgrade()).expect("newer Forge upgrades");
    remember(&crashed, "only in the log");
    drop(crashed);
    assert!(
        dir.path().join("forge.sqlite3-wal").exists(),
        "the crashed Forge left its log"
    );

    match back_to(&database, previous).expect("roll back after the crash") {
        Rollback::Restored { aside, .. } => {
            assert_eq!(
                keys(&aside),
                ["before upgrade", "only in the log"],
                "the logged write is kept with the newer data"
            );
        }
        Rollback::Current => panic!("a newer database was left in place"),
    }
    assert_eq!(version(&database), previous);
    assert_eq!(keys(&database), ["before upgrade"]);
}

#[test]
fn an_upgrade_interrupted_after_any_committed_migration_still_goes_back_to_where_it_started() {
    let released = MIGRATIONS.len() - 4;
    for committed in released + 1..MIGRATIONS.len() {
        let dir = tempfile::tempdir().expect("data dir");
        let database = dir.path().join("forge.sqlite3");
        {
            let mut conn = open(&database);
            migrate_to(&mut conn, released, &upgrade()).expect("the release creates its database");
            remember(&conn, "released");
        }
        interrupted_upgrade(&database, released, committed);
        {
            let mut conn = open(&database);
            migrate_to(&mut conn, MIGRATIONS.len(), &upgrade())
                .expect("the newer Forge finishes the upgrade after a restart");
            remember(&conn, "upgraded");
        }

        match back_to(&database, released).expect("the release goes back") {
            Rollback::Restored { restored, .. } => assert_eq!(
                restored, released,
                "stopped after migration {committed}: the release gets its own schema back"
            ),
            Rollback::Current => panic!("stopped after migration {committed}: nothing restored"),
        }
        assert_eq!(version(&database), released);
        assert_eq!(keys(&database), ["released"]);
    }
}

#[test]
fn a_backup_cut_short_is_made_again_instead_of_trusting_an_older_one() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let previous = MIGRATIONS.len() - 1;
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, previous, &upgrade()).expect("previous Forge creates its database");
        remember(&conn, "written before an earlier backup");
    }
    std::fs::copy(&database, retained::backup(&database, previous))
        .expect("keep the backup an earlier, rolled-back upgrade made");
    remember(&open(&database), "written since that backup");
    let cut_short = retained::partial(&retained::backup(&database, previous));
    std::fs::write(&cut_short, b"SQLite format 3\0 the copy stops here")
        .expect("leave the copy an interrupted backup was writing");

    let (logged, _capturing) = test_support::logs::capture();
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade())
            .expect("the next start backs up again and upgrades");
    }

    assert!(
        logged.text().contains(&format!(
            "an earlier backup of schema {previous} was cut short"
        )),
        "{}",
        logged.text()
    );
    assert!(!cut_short.exists(), "the cut-short copy is gone");
    match back_to(&database, previous).expect("the previous Forge goes back") {
        Rollback::Restored { restored, .. } => assert_eq!(restored, previous),
        Rollback::Current => panic!("nothing was restored"),
    }
    assert_eq!(
        keys(&database),
        [
            "written before an earlier backup",
            "written since that backup"
        ]
    );
}

#[test]
fn an_older_release_two_upgrades_back_still_gets_its_database() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let oldest = MIGRATIONS.len() - 2;
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, oldest, &upgrade()).expect("the oldest release creates its database");
        remember(&conn, "oldest");
    }
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, oldest + 1, &upgrade()).expect("the next release upgrades");
        remember(&conn, "next");
    }
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade()).expect("today's Forge upgrades");
        remember(&conn, "today");
    }

    match back_to(&database, oldest).expect("the oldest release goes back") {
        Rollback::Restored {
            restored, aside, ..
        } => {
            assert_eq!(restored, oldest);
            assert_eq!(keys(&aside), ["next", "oldest", "today"]);
        }
        Rollback::Current => panic!("nothing was restored"),
    }
    assert_eq!(keys(&database), ["oldest"]);
}

#[test]
fn a_release_between_two_backups_restores_the_older_one_and_upgrades_it_itself() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let oldest = MIGRATIONS.len() - 3;
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, oldest, &upgrade()).expect("the oldest release creates its database");
        remember(&conn, "oldest");
    }
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade()).expect("today's Forge upgrades");
        remember(&conn, "today");
    }

    match back_to(&database, oldest + 1).expect("a release that never ran here goes back") {
        Rollback::Restored { restored, .. } => assert_eq!(restored, oldest),
        Rollback::Current => panic!("nothing was restored"),
    }
    let mut conn = open(&database);
    migrate_to(&mut conn, oldest + 1, &upgrade()).expect("that release upgrades the older backup");
    assert_eq!(keys(&database), ["oldest"]);
}

#[test]
fn a_rollback_cut_short_after_restoring_is_still_reported_by_the_next_forge() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let previous = MIGRATIONS.len() - 1;
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, previous, &upgrade()).expect("previous Forge creates its database");
    }
    {
        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade()).expect("newer Forge upgrades");
    }

    let Rollback::Restored { aside, .. } = back_to(&database, previous).expect("roll back") else {
        panic!("nothing was restored");
    };

    let notice = retained::pending_notice(&database)
        .expect("read the pending notice")
        .expect("the rollback waits to be reported");
    assert_eq!(
        (notice.found, notice.restored, notice.set_aside),
        (
            u32::try_from(MIGRATIONS.len()).expect("small"),
            u32::try_from(previous).expect("small"),
            aside.display().to_string()
        )
    );
}

fn backing_up(pace: &Progress) -> usize {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let previous = MIGRATIONS.len() - 1;
    let mut conn = open(&database);
    migrate_to(&mut conn, previous, &upgrade()).expect("previous Forge creates its database");
    let settings = conn.transaction().expect("begin writing settings");
    for key in 0..5000 {
        remember(&settings, &format!("setting {key}"));
    }
    settings.commit().expect("commit the settings");
    drop(conn);
    safeguard_with(&hold(&database), &database, previous, refusing, pace)
        .expect("back up before upgrading");
    previous
}

fn counting(every: Duration) -> (Progress, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let beats = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&beats);
    let pace = Progress::every(every).with_heartbeat(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    (pace, beats)
}

#[test]
fn a_long_backup_keeps_telling_the_log_and_systemd_that_forge_is_working() {
    let (only_starts, started) = counting(Duration::MAX);
    backing_up(&only_starts);
    let (every_check, beaten) = counting(Duration::ZERO);

    let (logged, _capturing) = test_support::logs::capture();
    let previous = backing_up(&every_check);

    assert!(
        logged
            .text()
            .contains(&format!("still backing up schema {previous}")),
        "{}",
        logged.text()
    );
    let started = started.load(Ordering::SeqCst);
    assert!(started > 0, "a backup asks for more time when it starts");
    assert!(
        beaten.load(Ordering::SeqCst) > started,
        "the heartbeat also fires while the backup runs, not only when its steps start"
    );
}

fn released(dir: &Path) -> (PathBuf, usize) {
    let database = dir.join("forge.sqlite3");
    let previous = MIGRATIONS.len() - 1;
    let mut conn = open(&database);
    migrate_to(&mut conn, previous, &upgrade()).expect("the previous Forge creates its database");
    remember(&conn, "released");
    (database, previous)
}

fn date_last_write(database: &Path, written: SystemTime) {
    File::options()
        .write(true)
        .open(database)
        .and_then(|file| file.set_modified(written))
        .expect("date the last write");
}

fn beside(database: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(database.parent().expect("the database is in a folder"))
            .expect("list the data folder")
            .map(|entry| {
                entry
                    .expect("read an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with("forge.sqlite3."))
            .collect();
    names.sort();
    names
}

fn is_whole(path: &Path) -> bool {
    Connection::open(path)
        .expect("open the database")
        .pragma_query_value(None, "integrity_check", |row| row.get::<_, String>(0))
        .expect("check the database")
        == "ok"
}

#[test]
fn an_upgrade_killed_at_any_step_of_its_backup_still_goes_back_to_the_last_write() {
    #[derive(Debug, Clone, Copy)]
    enum Killed {
        WhileCopying,
        BeforePublishing,
        BeforeRecordingTheAttempt,
        BeforeMigrating,
    }
    for killed in [
        Killed::WhileCopying,
        Killed::BeforePublishing,
        Killed::BeforeRecordingTheAttempt,
        Killed::BeforeMigrating,
    ] {
        let dir = tempfile::tempdir().expect("data dir");
        let (database, previous) = released(dir.path());
        let backup = retained::backup(&database, previous);
        let partial = retained::partial(&backup);
        match killed {
            Killed::WhileCopying => {
                std::fs::write(&partial, b"SQLite format 3\0 the copy stops here")
                    .expect("leave half a copy");
                std::fs::write(retained::companion(&partial, "-wal"), b"half a log")
                    .expect("leave half a log");
            }
            Killed::BeforePublishing => {
                Still::hold(&database)
                    .expect("hold the database")
                    .copy_to(
                        &partial,
                        refusing,
                        &mut Pulse::start(Step::Backup { version: previous }, &every()),
                    )
                    .expect("copy the database");
            }
            Killed::BeforeRecordingTheAttempt => {
                back_up(&database, previous, clone::clone_file, &every())
                    .expect("back the database up");
            }
            Killed::BeforeMigrating => {
                safeguard(&hold(&database), &database, previous, &every())
                    .expect("back the database up");
            }
        }
        remember(&open(&database), "written by the previous Forge since");
        let expected = keys(&database);

        let mut conn = open(&database);
        migrate_to(&mut conn, MIGRATIONS.len(), &upgrade())
            .unwrap_or_else(|error| panic!("{killed:?}: the next start upgrades: {error}"));
        remember(&conn, "upgraded");
        drop(conn);

        assert_eq!(
            beside(&database),
            [format!("forge.sqlite3.schema-{previous}")],
            "{killed:?}: only the backup is left"
        );
        assert!(matches!(
            back_to(&database, previous).expect("go back"),
            Rollback::Restored { .. }
        ));
        assert_eq!(keys(&database), expected, "{killed:?}");
        assert_eq!(version(&database), previous, "{killed:?}");
        assert!(is_whole(&database), "{killed:?}");
    }
}

#[test]
fn a_crashed_forges_log_is_in_its_backup_whether_or_not_the_disk_clones() {
    let copies: [CloneFile; 2] = [clone::clone_file, refusing];
    for copy in copies {
        let dir = tempfile::tempdir().expect("data dir");
        let (database, previous) = released(dir.path());
        let crashed = open(&database);
        crashed
            .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .expect("leave the log on close, as a crash does");
        remember(&crashed, "only in the log");
        let _reading = {
            let reading = Connection::open(&database).expect("another program opens the database");
            reading
                .execute_batch(include_str!("../../src/sql/backup/hold_snapshot.sql"))
                .expect("another program starts reading");
            reading
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .expect("another program reads");
            reading
        };
        drop(crashed);

        let backup = back_up(&database, previous, copy, &every()).expect("back the database up");

        assert_eq!(
            beside(&database),
            [format!("forge.sqlite3.schema-{previous}")],
            "the backup is one file"
        );
        assert_eq!(keys(&backup), ["only in the log", "released"]);
        assert_eq!(
            beside(&database),
            [format!("forge.sqlite3.schema-{previous}")],
            "opening the backup leaves nothing beside it"
        );
        assert!(is_whole(&backup), "the backup is damaged");
    }
}

#[test]
fn a_fresh_backup_of_a_database_untouched_for_months_is_not_taken_for_an_old_one() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    open(&database)
        .pragma_update(None, "journal_mode", "DELETE")
        .expect("leave the database as a rollback restores it");
    let now = SystemTime::now();
    date_last_write(&database, now - Duration::from_hours(90 * 24));

    let backup = back_up(&database, previous, clone::clone_file, &every()).expect("back it up");
    retained::prune(&database, now).expect("remove old backups");

    assert_eq!(keys(&backup), ["released"]);
}

#[test]
fn a_database_rolled_back_after_the_version_check_still_needs_a_backup_to_upgrade() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    let target = MIGRATIONS.len();
    migrate_to(&mut open(&database), target, &upgrade()).expect("upgrade to the current schema");
    let crate::schema::Preparation::Ready(current) =
        crate::schema::preparation(&database, target).expect("check the current schema")
    else {
        panic!("current database unexpectedly needs an upgrade");
    };
    back_to(&database, previous).expect("another Forge restores the previous release");
    let refused = crate::schema::upgrade(&mut open(&database), &current, &upgrade())
        .expect_err("an earlier version check cannot authorize an upgrade");
    assert!(
        matches!(refused,crate::schema::SchemaError::Unsafeguarded{found,expected} if found==previous && expected==target),
        "{refused:?}"
    );
    assert_eq!(version(&database), previous);
    assert_eq!(keys(&database), ["released"]);
}

#[test]
fn a_database_another_forge_filled_after_it_was_found_empty_is_not_migrated_without_a_backup() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let empty = crate::schema::begin_empty(&database).expect("find the database empty");
    let (database, previous) = released(dir.path());

    let refused = crate::schema::upgrade(&mut open(&database), &empty, &upgrade())
        .expect_err("the stored data has no backup");

    assert!(
        matches!(
            refused,
            crate::schema::SchemaError::Unsafeguarded { found, expected: 0 } if found == previous
        ),
        "{refused:?}"
    );
    assert_eq!(version(&database), previous);
    assert_eq!(keys(&database), ["released"]);
}

#[test]
fn going_back_after_a_killed_backup_gives_the_space_of_its_half_copy_back() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    let partial = retained::partial(&retained::backup(&database, previous));
    for half in [partial.clone(), retained::companion(&partial, "-wal")] {
        std::fs::write(half, b"half a copy").expect("leave what a killed Forge was writing");
    }

    assert_eq!(
        back_to(&database, previous).expect("the previous Forge goes back"),
        Rollback::Current
    );

    assert_eq!(beside(&database), Vec::<String>::new());
    assert_eq!(keys(&database), ["released"]);
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
#[test]
fn only_a_disk_that_refuses_to_clone_is_copied_and_a_failing_one_is_reported() {
    use rustix::io::Errno;
    for refusal in [
        Errno::NOTSUP,
        Errno::OPNOTSUPP,
        Errno::NOSYS,
        Errno::NOTTY,
        Errno::XDEV,
        Errno::INVAL,
        Errno::AGAIN,
    ] {
        assert!(
            matches!(clone::outcome(Err(refusal)), Ok(Cloning::Refused(_))),
            "{refusal:?}"
        );
    }
    for failure in [Errno::IO, Errno::NOSPC, Errno::DQUOT, Errno::ROFS] {
        let reported = clone::outcome(Err(failure)).expect_err("the disk fails");
        assert_eq!(reported.raw_os_error(), Some(failure.raw_os_error()));
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
#[test]
fn a_disk_that_puts_a_clone_off_until_its_blocks_are_synced_gets_a_full_copy() {
    fn unsynced(_source: &File, _target: &Path) -> std::io::Result<Cloning> {
        clone::outcome(Err(rustix::io::Errno::AGAIN))
    }
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());

    let backup = back_up(&database, previous, unsynced, &every()).expect("back the database up");

    assert_eq!(keys(&backup), ["released"]);
    assert!(is_whole(&backup), "the backup is damaged");
}

#[test]
fn a_backup_that_fails_halfway_gives_its_space_back_and_says_why_it_failed() {
    fn filling_the_disk_with_the_log(_source: &File, target: &Path) -> std::io::Result<Cloning> {
        if target.extension().is_some_and(|name| name == "partial-wal") {
            std::fs::write(target, b"half a log")?;
            return Err(std::io::Error::from(std::io::ErrorKind::StorageFull));
        }
        Ok(Cloning::Refused(std::io::Error::from(
            std::io::ErrorKind::Unsupported,
        )))
    }
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    let running = open(&database);
    remember(&running, "only in the log");

    let failed = back_up(&database, previous, filling_the_disk_with_the_log, &every())
        .expect_err("the disk is full");

    assert!(
        matches!(&failed, BackupError::Copy { source, .. } if matches!(
            &**source,
            CopyError::Clone { source, .. } if source.kind() == std::io::ErrorKind::StorageFull
        )),
        "{failed:?}"
    );
    assert_eq!(beside(&database), Vec::<String>::new());
}

#[test]
fn a_backup_does_not_inherit_the_images_of_the_one_it_replaces() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    let backup = back_up(&database, previous, refusing, &every()).expect("an earlier upgrade");
    std::fs::write(retained::companion(&backup, ".blobs"), "").expect("list its images");
    assert!(matches!(
        retained::kept_images(&database).expect("read the kept images"),
        KeptImages::Listed(_)
    ));

    back_up(&database, previous, refusing, &every()).expect("a later upgrade");

    assert_eq!(
        retained::kept_images(&database).expect("read the kept images"),
        KeptImages::Unlisted(vec![backup])
    );
}

struct Writing {
    stop: std::sync::Arc<AtomicBool>,
    thread: std::thread::JoinHandle<usize>,
}

fn keep_writing(database: &Path) -> Writing {
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stopping = std::sync::Arc::clone(&stop);
    let conn = open(database);
    conn.busy_timeout(Duration::from_secs(30))
        .expect("wait for other writers");
    conn.pragma_update(None, "wal_autocheckpoint", 1)
        .expect("checkpoint after every commit");
    let (started, writing) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let mut written = 0;
        while !stopping.load(Ordering::Acquire) {
            remember(&conn, &format!("busy {written:06}"));
            written += 1;
            if written == 10 {
                started.send(()).expect("the test waits for the writer");
            }
        }
        written
    });
    writing
        .recv_timeout(test_support::wait::LIVENESS)
        .expect("the writer runs");
    Writing { stop, thread }
}

impl Writing {
    fn stop(self) -> usize {
        self.stop.store(true, Ordering::Release);
        self.thread.join().expect("the writer never fails")
    }
}

fn filled(database: &Path) {
    let mut conn = open(database);
    let settings = conn.transaction().expect("begin writing settings");
    for key in 0..20_000 {
        remember(&settings, &format!("setting {key:06}"));
    }
    settings.commit().expect("commit the settings");
}

#[test]
fn a_copy_made_beside_a_writer_that_never_pauses_leaves_only_the_log_to_copy_after_the_stop() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    filled(&database);
    let writing = keep_writing(&database);

    let CopiedAhead::Held(held) = copy_ahead_with(&database, previous, refusing, &every())
        .expect("copy the database while Forge writes")
    else {
        panic!("a disk that can't clone needs the copy");
    };
    let written = writing.stop();
    assert_eq!(
        copied_in_full(),
        ["forge.sqlite3.copied-ahead.partial"],
        "the running Forge's database is copied once"
    );

    let backup = back_up(&database, previous, refusing, &every()).expect("finish the backup");
    drop(held);

    assert_eq!(
        copied_in_full(),
        [format!("forge.sqlite3.schema-{previous}.partial-wal")],
        "only the log is copied while no Forge serves"
    );
    assert_eq!(keys(&backup), keys(&database));
    assert_eq!(keys(&backup).len(), 20_001 + written);
    assert!(is_whole(&backup), "the backup is damaged");
    assert_eq!(
        beside(&database),
        [format!("forge.sqlite3.schema-{previous}")]
    );
}

#[test]
fn nothing_reaches_the_database_file_while_its_checkpoints_are_held() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, _) = released(dir.path());
    let held = hold_checkpoints_pausing(&database, |delay| panic!("nothing else uses it: {delay}"))
        .expect("hold the checkpoints");
    let frozen = std::fs::read(&database).expect("read the database");
    let forge = open(&database);

    for commit in 0..50 {
        remember(&forge, &format!("commit {commit}"));
        forge
            .query_row(include_str!("../../src/sql/wal/checkpoint.sql"), [], |_| {
                Ok(())
            })
            .expect("try to checkpoint");
    }
    drop(forge);

    assert!(
        std::fs::read(&database).expect("read the database") == frozen,
        "a checkpoint changed the file under the copy"
    );
    drop(held);
}

fn try_to_write(forge: &Connection, key: &str) -> rusqlite::Result<usize> {
    forge.execute(include_str!("backup/remember.sql"), [key])
}

struct RunningCheckpoint {
    finish: std::sync::mpsc::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

struct WaitingForWriters {
    holds_the_checkpoint: std::sync::mpsc::Sender<()>,
    finish: std::sync::mpsc::Receiver<()>,
}

thread_local! {
    static WAITING: RefCell<Option<WaitingForWriters>> = const { RefCell::new(None) };
}

fn checkpoint_until_told_to_finish(database: &Path) -> RunningCheckpoint {
    fn waits_for_writers(_tries: i32) -> bool {
        WAITING.with_borrow(|waiting| {
            let waiting = waiting.as_ref().expect("only the checkpoint waits here");
            waiting
                .holds_the_checkpoint
                .send(())
                .expect("the test waits for the checkpoint");
            waiting
                .finish
                .recv_timeout(test_support::wait::LIVENESS)
                .expect("the test lets the checkpoint finish");
        });
        false
    }
    let mut writing = open(database);
    let writing = writing
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .expect("hold the writers");
    let mut conn = open(database);
    let (holds_the_checkpoint, held) = std::sync::mpsc::channel();
    let (finish, finishing) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        WAITING.set(Some(WaitingForWriters {
            holds_the_checkpoint,
            finish: finishing,
        }));
        conn.busy_handler(Some(waits_for_writers))
            .expect("wait for the writers");
        conn.query_row(
            include_str!("../../src/sql/backup/checkpoint.sql"),
            [],
            |_| Ok(()),
        )
        .expect("run a checkpoint");
    });
    held.recv_timeout(test_support::wait::LIVENESS)
        .expect("the checkpoint runs");
    writing.rollback().expect("let the writers go on");
    RunningCheckpoint { finish, thread }
}

impl RunningCheckpoint {
    fn finish(self) {
        self.finish.send(()).expect("the checkpoint still runs");
        self.thread.join().expect("the checkpoint ends");
    }
}

#[test]
fn writers_wait_while_a_checkpoint_ends_so_the_next_commit_cannot_start_another() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, _) = released(dir.path());
    let forge = open(&database);
    forge
        .busy_timeout(Duration::ZERO)
        .expect("never wait for the writers");
    remember(&forge, "only in the log");
    let mut running = Some(checkpoint_until_told_to_finish(&database));
    let mut delays = Vec::new();

    let held = hold_checkpoints_pausing(&database, |delay| {
        delays.push(delay);
        assert!(
            try_to_write(&forge, "a commit that starts another checkpoint").is_err(),
            "a commit got in before the checkpoint ended"
        );
        running
            .take()
            .expect("the checkpoint is waited for once")
            .finish();
    })
    .expect("hold the checkpoints");

    assert_eq!(delays, [Delay::AnotherCheckpoint]);
    remember(&forge, "written once the checkpoints are held");
    drop(held);
}

#[test]
fn writers_go_on_while_a_long_reader_keeps_the_log_from_settling() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, _) = released(dir.path());
    let forge = open(&database);
    forge
        .busy_timeout(Duration::ZERO)
        .expect("never wait for the writers");
    let mut long = Some({
        let reading = open(&database);
        reading
            .execute_batch(include_str!("../../src/sql/backup/hold_snapshot.sql"))
            .and_then(|()| {
                reading.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            })
            .expect("start a long read");
        reading
    });
    remember(&forge, "written during the long read");
    let mut delays = Vec::new();

    let held = hold_checkpoints_pausing(&database, |delay| {
        delays.push(delay);
        remember(&forge, &format!("written in round {}", delays.len()));
        if delays.len() == 3 {
            drop(long.take());
        }
    })
    .expect("hold the checkpoints");

    assert_eq!(delays, [Delay::LongReader; 3]);
    drop(held);
}

#[test]
fn only_bad_timing_lets_an_upgrade_go_on_without_the_copy_made_ahead() {
    let database = PathBuf::from("forge.sqlite3");
    let hold = |code| CopyAheadError::Hold {
        database: database.clone(),
        source: Box::new(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        )),
    };
    let write = |kind| CopyAheadError::Copy {
        database: database.clone(),
        source: Box::new(CopyError::Write {
            path: database.clone(),
            target: PathBuf::from("forge.sqlite3.copied-ahead.partial"),
            source: std::io::Error::from(kind),
        }),
    };
    for unlucky in [
        CopyAheadError::Unsettled {
            database: database.clone(),
            waited: Duration::from_secs(20),
            delay: Delay::LongReader,
        },
        CopyAheadError::Changed {
            database: database.clone(),
        },
        CopyAheadError::TooRecent {
            database: database.clone(),
        },
        hold(rusqlite::ffi::SQLITE_BUSY),
        write(std::io::ErrorKind::NotFound),
    ] {
        assert!(unlucky.is_bad_timing(), "{unlucky:?}");
    }
    for failing in [
        hold(rusqlite::ffi::SQLITE_IOERR),
        hold(rusqlite::ffi::SQLITE_CORRUPT),
        write(std::io::ErrorKind::StorageFull),
        CopyAheadError::Copy {
            database: database.clone(),
            source: Box::new(CopyError::Read {
                path: database.clone(),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            }),
        },
    ] {
        assert!(!failing.is_bad_timing(), "{failing:?}");
    }
}

#[test]
fn a_copy_made_ahead_is_not_trusted_once_the_database_file_changed() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    date_last_write(&database, SystemTime::now() - Duration::from_mins(1));
    let CopiedAhead::Held(held) = copy_ahead_with(&database, previous, refusing, &every())
        .expect("copy the database while Forge runs")
    else {
        panic!("a disk that can't clone needs the copy");
    };
    let kept: Vec<(PathBuf, Vec<u8>)> = [
        "forge.sqlite3.copied-ahead",
        "forge.sqlite3.copied-ahead.json",
    ]
    .into_iter()
    .map(|name| dir.path().join(name))
    .map(|path| {
        let bytes = std::fs::read(&path).expect("read what the copy left");
        (path, bytes)
    })
    .collect();
    drop(held);
    for (path, bytes) in kept {
        std::fs::write(path, bytes).expect("an installer killed meanwhile leaves its copy");
    }
    remember(&open(&database), "written after the installer was killed");
    copied_in_full();

    let backup = back_up(&database, previous, refusing, &every()).expect("back the database up");

    assert_eq!(
        copied_in_full(),
        [format!("forge.sqlite3.schema-{previous}.partial")],
        "the whole database is copied again"
    );
    assert_eq!(
        keys(&backup),
        ["released", "written after the installer was killed"]
    );
    assert_eq!(
        beside(&database),
        [format!("forge.sqlite3.schema-{previous}")]
    );
}

#[test]
fn a_disk_that_clones_backs_up_without_copying_and_needs_no_copy_ahead() {
    let dir = tempfile::tempdir().expect("data dir");
    let (database, previous) = released(dir.path());
    let probe = dir.path().join("probe");
    let main = File::open(&database).expect("open the database");
    if matches!(
        clone::clone_file(&main, &probe).expect("ask the disk for a clone"),
        Cloning::Refused(_)
    ) {
        test_support::skipped(format_args!("this disk can't clone files"));
        return;
    }
    drop(main);

    assert!(matches!(
        copy_ahead(&database, previous, &every()).expect("prepare the upgrade"),
        CopiedAhead::Unneeded
    ));
    assert_eq!(beside(&database), Vec::<String>::new());
    let still = Still::hold(&database).expect("hold the database");
    let method = still
        .copy_to(
            &retained::partial(&retained::backup(&database, previous)),
            clone::clone_file,
            &mut Pulse::start(Step::Backup { version: previous }, &every()),
        )
        .expect("copy the database");
    assert_eq!(method, CopyMethod::Clone);
}
