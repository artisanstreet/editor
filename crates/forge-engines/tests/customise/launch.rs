use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn servers() -> Vec<McpServer> {
    vec![
        McpServer {
            name: "docs".to_owned(),
            url: Some("https://docs.example/mcp".to_owned()),
            headers: [("Authorization".to_owned(), "Bearer docs-secret".to_owned())].into(),
            ..McpServer::default()
        },
        McpServer {
            name: "local".to_owned(),
            command: "local-mcp".to_owned(),
            env: [("API_KEY".to_owned(), "local-secret".to_owned())].into(),
            ..McpServer::default()
        },
    ]
}

#[test]
fn mcp_credentials_are_written_readable_only_by_this_user() {
    let root = tempfile::tempdir().unwrap();
    for (engine, file) in [
        (EngineId::Claude, ".artisan/claude-mcp.json"),
        (EngineId::Codex, ".codex/config.toml"),
    ] {
        let home = root.path().join(engine.as_str());
        launch(engine, &home, servers()).unwrap();
        let path = home.join(file);
        assert!(fs::read_to_string(&path).unwrap().contains("docs-secret"));
        assert_eq!(
            mode(&path),
            0o600,
            "other local users can read {engine}'s MCP credentials"
        );
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }
}

#[test]
fn an_unchanged_readable_mcp_file_is_made_private() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("codex");
    launch(EngineId::Codex, &home, servers()).unwrap();
    let path = home.join(".codex/config.toml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    launch(EngineId::Codex, &home, servers()).unwrap();
    assert_eq!(
        mode(&path),
        0o600,
        "an existing config keeps its credentials readable by other local users"
    );
}

#[test]
fn engines_launch_with_their_own_memory_off_and_other_codex_features_kept() {
    let root = tempfile::tempdir().unwrap();
    let claude = launch(EngineId::Claude, &root.path().join("claude"), Vec::new()).unwrap();
    assert!(
        claude
            .env
            .iter()
            .any(|(key, value)| key == "CLAUDE_CODE_DISABLE_AUTO_MEMORY" && value == "1"),
        "Claude starts with its auto-memory on"
    );

    let home = root.path().join("codex");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        "[features]\nmemories = true\nimage_generation = true\n",
    )
    .unwrap();
    launch(EngineId::Codex, &home, servers()).unwrap();
    let config: toml::Table =
        toml::from_str(&fs::read_to_string(home.join(".codex/config.toml")).unwrap()).unwrap();
    assert_eq!(config["features"]["memories"].as_bool(), Some(false));
    assert_eq!(config["features"]["image_generation"].as_bool(), Some(true));
}

#[test]
fn codex_suppresses_unstable_feature_warnings_unless_explicitly_enabled() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(".codex/config.toml");
    for (base, suppress) in [
        (None, true),
        (Some("[features]\ncode_mode = true\n"), true),
        (Some("suppress_unstable_features_warning = false\n"), false),
    ] {
        if let Some(base) = base {
            fs::write(&path, base).unwrap();
        }
        launch(EngineId::Codex, root.path(), Vec::new()).unwrap();
        let config: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            config["suppress_unstable_features_warning"].as_bool(),
            Some(suppress)
        );
    }
}
