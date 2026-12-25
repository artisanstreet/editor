use super::{LocalFileError, device_path, open};
use std::{io::Read as _, path::Path};

#[test]
fn files_outside_the_drives_of_this_computer_are_refused_before_opening() {
    for path in [
        r"\\localhost\c$\Windows\win.ini",
        r"\\?\UNC\localhost\c$\Windows\win.ini",
        r"\\.\pipe\something",
        r"\\?\GLOBALROOT\Device\Mup\localhost\c$\Windows\win.ini",
        r"\\?\GLOBALROOT\Device\HarddiskVolume3\folder\..\file",
        r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1\file",
        r"\\?\GLOBALROOT\Device\HarddiskVolume3\file:stream",
        r"C:\folder\..\file",
        r"folder\file",
    ] {
        assert!(
            matches!(
                device_path(Path::new(path)),
                Err(LocalFileError::Elsewhere { .. })
            ),
            "{path} is refused"
        );
    }
}

#[test]
fn a_folder_swapped_for_a_link_is_not_followed() {
    let folder = tempfile::tempdir().expect("a folder can be made");
    let folder = std::fs::canonicalize(folder.path()).expect("the folder exists");
    let real = folder.join("real");
    std::fs::create_dir(&real).expect("a folder can be made");
    std::fs::write(real.join("release.json"), "signed").expect("a file can be written");
    let mut text = String::new();
    open(&real.join("release.json"))
        .expect("a local file opens")
        .read_to_string(&mut text)
        .expect("a local file is readable");
    assert_eq!(text, "signed", "the file itself is read");
    let link = folder.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/j"])
        .arg(link.to_string_lossy().trim_start_matches(r"\\?\"))
        .arg(real.to_string_lossy().trim_start_matches(r"\\?\"))
        .output()
        .expect("Windows makes junctions");
    assert!(made.status.success(), "the junction exists");
    assert!(
        matches!(
            open(&link.join("release.json")),
            Err(LocalFileError::Open { .. })
        ),
        "a junction on the way is refused"
    );
}
