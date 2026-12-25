use super::{Program, TaskError, digests, staged};
use std::path::{Path, PathBuf};

fn archive(folder: &Path, files: &[(&str, &str)]) -> Program {
    let path = folder.join("desktop.tar");
    let mut tar = tar::Builder::new(std::fs::File::create(&path).unwrap());
    for (name, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, text.as_bytes()).unwrap();
    }
    tar.finish().unwrap();
    Program::read(&path).unwrap()
}

fn forge(folder: &Path) -> Program {
    let path = folder.join("forge-program");
    std::fs::write(&path, "forge").unwrap();
    Program::read(&path).unwrap()
}

#[test]
fn everything_handed_to_the_service_is_listed_with_its_hash() {
    let source = tempfile::tempdir().unwrap();
    let place = tempfile::tempdir().unwrap();
    let archive = archive(
        source.path(),
        &[
            ("artisan-desktop-service", "service"),
            ("App.app/Contents/MacOS/helper", "helper"),
        ],
    );
    let files = staged(&archive, &forge(source.path()), place.path()).unwrap();
    let digests = digests(&files).unwrap();
    let names: Vec<_> = digests.keys().cloned().collect();
    assert_eq!(
        names,
        [
            PathBuf::from("App.app/Contents/MacOS/helper"),
            PathBuf::from("artisan-desktop-service"),
            PathBuf::from(artisan_paths::App::Forge.binary_name()),
        ]
    );
    assert_eq!(
        digests[Path::new("artisan-desktop-service")],
        super::digest(&files.join("artisan-desktop-service")).unwrap()
    );
}

#[test]
fn files_changed_after_approval_are_refused() {
    let source = tempfile::tempdir().unwrap();
    let place = tempfile::tempdir().unwrap();
    let archive = archive(source.path(), &[("artisan-desktop-service", "service")]);
    let forge = forge(source.path());
    std::fs::write(source.path().join("forge-program"), "another").unwrap();
    assert!(matches!(
        staged(&archive, &forge, place.path()),
        Err(TaskError::Changed { path }) if path == source.path().join("forge-program")
    ));
    std::fs::write(source.path().join("desktop.tar"), "another").unwrap();
    let place = tempfile::tempdir().unwrap();
    assert!(matches!(
        staged(&archive, &forge, place.path()),
        Err(TaskError::Changed { path }) if path == source.path().join("desktop.tar")
    ));
}

#[cfg(unix)]
#[test]
fn a_link_inside_the_archive_is_refused() {
    let files = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/etc/passwd", files.path().join("artisan-desktop-helper")).unwrap();
    assert!(matches!(
        digests(files.path()),
        Err(TaskError::Unexpected { .. })
    ));
}
