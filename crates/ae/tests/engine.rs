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

#[cfg(unix)]
fn pooled_codex(home: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let root = forge_data_dir(home).join("engines/codex");
    install(home, "0.152.0");
    let binary = root
        .join("versions/0.152.0")
        .join(forge_engines::host_entry(EngineId::Codex).expect("Codex entry"));
    fs::write(
        &binary,
        r#"#!/bin/sh
case "$*" in
    "login --device-auth")
        if [ -f "$CODEX_HOME/reject" ]; then
            echo "provider-private-detail" >&2
            exit 1
        fi
        printf second > "$CODEX_HOME/auth.json"
        ;;
    "login status")
        if [ -f "$CODEX_HOME/auth.json" ]; then
            echo "Logged in as $(cat "$CODEX_HOME/auth.json")@example.test"
        else
            echo "Not logged in"
            exit 1
        fi
        ;;
    *) exit 1 ;;
esac
"#,
    )
    .expect("write test login");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).expect("make login executable");
    fs::write(root.join("current"), "0.152.0\n").expect("select test version");
    fs::create_dir_all(root.join("home/.codex")).expect("create primary home");
    fs::write(root.join("home/.codex/auth.json"), "first").expect("save primary login");
    root
}

#[cfg(unix)]
#[test]
fn a_second_login_keeps_the_primary_and_reaches_a_running_forge() {
    let home = tempfile::tempdir().unwrap();
    let root = pooled_codex(home.path());
    let engines = forge_engines::Engines::new(forge_data_dir(home.path()));
    let added = run(home.path(), &["engines", "add-account", "codex", "--json"]).unwrap();
    let report = stdout_json(&added).unwrap();
    let id = report["account"].as_str().unwrap();
    assert_eq!(
        fs::read_to_string(root.join("accounts").join(id).join(".codex/auth.json")).unwrap(),
        "second"
    );
    assert_eq!(
        fs::read_to_string(root.join("home/.codex/auth.json")).unwrap(),
        "first"
    );
    let status = stdout_json(&run(home.path(), &["engines", "--json"]).unwrap()).unwrap();
    let codex = status
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["engine"] == "codex")
        .unwrap();
    assert_eq!(codex["account"]["account"], "first@example.test");
    assert_eq!(codex["accounts"][0]["id"], id);
    assert_eq!(
        codex["accounts"][0]["sign_in"]["account"],
        "second@example.test"
    );
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(engines.refresh(EngineId::Codex));
    let accounts = engines.status(EngineId::Codex).accounts;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id.as_str(), id);
}

#[cfg(unix)]
#[test]
fn rejected_pool_login_retires_only_the_unfinished_account() {
    let home = tempfile::tempdir().unwrap();
    let root = pooled_codex(home.path());
    fs::write(root.join("home/.codex/reject"), []).unwrap();
    for (engine, code) in [
        ("opencode", "unsupported_pool"),
        ("claude", "engine_not_installed"),
        ("codex", "engine_login"),
    ] {
        let output = run(home.path(), &["--json", "engines", "add-account", engine]).unwrap();
        assert_eq!(output.status.code(), Some(1));
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["error"]["code"], code);
        assert!(!report.to_string().contains("provider-private-detail"));
    }
    assert_eq!(
        fs::read_to_string(root.join("home/.codex/auth.json")).unwrap(),
        "first"
    );
    let engines = forge_engines::Engines::new(forge_data_dir(home.path()));
    assert!(engines.status(EngineId::Codex).accounts.is_empty());
}
