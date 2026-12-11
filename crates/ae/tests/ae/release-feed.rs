use super::*;

#[test]
fn installing_a_remote_feed_keeps_it_for_later_updates() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("release");
    let key = SigningKey::from_bytes(&[7; 32]);
    let (feed, server) = serve(directory.clone());
    publish(&directory, &key, "1.0.0");
    let mut command = ae();
    isolate(&mut command, home.path());
    let output = command
        .args([
            "install", "--forge", "none", "--editor", "none", "--yes", "--from", &feed,
        ])
        .env(
            "ARTISAN_RELEASE_PUBLIC_KEY_HEX",
            hex(&key.verifying_key().to_bytes()),
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let app = App::Ae.dir_under(&artisan_install(home.path()));
    assert_eq!(
        std::fs::read_to_string(app.join("release-feed"))
            .unwrap()
            .trim(),
        feed
    );
    let updated = publish(&directory, &key, "1.1.0");
    let mut command = ae();
    isolate(&mut command, home.path());
    let output = command
        .args(["update", "--yes"])
        .env(
            "ARTISAN_RELEASE_PUBLIC_KEY_HEX",
            hex(&key.verifying_key().to_bytes()),
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        std::fs::read(app.join("ae")).unwrap() == updated,
        "the update installed the newer release's ae"
    );
    assert_eq!(
        std::fs::read_to_string(app.join("version")).unwrap().trim(),
        env!("CARGO_PKG_VERSION"),
        "the recorded version is the installer's own"
    );
    drop(server);
}

#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
fn run_ae(home: &Path, key: &SigningKey, args: &[&str]) -> Output {
    let mut command = ae();
    isolate(&mut command, home);
    command
        .args(args)
        .env(
            "ARTISAN_RELEASE_PUBLIC_KEY_HEX",
            hex(&key.verifying_key().to_bytes()),
        )
        .output()
        .unwrap()
}

#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
fn plant_their_ae(home: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let theirs = home.join("home/.local/bin/ae");
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    if theirs.symlink_metadata().is_ok() {
        std::fs::remove_file(&theirs).unwrap();
    }
    std::fs::write(&theirs, "#!/bin/sh\necho my own ae\n").unwrap();
    std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o755)).unwrap();
    theirs
}

#[test]
fn agreeing_to_replace_an_ae_that_isnt_artisans_carries_through_to_the_releases_installer() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("release");
    let key = SigningKey::from_bytes(&[7; 32]);
    let (feed, server) = serve(directory.clone());
    let ours = App::Ae.dir_under(&artisan_install(home.path())).join("ae");
    publish(&directory, &key, "1.0.0");
    let theirs = plant_their_ae(home.path());

    let installed = run_ae(
        home.path(),
        &key,
        &[
            "install", "--forge", "none", "--editor", "none", "--yes", "--from", &feed,
        ],
    );

    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    assert_eq!(std::fs::read_link(&theirs).unwrap(), ours);

    plant_their_ae(home.path());
    publish(&directory, &key, "1.1.0");

    let updated = run_ae(home.path(), &key, &["update", "--yes"]);

    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    assert_eq!(std::fs::read_link(&theirs).unwrap(), ours);
    drop(server);
}

#[cfg(target_os = "macos")]
#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
fn publish_with_mac_editor(dir: &Path, key: &SigningKey, editor: &[u8]) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir).unwrap();
    let carrier = b"#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = --bundled-editor ]; then cp \"$2\" \"$ARTISAN_TEST_EDITOR\"; fi\n  shift\ndone\n";
    std::fs::write(dir.join("ae-macos"), carrier).unwrap();
    std::fs::set_permissions(dir.join("ae-macos"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (path, bytes) in [
        ("Artisan Editor.app/Contents/Info.plist", &b"<plist/>"[..]),
        ("Artisan Editor.app/Contents/MacOS/artisan-editor", editor),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        app.append_data(&mut header, path, bytes).unwrap();
    }
    let app = app.into_inner().unwrap().finish().unwrap();
    std::fs::write(dir.join("Artisan-Editor-macos.tar.gz"), &app).unwrap();
    let manifest = serde_json::json!({
        "version": "1.0.0",
        "artifacts": [
            {"app": "ae", "os": "macos", "arch": std::env::consts::ARCH, "file": "ae-macos", "sha256": hex(&Sha256::digest(carrier))},
            {"app": "editor", "os": "macos", "arch": std::env::consts::ARCH, "file": "Artisan-Editor-macos.tar.gz", "sha256": hex(&Sha256::digest(&app))},
        ],
    })
    .to_string();
    std::fs::write(dir.join("release.json"), &manifest).unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(key.sign(manifest.as_bytes()).to_bytes());
    std::fs::write(dir.join("release.json.sig"), signature).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn installing_the_editor_on_a_mac_hands_the_releases_installer_the_editor_from_its_app() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("release");
    let handed = home.path().join("handed-editor");
    let key = SigningKey::from_bytes(&[7; 32]);
    let (feed, server) = serve(directory.clone());
    publish_with_mac_editor(&directory, &key, b"the mac editor");

    let mut command = ae();
    isolate(&mut command, home.path());
    let output = command
        .args([
            "install", "--editor", "here", "--forge", "none", "--yes", "--from", &feed,
        ])
        .env(
            "ARTISAN_RELEASE_PUBLIC_KEY_HEX",
            hex(&key.verifying_key().to_bytes()),
        )
        .env("ARTISAN_TEST_EDITOR", &handed)
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(&handed).unwrap(), b"the mac editor");
    drop(server);
}
