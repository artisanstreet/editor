use super::*;
use serde_json::json;

fn rules(home: &Path, project: &Path, ask: &Value, deny: &Value) -> Rules {
    std::fs::create_dir_all(project.join(".claude")).unwrap();
    std::fs::write(
        project.join(".claude/settings.json"),
        json!({ "permissions": { "ask": ask, "deny": deny } }).to_string(),
    )
    .unwrap();
    Rules::load(home, project)
}

fn withheld(rules: &Rules, path: &Path) -> bool {
    matches!(rules.may_read(path), Err(ReadRefusal::Rule { .. }))
}

#[test]
fn a_relative_read_rule_withholds_the_absolute_path_it_names() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let rules = rules(
        home.path(),
        project.path(),
        &json!(["Read(secrets/**)"]),
        &json!(["Read(.env)", "Edit(/locked/**)", "Bash(cat:*)"]),
    );
    let root = project.path();
    assert!(withheld(&rules, &root.join(".env")));
    assert!(
        withheld(&rules, &root.join("sub/.env")),
        "no slash: any depth"
    );
    assert!(withheld(&rules, &root.join("sub/../.env")));
    assert!(
        withheld(&rules, &root.join("secrets/key.pem")),
        "ask withholds too"
    );
    assert!(
        !withheld(&rules, &root.join("sub/secrets/key.pem")),
        "anchored"
    );
    assert!(
        !withheld(&rules, &root.join("locked/a.txt")),
        "Edit rules leave reads alone"
    );
    assert!(!withheld(&rules, &root.join("main.rs")));
}

#[cfg(unix)]
#[test]
fn a_symlink_does_not_dodge_a_read_rule() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join(".env"), "KEY=1").unwrap();
    std::os::unix::fs::symlink(project.path().join(".env"), project.path().join("innocent"))
        .unwrap();
    let rules = rules(
        home.path(),
        project.path(),
        &json!([]),
        &json!(["Read(.env)"]),
    );
    assert!(withheld(&rules, &project.path().join("innocent")));
}

#[test]
fn an_unreadable_or_bare_read_rule_withholds_every_file() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    for deny in [json!(["Read(unclosed"]), json!(["Read"])] {
        let rules = rules(home.path(), project.path(), &json!([]), &deny);
        assert!(withheld(&rules, &project.path().join("anything")), "{deny}");
    }
}

fn loaded_with(settings: &[u8]) -> Rules {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join(".claude");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    Rules::load(home.path(), project.path())
}

#[test]
fn an_absent_settings_file_is_no_policy_and_no_failure() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let rules = Rules::load(home.path(), project.path());
    rules.may_read(&project.path().join("a.txt")).unwrap();
}

#[test]
fn a_settings_file_that_cannot_be_read_as_policy_refuses_every_read() {
    let oversized = format!(
        r#"{{"permissions": {{"deny": ["Read"]}}, "pad": "{}"}}"#,
        " ".repeat(usize::try_from(MAX_SETTINGS_BYTES).unwrap())
    );
    for (settings, expected) in [
        (
            &br#"{"permissions": {"deny": ["Read"]"#[..],
            "not valid JSON",
        ),
        (br#"["Read"]"#, "malformed `settings`"),
        (br#"{"permissions": ["Read"]}"#, "malformed `permissions`"),
        (
            br#"{"permissions": {"deny": "Read"}}"#,
            "malformed `permissions.deny`",
        ),
        (
            br#"{"permissions": {"ask": [{"tool": "Read"}]}}"#,
            "malformed `permissions.ask`",
        ),
        (
            br#"{"permissions": {"defaultMode": 1}}"#,
            "malformed `permissions.defaultMode`",
        ),
        (oversized.as_bytes(), "could not read"),
    ] {
        let rules = loaded_with(settings);
        let Err(ReadRefusal::Unsettled(error)) = rules.may_read(Path::new("/anything")) else {
            panic!("{expected}: loaded as if it held no rules");
        };
        assert!(
            error.to_string().contains(expected),
            "{expected}: said {error}"
        );
    }
}

#[test]
fn a_settings_path_that_is_a_folder_is_a_load_failure() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join(".claude/settings.json")).unwrap();
    let rules = Rules::load(home.path(), project.path());
    let Err(ReadRefusal::Unsettled(error)) = rules.may_read(Path::new("/anything")) else {
        panic!("a folder in place of the settings file loaded as no rules");
    };
    assert!(matches!(*error, LoadSettingsError::Unreadable { .. }));
}
