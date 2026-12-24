use super::images::{Reached, Scan};
use super::*;
use std::collections::HashSet;

const DAY: Duration = Duration::from_hours(24);

fn kept(path: &Path, written: SystemTime) {
    std::fs::write(path, "kept").expect("write a kept database");
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("open the kept database")
        .set_modified(written)
        .expect("date the kept database");
}

fn names(database: &Path) -> Vec<String> {
    list(database)
        .expect("list the kept databases")
        .into_iter()
        .map(|retained| {
            retained
                .path
                .file_name()
                .expect("a kept database has a name")
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[test]
fn the_two_newest_backups_stay_until_they_are_a_month_old() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let now = SystemTime::now();
    kept(&backup(&database, 24), now - DAY);
    kept(&backup(&database, 26), now - 2 * DAY);
    kept(&backup(&database, 29), now - DAY);

    prune(&database, now).expect("prune");
    assert_eq!(
        names(&database),
        ["forge.sqlite3.schema-26", "forge.sqlite3.schema-29"]
    );

    prune(&database, now + 29 * DAY).expect("prune a month later");
    assert_eq!(names(&database), ["forge.sqlite3.schema-29"]);

    prune(&database, now + 31 * DAY).expect("prune after a month");
    assert_eq!(names(&database), Vec::<String>::new());
}

#[test]
fn only_the_two_latest_set_aside_databases_are_kept() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let now = SystemTime::now();
    kept(&aside(&database, 31, 0), now - 90 * DAY);
    kept(&aside(&database, 30, 0), now - 3 * DAY);
    kept(&aside(&database, 31, 1), now - DAY);

    prune(&database, now).expect("prune");
    assert_eq!(
        names(&database),
        [
            "forge.sqlite3.rolled-back-from-30-0",
            "forge.sqlite3.rolled-back-from-31-1"
        ]
    );
}

fn listed(images: &[&String]) -> KeptImages {
    KeptImages::Listed(images.iter().map(|hash| (*hash).clone()).collect())
}

#[test]
fn images_stay_pinned_only_while_the_database_that_uses_them_is_kept() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let hash = "ab".repeat(32);
    let kept_backup = backup(&database, 26);
    std::fs::write(&kept_backup, "kept").expect("write a backup");
    std::fs::write(companion(&kept_backup, ".blobs"), format!("{hash}\n"))
        .expect("write its images");
    std::fs::write(
        companion(&backup(&database, 20), ".blobs"),
        format!("{}\n", "cd".repeat(32)),
    )
    .expect("leave the images of a removed backup");

    assert_eq!(
        kept_images(&database).expect("read the kept images"),
        listed(&[&hash])
    );
    discard(&kept_backup).expect("discard the backup");
    assert_eq!(
        kept_images(&database).expect("read the kept images"),
        listed(&[])
    );
}

#[test]
fn a_kept_database_whose_images_are_not_listed_yet_withholds_every_other_list() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let hash = "ab".repeat(32);
    let known = backup(&database, 26);
    std::fs::write(&known, "kept").expect("write a backup");
    std::fs::write(companion(&known, ".blobs"), format!("{hash}\n")).expect("write its images");
    let new = aside(&database, 27, 0);
    std::fs::write(&new, "kept").expect("write a set-aside database");

    assert_eq!(
        kept_images(&database).expect("read the kept images"),
        KeptImages::Unlisted(vec![new.clone()])
    );
    std::fs::write(
        companion(&new, ".blobs-unreadable"),
        r#"{"fault":"damaged","reason":"file is not a database"}"#,
    )
    .expect("find it damaged");
    assert_eq!(
        kept_images(&database).expect("read the kept images"),
        listed(&[&hash])
    );
    assert_eq!(
        unreadable(&database).expect("name the damaged databases"),
        [UnreadableKept {
            path: new,
            fault: KeptFault::Damaged,
            reason: "file is not a database".to_owned()
        }]
    );
}

#[test]
fn a_damaged_list_of_images_is_made_again_instead_of_stopping_every_collection() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let listed_badly = backup(&database, 26);
    let judged_badly = backup(&database, 27);
    for (kept, about, damage) in [
        (&listed_badly, ".blobs", "abab\u{0}\u{0}"),
        (&judged_badly, ".blobs-unreadable", "{\"fault\":"),
    ] {
        std::fs::write(kept, "kept").expect("write a backup");
        std::fs::write(companion(kept, about), damage).expect("damage what is known about it");
    }

    assert_eq!(
        kept_images(&database).expect("read the kept images"),
        KeptImages::Unlisted(vec![listed_badly, judged_badly])
    );
}

#[test]
fn every_image_is_listed_across_many_rows_gaps_and_tables_without_row_ids() {
    let dir = tempfile::tempdir().expect("data dir");
    let kept = dir.path().join("kept.sqlite3");
    let conn = rusqlite::Connection::open(&kept).expect("create a kept database");
    conn.execute_batch(include_str!("many_bodies.sql"))
        .expect("fill the kept database");
    drop(conn);

    let mut scan = Scan::open(&kept).expect("open the kept database");
    let mut steps = 0;
    while scan.step().expect("scan a range") == Reached::More {
        steps += 1;
    }

    let expected: HashSet<String> = (1..=5000)
        .map(|image| format!("{image:064x}"))
        .chain([format!("{:064x}", 0xfeed)])
        .collect();
    assert_eq!(
        scan.images().iter().cloned().collect::<HashSet<_>>(),
        expected
    );
    assert!(steps > 5, "the rows were read in {steps} steps");
}

#[test]
fn a_cut_short_copy_beside_kept_databases_is_removed() {
    let dir = tempfile::tempdir().expect("data dir");
    let database = dir.path().join("forge.sqlite3");
    let now = SystemTime::now();
    kept(&backup(&database, 26), now);
    let partial = partial(&aside(&database, 27, 0));
    for cut_short in [partial.clone(), companion(&partial, "-wal")] {
        std::fs::write(cut_short, "half").expect("leave a cut-short copy");
    }

    prune(&database, now).expect("prune");

    let left: Vec<_> = std::fs::read_dir(dir.path())
        .expect("list the folder")
        .map(|entry| entry.expect("read an entry").path())
        .collect();
    assert_eq!(left, [backup(&database, 26)]);
}
