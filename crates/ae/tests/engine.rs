use crate::account_json::{forge_data_dir, run, stdout_json};
use artisan_api::EngineId;
use std::fs;

fn install(home: &std::path::Path, version: &str) {
    let entry = forge_engines::host_entry(EngineId::Codex).expect("Codex supports this host");
    let binary = forge_data_dir(home)
        .join("engines/codex/versions")
        .join(version)
        .join(entry);
    fs::create_dir_all(binary.parent().expect("engine directory")).expect("create version");
    fs::write(binary, []).expect("install cached version");
}

#[test]
fn pin_then_roll_back_switches_the_real_install_and_persists_the_choice() {
    let home = tempfile::tempdir().unwrap();
    let root = forge_data_dir(home.path()).join("engines/codex");
    install(home.path(), "0.151.0");
    install(home.path(), "0.152.0");
    fs::write(root.join("current"), "0.151.0\n").unwrap();
    let pick = run(
        home.path(),
        &["engines", "pin", "codex", "0.152.0", "--json"],
    )
    .unwrap();
    let selected = stdout_json(&pick).unwrap();
    assert_eq!(selected["version"], "0.152.0");
    assert_eq!(selected["pinned"], true);
    assert_eq!(
        fs::read_to_string(root.join("current")).unwrap().trim(),
        "0.152.0"
    );
    assert!(root.join("versions/0.152.0/.pinned").is_file());
    let undo = run(home.path(), &["--json", "engines", "rollback", "codex"]).unwrap();
    let restored = stdout_json(&undo).unwrap();
    assert_eq!(restored["version"], "0.151.0");
    assert_eq!(
        fs::read_to_string(root.join("current")).unwrap().trim(),
        "0.151.0"
    );
    assert!(root.join("versions/0.151.0/.pinned").is_file());
    assert_eq!(
        fs::read_to_string(root.join("previous")).unwrap().trim(),
        "0.152.0"
    );
}

#[test]
fn a_rejected_pin_or_missing_rollback_keeps_the_current_release() {
    let home = tempfile::tempdir().unwrap();
    let root = forge_data_dir(home.path()).join("engines/codex");
    install(home.path(), "0.152.0");
    fs::write(root.join("current"), "0.152.0\n").unwrap();
    for (command, code) in [
        (
            &["engines", "use", "codex", "../0.140.0", "--json"][..],
            "engine_version",
        ),
        (
            &["engines", "rollback", "codex", "--json"][..],
            "no_previous_version",
        ),
    ] {
        let output = run(home.path(), command).unwrap();
        assert_eq!(output.status.code(), Some(1));
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["error"]["code"], code);
        assert_eq!(
            fs::read_to_string(root.join("current")).unwrap().trim(),
            "0.152.0"
        );
    }
}
