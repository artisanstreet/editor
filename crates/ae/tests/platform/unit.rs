use super::*;

#[test]
fn ae_counts_as_on_the_windows_path_however_the_entry_is_cased_or_ended() {
    let dir = Path::new(r"C:\Users\A\AppData\Local\Artisan Street\ae");
    for path in [
        r"C:\Windows;C:\Users\A\AppData\Local\Artisan Street\ae",
        r"c:\users\a\appdata\local\artisan street\AE\;C:\Windows",
        r" C:\Users\A\AppData\Local\Artisan Street\ae ",
    ] {
        assert!(windows_path_lists(path, dir), "{path}");
    }
    for path in [
        r"C:\Windows",
        r"C:\Users\A\AppData\Local\Artisan Street\ae\bin",
        "",
    ] {
        assert!(!windows_path_lists(path, dir), "{path}");
    }
}

#[cfg(unix)]
#[test]
fn a_background_update_refreshes_only_the_managed_mac_launcher() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Contents");
    let launcher = contents.join("MacOS/artisan-editor");
    let editor = root.path().join("installed");
    let info = contents.join("Info.plist");
    let refresh = || refresh_linked_bundle(&launcher, &editor, &contents, "new version").unwrap();
    refresh();
    assert!(!contents.exists());
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::fs::write(&info, "independent copy").unwrap();
    std::fs::write(&launcher, "other executable").unwrap();
    refresh();
    assert_eq!(
        std::fs::read_to_string(&launcher).unwrap(),
        "other executable"
    );
    std::fs::remove_file(&launcher).unwrap();
    std::os::unix::fs::symlink(root.path().join("other"), &launcher).unwrap();
    refresh();
    assert_eq!(std::fs::read_to_string(&info).unwrap(), "independent copy");
    std::fs::remove_file(&launcher).unwrap();
    std::os::unix::fs::symlink(&editor, &launcher).unwrap();
    refresh();
    assert_eq!(std::fs::read_link(&launcher).unwrap(), editor);
    assert_eq!(std::fs::read_to_string(&info).unwrap(), "new version");
}
