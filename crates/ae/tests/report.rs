use crate::account_json::{run, stdout_json};
use serde_json::Value;

#[test]
fn nested_engine_commands_accept_json_on_either_side_of_the_verb() {
    let home = tempfile::tempdir().unwrap();
    let list = stdout_json(&run(home.path(), &["--json", "engines"]).unwrap()).unwrap();
    let legacy = stdout_json(&run(home.path(), &["engine", "list", "--json"]).unwrap()).unwrap();
    assert_eq!(list, legacy);
    let codex = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["engine"] == "codex")
        .unwrap();
    assert_eq!(codex["install"]["state"], "absent");
    assert!(codex["account"]["state"].is_string());
    let updated =
        stdout_json(&run(home.path(), &["engines", "--json", "update"]).unwrap()).unwrap();
    assert_eq!(updated["ok"], true);
}

#[test]
fn argument_and_runtime_errors_are_distinguishable_without_parsing_prose() {
    let home = tempfile::tempdir().unwrap();
    for (args, code, status) in [
        (
            &["engines", "update", "sensitive-invalid-name", "--json"][..],
            "invalid_arguments",
            2,
        ),
        (
            &["--json", "engines", "update", "codex"][..],
            "engine_not_installed",
            1,
        ),
        (
            &["devices", "revoke", "", "--yes", "--json"][..],
            "invalid_arguments",
            2,
        ),
        (&["account", "confirm", "--json", "--yes"][..], "confirm", 1),
        (&["account", "--json", "sync"][..], "sync", 1),
    ] {
        let output = run(home.path(), args).unwrap();
        assert_eq!(output.status.code(), Some(status), "{args:?}");
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"]["code"], code);
        assert!(!result.to_string().contains("sensitive-invalid-name"));
    }
}

#[test]
fn unpaired_status_and_logout_return_exactly_one_document_each() {
    let home = tempfile::tempdir().unwrap();
    let account = stdout_json(&run(home.path(), &["account", "--json"]).unwrap()).unwrap();
    assert_eq!(account["state"], "not_paired");
    let result = stdout_json(&run(home.path(), &["account", "logout", "--json"]).unwrap()).unwrap();
    assert_eq!(result["ok"], true);
}

#[test]
fn shell_scripts_survive_json_transport_and_unknown_shells_fail_as_usage_errors() {
    let home = tempfile::tempdir().unwrap();
    for shell in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let generated = run(home.path(), &["completions", shell]).unwrap();
        assert!(generated.status.success(), "{shell}");
        let script = String::from_utf8(generated.stdout).unwrap();
        let result =
            stdout_json(&run(home.path(), &["completions", shell, "--json"]).unwrap()).unwrap();
        assert_eq!(result["shell"], shell);
        assert_eq!(
            result["script"].as_str().unwrap().trim_end(),
            script.trim_end()
        );
        assert!(
            script.contains("computers") && script.contains("json"),
            "{shell}"
        );
    }
    let rejected = run(home.path(), &["completions", "unknown", "--json"]).unwrap();
    assert_eq!(rejected.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&rejected.stdout).unwrap();
    assert_eq!(result["error"]["code"], "invalid_arguments");
}
