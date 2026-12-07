use super::{fs, migrate};

#[test]
fn legacy_config_is_imported_once_and_can_then_be_deleted() {
    let home = tempfile::tempdir().expect("home");
    let old = home.path().join("data/config.json");
    let new = home.path().join("config/config.json");
    fs::create_dir(old.parent().expect("old root")).expect("create old root");
    fs::write(&old, b"legacy").expect("create old config");

    migrate(&old, &new).expect("migrate");
    assert_eq!(fs::read(&new).expect("migrated config"), b"legacy");
    fs::write(&new, b"edited").expect("edit canonical config");
    migrate(&old, &new).expect("retry migration");
    assert_eq!(fs::read(&new).expect("edited config"), b"edited");
    fs::remove_file(&new).expect("delete canonical config");
    migrate(&old, &new).expect("retry after deleting the config");
    assert!(!new.exists(), "the settings reset must survive restart");
    assert_eq!(fs::read(&old).expect("rollback copy"), b"legacy");
}

#[test]
fn a_partial_log_migration_keeps_new_files_and_recovers_missing_ones() {
    let home = tempfile::tempdir().expect("home");
    let old = home.path().join("data/logs");
    let new = home.path().join("state/logs");
    fs::create_dir_all(&old).expect("legacy log folder");
    fs::create_dir_all(&new).expect("new log folder");
    fs::write(old.join("editor.log"), b"old log").expect("legacy log");
    fs::write(old.join("editor.log.1"), b"archived log").expect("legacy archive");
    fs::write(new.join("editor.log"), b"new log").expect("new log");

    migrate(&old, &new).expect("complete migration");
    assert_eq!(fs::read(new.join("editor.log")).expect("log"), b"new log");
    assert_eq!(
        fs::read(new.join("editor.log.1")).expect("archive"),
        b"archived log"
    );
}

#[cfg(unix)]
#[test]
fn a_relative_link_to_user_managed_settings_survives_the_move() {
    let home = tempfile::tempdir().expect("home");
    let old = home.path().join("data/settings.json");
    let new = home.path().join("config/artisan/settings.json");
    let dotfile = home.path().join("dotfile.json");
    fs::create_dir(old.parent().expect("legacy directory")).expect("create legacy directory");
    fs::write(&dotfile, b"user settings").expect("write settings");
    std::os::unix::fs::symlink("../dotfile.json", &old).expect("link the legacy settings");

    migrate(&old, &new).expect("migrate settings link");
    fs::write(&dotfile, b"revised settings").expect("change user-managed settings");
    assert_eq!(
        fs::read(&new).expect("linked settings"),
        b"revised settings"
    );
}
