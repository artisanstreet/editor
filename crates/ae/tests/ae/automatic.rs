use super::*;
use std::fs;
use std::path::PathBuf;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const EARLIER: &str = concat!(env!("CARGO_PKG_VERSION"), "-nightly.1");

fn managed(home: &Path, app: App, origin: &str, version: &str) -> PathBuf {
    let dir = app.dir_under(&artisan_install(home));
    fs::create_dir_all(&dir).expect("create the installation");
    fs::write(dir.join("version"), version).expect("write the installed version");
    fs::write(dir.join("release-feed"), origin).expect("write the release source");
    let binary = dir.join(app.binary_name());
    if app == App::Ae {
        fs::copy(test_support::built_binary!("ae"), &binary).expect("copy the installed ae");
    } else {
        #[cfg(unix)]
        fs::copy("/bin/cat", &binary).expect("copy the installed program");
        #[cfg(windows)]
        fs::write(&binary, "previous program").expect("write the installed program");
    }
    binary
}

fn run(home: &Path, key: &SigningKey, args: &[&str]) -> Output {
    let mut command = Command::new(
        App::Ae
            .dir_under(&artisan_install(home))
            .join(App::Ae.binary_name()),
    );
    isolate(&mut command, home);
    command
        .args(args)
        .env(
            "ARTISAN_RELEASE_PUBLIC_KEY_HEX",
            hex::encode(key.verifying_key().to_bytes()),
        )
        .env(release_signature::KEY_OVERRIDE, sealer().key().encoded())
        .output()
        .expect("run the installed ae")
}

fn make_check_due(home: &Path) {
    let path = if cfg!(target_os = "linux") {
        home.join("state/artisan-street/ae/release-check")
    } else {
        App::Ae
            .dir_under(&artisan_street(home))
            .join("data/release-check")
    };
    fs::File::options()
        .write(true)
        .open(path)
        .expect("open the release check")
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .expect("advance the release schedule");
}

#[cfg(unix)]
#[test]
fn a_rejected_release_leaves_the_old_install_runnable_until_the_next_successful_check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let key = SigningKey::from_bytes(&[7; 32]);
    let release = home.join("release");
    let (feed, _server) = serve(release.clone());
    let ae = managed(home, App::Ae, &feed, EARLIER);
    let marker = ae.with_file_name("version");
    let mut newer = semver::Version::parse(VERSION).unwrap();
    newer.major += 1;
    drop(publish(&release, &key, &newer.to_string()));
    let mismatched = run(home, &key, &["maintain"]);
    assert!(!mismatched.status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap(), EARLIER);
    make_check_due(home);
    let next = publish(&release, &key, VERSION);
    let wrong = SigningKey::from_bytes(&[8; 32]);
    let unsigned = run(home, &wrong, &["maintain"]);
    assert!(!unsigned.status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap(), EARLIER);
    fs::write(release.join(carrier_name()), b"broken").unwrap();
    make_check_due(home);
    let corrupted = run(home, &key, &["maintain"]);
    assert!(!corrupted.status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap(), EARLIER);
    fs::write(release.join(carrier_name()), &next).unwrap();
    make_check_due(home);
    let updated = run(home, &key, &["maintain"]);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    assert!(fs::read(&ae).unwrap() == next);
    assert_eq!(fs::read_to_string(marker).unwrap().trim(), VERSION);
    for absent in [App::Editor, App::Forge] {
        assert!(!absent.dir_under(&artisan_install(home)).exists());
    }
    let redundant = run(home, &wrong, &["maintain"]);
    assert!(
        redundant.status.success(),
        "{}",
        String::from_utf8_lossy(&redundant.stderr)
    );
}

#[test]
fn installed_local_builds_and_explicit_rollbacks_are_left_alone() {
    let key = SigningKey::from_bytes(&[7; 32]);
    for origin in [
        "local",
        "https://github.com/artisanstreet/editor/releases/download/v0.0.0/release.json",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let ae = managed(home, App::Ae, origin, EARLIER);
        let result = run(home, &key, &["maintain"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::read_to_string(ae.with_file_name("version")).unwrap(),
            EARLIER
        );
    }
}

#[test]
fn a_shared_feed_does_not_roll_back_a_newer_install_or_push_a_preview() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let key = SigningKey::from_bytes(&[7; 32]);
    let release = home.join("release");
    fs::create_dir_all(&release).unwrap();
    let (feed, _server) = serve(release.clone());
    let ae = managed(home, App::Ae, &feed, "2.0.0");
    let editor = managed(home, App::Editor, &feed, "1.0.0");
    for version in ["1.5.0", "2.1.0-rc.1"] {
        let manifest = serde_json::json!({
            "version": version,
            "artifacts": [],
        })
        .to_string();
        let manifest = sealer().seal(manifest.as_bytes()).unwrap();
        fs::write(release.join("release.json"), &manifest).unwrap();
        fs::write(
            release.join("release.json.sig"),
            base64::engine::general_purpose::STANDARD.encode(key.sign(&manifest).to_bytes()),
        )
        .unwrap();
        let result = run(home, &key, &["maintain"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::read_to_string(ae.with_file_name("version")).unwrap(),
            "2.0.0"
        );
        assert_eq!(
            fs::read_to_string(editor.with_file_name("version")).unwrap(),
            "1.0.0"
        );
        make_check_due(home);
    }
}

#[cfg(target_os = "macos")]
fn replacement_editor(home: &Path) -> PathBuf {
    let bundle = home.join("Artisan Editor.app");
    let program = bundle.join("Contents/MacOS/artisan-editor");
    fs::create_dir_all(bundle.join("Contents/MacOS"))
        .expect("create the bundle executable directory");
    fs::copy("/bin/echo", &program).expect("copy the replacement executable");
    fs::write(
        bundle.join("Contents/Info.plist"),
        "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>artisan-editor</string><key>CFBundleIdentifier</key><string>com.artisanstreet.editor</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>",
    ).expect("write the bundle metadata");
    let status = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(&bundle)
        .status()
        .expect("run codesign on the replacement bundle");
    assert!(
        status.success(),
        "codesign failed for {} with {status}",
        bundle.display()
    );
    program
}

#[cfg(not(target_os = "macos"))]
fn replacement_editor(home: &Path) -> PathBuf {
    let program = home.join("replacement");
    fs::write(&program, "new Editor").expect("write the replacement Editor");
    program
}

#[test]
fn changing_the_source_while_the_installer_downloads_preserves_the_local_editor_and_its_notices() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let feed = "https://example.com/feed/release.json";
    let key = SigningKey::from_bytes(&[7; 32]);
    let ae = managed(home, App::Ae, feed, EARLIER);
    let editor = managed(home, App::Editor, feed, EARLIER);
    let previous = fs::read(&editor).unwrap();
    let notices = editor.with_file_name("NOTICES.txt");
    fs::write(&notices, "original notices").unwrap();
    fs::write(editor.with_file_name("release-feed"), "local").unwrap();
    let program = replacement_editor(home);
    let replacement = home.join("notices");
    fs::write(&replacement, "new notices").unwrap();
    let apply = || {
        run(
            home,
            &key,
            &[
                "install",
                "--apply",
                "--automatic",
                VERSION,
                "--feed",
                feed,
                "--editor",
                "here",
                "--forge",
                "none",
                "--bundled-editor",
                program.to_str().unwrap(),
                "--bundled-editor-notices",
                replacement.to_str().unwrap(),
            ],
        )
    };
    let result = apply();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read_to_string(ae.with_file_name("version"))
            .unwrap()
            .trim(),
        VERSION
    );
    assert!(fs::read(&editor).unwrap() == previous);
    assert_eq!(fs::read_to_string(&notices).unwrap(), "original notices");
    fs::write(editor.with_file_name("release-feed"), feed).unwrap();
    let result = apply();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    #[cfg(target_os = "macos")]
    {
        assert!(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(&editor)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            Command::new(&editor)
                .arg("new Editor")
                .output()
                .unwrap()
                .stdout,
            b"new Editor\n"
        );
    }
    #[cfg(not(target_os = "macos"))]
    assert_eq!(fs::read_to_string(&editor).unwrap(), "new Editor");
    assert_eq!(fs::read_to_string(notices).unwrap(), "new notices");
}

#[cfg(target_os = "linux")]
#[test]
fn ordinary_use_updates_the_editor_on_disk_without_closing_it_or_changing_other_installs() {
    use std::process::Stdio;
    use test_support::wait::{LIVENESS, wait_until};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let key = SigningKey::from_bytes(&[7; 32]);
    let release = home.join("release");
    let (feed, _server) = serve(release.clone());
    let ae = managed(home, App::Ae, &feed, EARLIER);
    let editor = managed(home, App::Editor, &feed, EARLIER);
    let forge = managed(home, App::Forge, "local", EARLIER);
    let custom = home.join("home/.local/bin/ae");
    fs::create_dir_all(custom.parent().unwrap()).unwrap();
    fs::write(&custom, b"my command").unwrap();
    drop(publish(&release, &key, VERSION));
    let manifest = release.join("release.json");
    let mut signed: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let replacement = fs::read("/bin/true").unwrap();
    fs::write(release.join("editor"), &replacement).unwrap();
    signed["artifacts"].as_array_mut().unwrap().push(serde_json::json!({
        "app":"editor", "os":"linux", "arch":std::env::consts::ARCH, "file":"editor", "sha256":hex::encode(Sha256::digest(&replacement)),
    }));
    signed.as_object_mut().unwrap().remove("ml_dsa_65");
    let contents = sealer()
        .seal(&serde_json::to_vec(&signed).unwrap())
        .unwrap();
    fs::write(manifest, &contents).unwrap();
    fs::write(
        release.join("release.json.sig"),
        base64::engine::general_purpose::STANDARD.encode(key.sign(&contents).to_bytes()),
    )
    .unwrap();
    let mut opened = Command::new(&editor)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let status = run(home, &key, &["status", "--json"]);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    wait_until("background release check", LIVENESS, || {
        fs::metadata(home.join("state/artisan-street/ae/release-check"))
            .is_ok_and(|state| state.len() > 0)
    });
    assert!(opened.try_wait().unwrap().is_none());
    opened
        .stdin
        .take()
        .unwrap()
        .write_all(b"still running")
        .unwrap();
    assert_eq!(opened.wait_with_output().unwrap().stdout, b"still running");
    assert!(fs::read(&editor).unwrap() == replacement);
    for binary in [&ae, &editor] {
        assert_eq!(
            fs::read_to_string(binary.with_file_name("version"))
                .unwrap()
                .trim(),
            VERSION
        );
        assert_eq!(
            fs::read_to_string(binary.with_file_name("release-feed"))
                .unwrap()
                .trim(),
            feed
        );
    }
    assert_eq!(
        fs::read_to_string(forge.with_file_name("version")).unwrap(),
        EARLIER
    );
    assert_eq!(fs::read(custom).unwrap(), b"my command");
}
