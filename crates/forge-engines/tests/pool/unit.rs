use super::*;

fn shared_claude_home(root: &Path) -> PathBuf {
    let primary = root.join("home");
    let config = primary.join(".claude");
    std::fs::create_dir_all(config.join("projects/-work")).unwrap();
    std::fs::write(config.join("projects/-work/session.jsonl"), "{}\n").unwrap();
    std::fs::write(config.join("settings.json"), "{}").unwrap();
    std::fs::write(config.join(".credentials.json"), "primary").unwrap();
    std::fs::write(
        config.join(".claude.json"),
        "{\"oauthAccount\":\"primary\"}",
    )
    .unwrap();
    std::fs::write(config.join(".claude.json.tmp.12.ab"), "").unwrap();
    primary
}

#[test]
fn a_pooled_account_shares_sessions_and_settings_but_never_credentials() {
    let root = tempfile::tempdir().unwrap();
    let primary = shared_claude_home(root.path());
    let folder = root.path().join("accounts");
    let (_, home) = create(EngineId::Claude, &folder, &primary).unwrap();
    let own = home.join(".claude");
    assert_eq!(
        std::fs::read_to_string(own.join("projects/-work/session.jsonl")).unwrap(),
        "{}\n"
    );
    assert!(own.join("settings.json").is_symlink());
    for private in [
        ".credentials.json",
        ".claude.json",
        ".claude.json.tmp.12.ab",
    ] {
        assert!(
            std::fs::symlink_metadata(own.join(private)).is_err(),
            "{private} leaked into the pooled account"
        );
    }
    std::fs::write(own.join(".credentials.json"), "pooled").unwrap();
    assert_eq!(
        std::fs::read_to_string(primary.join(".claude/.credentials.json")).unwrap(),
        "primary"
    );
}

#[test]
fn folders_the_primary_gains_later_reach_pooled_accounts_at_the_next_sync() {
    let root = tempfile::tempdir().unwrap();
    let primary = shared_claude_home(root.path());
    let folder = root.path().join("accounts");
    let (_, home) = create(EngineId::Claude, &folder, &primary).unwrap();
    std::fs::create_dir_all(primary.join(".claude/skills/review")).unwrap();
    sync_overlay(EngineId::Claude, &primary, &home).unwrap();
    assert!(home.join(".claude/skills/review").is_dir());
}

#[test]
fn a_removed_account_loses_its_credentials_and_leaves_the_list() {
    let root = tempfile::tempdir().unwrap();
    let primary = root.path().join("home");
    std::fs::create_dir_all(primary.join(".codex/sessions")).unwrap();
    let folder = root.path().join("accounts");
    let (kept, _) = create(EngineId::Codex, &folder, &primary).unwrap();
    let (removed, home) = create(EngineId::Codex, &folder, &primary).unwrap();
    std::fs::write(home.join(".codex/auth.json"), "token").unwrap();
    retire(EngineId::Codex, &removed, &home).unwrap();
    assert!(!home.join(".codex/auth.json").exists());
    assert!(home.join(".codex/sessions").is_dir());
    assert_eq!(list(&folder).unwrap(), vec![kept]);
}
