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
    matches!(rules.may_read(path), Err(ReadDenied { .. }))
}

#[test]
fn a_relative_read_rule_withholds_the_absolute_path_it_names() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let rules = rules(
        home.path(),
        project.path(),
        &json!(["Read(drafts/**)"]),
        &json!([
            "Read(.env)",
            "Read(secrets/**)",
            "Edit(/locked/**)",
            "Bash(cat:*)"
        ]),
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
        "a denied folder"
    );
    assert!(
        !withheld(&rules, &root.join("drafts/a.txt")),
        "ask rules leave replies alone"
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
fn only_a_whole_tool_read_rule_withholds_every_file() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("anything");
    for (deny, expected) in [("Read", true), ("Read(unclosed", false)] {
        let rules = rules(home.path(), project.path(), &json!([]), &json!([deny]));
        assert_eq!(withheld(&rules, &file), expected, "{deny}");
    }
}

#[test]
fn a_broken_settings_file_blocks_nothing_and_leaves_the_other_files_rules_in_force() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join(".claude");
    std::fs::create_dir_all(&dir).unwrap();
    let local = dir.join("settings.local.json");
    std::fs::write(&local, r#"{"permissions": {"deny": ["Read(.env)"]}}"#).unwrap();
    for broken in [
        r#"{"permissions": {"deny": ["Read"]"#,
        r#"["Read"]"#,
        r#"{"permissions": ["Read"]}"#,
        r#"{"permissions": {"deny": "Read"}}"#,
    ] {
        std::fs::write(dir.join("settings.json"), broken).unwrap();
        let rules = Rules::load(home.path(), project.path());
        assert_eq!(
            rules.may_read(&project.path().join("a.txt")),
            Ok(()),
            "{broken}"
        );
        assert_eq!(
            rules.may_read(&project.path().join(".env")),
            Err(ReadDenied {
                rule: "Read(.env)".to_owned(),
                settings: local.clone(),
            }),
            "{broken}"
        );
    }
}
