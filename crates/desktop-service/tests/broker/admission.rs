use super::{
    AdmissionError, Admissions, Application, Digest, Ground, Installed, MANIFEST,
    MANIFEST_SIGNATURE, RecordError, System, digest, installed,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use release_signature::Signer;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

const RUNNING: Digest = [7; 32];
const INSTALLED: Digest = [1; 32];

fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("a throwaway key")
}

fn public(key: &Ed25519KeyPair) -> Digest {
    key.public_key().as_ref().try_into().expect("32 bytes")
}

fn manifest(version: &str, app: &str, os: &str, arch: &str, hash: &Digest) -> String {
    format!(
        r#"{{"version":"{version}","commit":"c","artifacts":[],"programs":[{{"app":"{app}","os":"{os}","arch":"{arch}","sha256":"{}"}}]}}"#,
        hex::encode(hash)
    )
}

fn listed(version: &str) -> String {
    manifest(
        version,
        "forge",
        std::env::consts::OS,
        std::env::consts::ARCH,
        &RUNNING,
    )
}

fn sealer() -> Signer {
    Signer::from_seed(&[9; 32]).expect("a throwaway ML-DSA-65 key")
}

fn publish(folder: &Path, manifest: &str, key: &Ed25519KeyPair) {
    let manifest = sealer()
        .seal(manifest.as_bytes())
        .expect("seal the manifest");
    publish_unsealed(folder, &manifest, key);
}

fn publish_unsealed(folder: &Path, manifest: &[u8], key: &Ed25519KeyPair) {
    std::fs::write(folder.join(MANIFEST), manifest).expect("write the manifest");
    let signature = STANDARD.encode(key.sign(manifest));
    std::fs::write(folder.join(MANIFEST_SIGNATURE), signature).expect("write the signature");
}

fn delivery(forge: Digest, computer: Digest) -> BTreeMap<PathBuf, Digest> {
    BTreeMap::from([
        (Application::Forge.place(System::HERE), forge),
        (Application::Computer.place(System::HERE), computer),
    ])
}

fn service(version: &str) -> Admissions {
    let digests = delivery(INSTALLED, [2; 32]);
    Admissions::trusting(
        Installed::of(version, &digests).expect("a version"),
        vec![public(&key(1)), public(&key(2))],
        sealer().key(),
    )
}

fn judge(service: &Admissions, folder: &Path) -> Result<Ground, AdmissionError> {
    service.admit(Application::Forge, &RUNNING, folder)
}

#[test]
fn a_forge_from_a_newer_signed_release_works_with_an_older_service() {
    let folder = tempfile::tempdir().expect("a folder");
    let service = service("0.0.5");
    publish(folder.path(), &listed("0.0.6"), &key(1));
    assert_eq!(
        judge(&service, folder.path()).expect("admitted"),
        Ground::Release
    );
}

#[test]
fn a_rotated_release_key_is_accepted_and_any_other_key_is_not() {
    let folder = tempfile::tempdir().expect("a folder");
    publish(folder.path(), &listed("0.0.6"), &key(2));
    judge(&service("0.0.5"), folder.path()).expect("signed with the next key");
    publish(folder.path(), &listed("0.0.6"), &key(3));
    assert!(matches!(
        judge(&service("0.0.5"), folder.path()),
        Err(AdmissionError::Forged { .. })
    ));
}

#[test]
fn a_manifest_changed_after_signing_is_refused_before_it_is_read() {
    let folder = tempfile::tempdir().expect("a folder");
    publish(folder.path(), &listed("0.0.6"), &key(1));
    std::fs::write(folder.path().join(MANIFEST), "not even JSON").expect("tamper");
    assert!(matches!(
        judge(&service("0.0.5"), folder.path()),
        Err(AdmissionError::Forged { .. })
    ));
}

#[test]
fn older_releases_are_refused_in_release_order() {
    let folder = tempfile::tempdir().expect("a folder");
    for (installed, release, accepted) in [
        ("0.0.5", "0.0.5", true),
        ("0.0.5", "0.0.4", false),
        ("0.0.5", "0.0.5-nightly.20261222", false),
        ("0.0.6-nightly.9", "0.0.6-nightly.10", true),
        ("0.0.6-nightly.10", "0.0.6-nightly.9", false),
        ("0.0.6-nightly.10", "0.0.6", true),
        ("0.0.5-dev+abc", "0.0.5", true),
    ] {
        publish(folder.path(), &listed(release), &key(1));
        let judged = judge(&service(installed), folder.path());
        assert_eq!(
            judged.is_ok(),
            accepted,
            "{installed} meets {release}: {judged:?}"
        );
    }
}

#[test]
fn a_rollback_an_administrator_installed_needs_no_release() {
    let folder = tempfile::tempdir().expect("a folder");
    assert_eq!(
        service("0.0.4")
            .admit(Application::Forge, &INSTALLED, folder.path())
            .expect("the installed program"),
        Ground::Installed
    );
}

#[test]
fn the_program_system_chip_and_hash_must_all_match() {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let folder = tempfile::tempdir().expect("a folder");
    for (app, os, arch, hash) in [
        ("artisan-computer", os, arch, &RUNNING),
        ("forge", "plan9", arch, &RUNNING),
        ("forge", os, "sparc", &RUNNING),
        ("forge", os, arch, &[8; 32]),
    ] {
        publish(
            folder.path(),
            &manifest("0.0.6", app, os, arch, hash),
            &key(1),
        );
        assert!(matches!(
            judge(&service("0.0.5"), folder.path()),
            Err(AdmissionError::Unlisted { .. })
        ));
    }
}

#[test]
fn a_running_forge_stays_admitted_while_its_folder_is_updated() {
    let folder = tempfile::tempdir().expect("a folder");
    let service = service("0.0.5");
    publish(folder.path(), &listed("0.0.6"), &key(1));
    judge(&service, folder.path()).expect("admitted");
    let next = manifest(
        "0.0.7",
        "forge",
        std::env::consts::OS,
        std::env::consts::ARCH,
        &[9; 32],
    );
    publish(folder.path(), &next, &key(1));
    judge(&service, folder.path()).expect("still admitted");
    service
        .admit(Application::Forge, &[9; 32], folder.path())
        .expect("the update is admitted too");
    service
        .admit(Application::Computer, &RUNNING, folder.path())
        .expect_err("another program with the same hash is not");
}

#[test]
fn oversized_and_missing_manifests_are_refused() {
    let folder = tempfile::tempdir().expect("a folder");
    assert!(matches!(
        judge(&service("0.0.5"), folder.path()),
        Err(AdmissionError::Read { .. })
    ));
    publish_unsealed(folder.path(), &vec![b' '; 1024 * 1024 + 1], &key(1));
    assert!(matches!(
        judge(&service("0.0.5"), folder.path()),
        Err(AdmissionError::TooLarge { .. })
    ));
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    let real = tempfile::tempdir().expect("a folder");
    let folder = tempfile::tempdir().expect("a folder");
    publish(real.path(), &listed("0.0.6"), &key(1));
    for name in [MANIFEST, MANIFEST_SIGNATURE] {
        std::os::unix::fs::symlink(real.path().join(name), folder.path().join(name)).expect("link");
    }
    assert!(matches!(
        judge(&service("0.0.5"), folder.path()),
        Err(AdmissionError::Read { .. })
    ));
}

#[test]
fn the_installed_record_survives_saving_and_hashing_leaves_the_file_position_alone() {
    let folder = tempfile::tempdir().expect("a folder");
    let program = folder.path().join("program");
    std::fs::write(&program, b"abc").expect("write");
    let file = File::open(&program).expect("open");
    let first = digest(&file).expect("hash");
    assert_eq!(digest(&file).expect("hash again"), first);
    let digests = delivery(INSTALLED, first);
    let installed = Installed::of("0.0.5", &digests).expect("a version");
    let record = folder.path().join("programs.json");
    installed.save(&record).expect("save");
    let service = Admissions::load(&record).expect("load");
    for (application, hash) in [
        (Application::Computer, first),
        (Application::Forge, INSTALLED),
    ] {
        assert_eq!(
            service
                .admit(application, &hash, folder.path())
                .expect("installed"),
            Ground::Installed
        );
    }
}

fn found(application: Application, system: System, files: &[&str]) -> Result<Digest, RecordError> {
    let digests = files
        .iter()
        .zip(1..)
        .map(|(file, number)| (PathBuf::from(file), [number; 32]))
        .collect();
    installed(application, system, &digests).map(|hash| hash.0)
}

#[test]
fn a_program_is_taken_only_from_its_own_place() {
    for (application, system, files) in [
        (Application::Forge, System::Linux, ["forge", "forge.txt"]),
        (Application::Forge, System::Macos, ["forge", "forge.plist"]),
        (Application::Forge, System::Windows, ["forge.exe", "forge"]),
        (
            Application::Computer,
            System::Linux,
            ["artisan-computer", "artisan-computer.txt"],
        ),
        (
            Application::Computer,
            System::Macos,
            [
                "Artisan Remote Desktop.app/Contents/MacOS/artisan-computer",
                "Artisan Remote Desktop.app/Contents/Resources/artisan-computer.icns",
            ],
        ),
        (
            Application::Computer,
            System::Windows,
            ["artisan-computer.exe", "artisan-computer.pdb"],
        ),
    ] {
        assert_eq!(
            found(application, system, &files).expect("installed"),
            [1; 32],
            "{application:?} on {system:?}"
        );
    }
}

#[test]
fn an_installation_without_a_program_in_its_place_is_refused() {
    for (application, system, file) in [
        (Application::Forge, System::Linux, "forge.txt"),
        (Application::Forge, System::Linux, "programs/forge"),
        (Application::Forge, System::Windows, "forge"),
        (Application::Computer, System::Macos, "artisan-computer"),
        (
            Application::Computer,
            System::Macos,
            "Other.app/Contents/MacOS/artisan-computer",
        ),
    ] {
        assert!(
            matches!(
                found(application, system, &[file]),
                Err(RecordError::Missing { path }) if path == application.place(system)
            ),
            "{file} on {system:?}"
        );
    }
}

#[test]
fn an_installation_with_a_second_copy_of_a_program_is_refused() {
    for (system, files, second) in [
        (System::Linux, ["forge", "old/forge"], "old/forge"),
        (System::Windows, ["forge.exe", "Forge.EXE"], "Forge.EXE"),
    ] {
        assert!(
            matches!(
                found(Application::Forge, system, &files),
                Err(RecordError::Twice { extra, .. }) if extra == Path::new(second)
            ),
            "{second} on {system:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn a_release_on_another_computer_is_refused_before_it_is_opened() {
    use crate::local_file::LocalFileError;
    for folder in [
        r"\\localhost\c$\release",
        r"\\?\UNC\localhost\c$\release",
        r"\\?\GLOBALROOT\Device\Mup\localhost\c$\release",
        r"\\.\pipe",
    ] {
        let Err(AdmissionError::Read { source, .. }) = judge(&service("0.0.5"), Path::new(folder))
        else {
            panic!("{folder} is refused");
        };
        assert!(
            matches!(
                source
                    .get_ref()
                    .and_then(|error| error.downcast_ref::<LocalFileError>()),
                Some(LocalFileError::Elsewhere { .. })
            ),
            "{folder} is refused for its place: {source}"
        );
    }
}

#[test]
fn a_release_signed_only_with_ed25519_is_not_admitted() {
    let folder = tempfile::tempdir().expect("a folder");
    publish_unsealed(folder.path(), listed("1.0.0").as_bytes(), &key(1));
    assert!(matches!(
        service("1.0.0").admit(Application::Forge, &RUNNING, folder.path()),
        Err(AdmissionError::Unsealed { .. })
    ));
}
