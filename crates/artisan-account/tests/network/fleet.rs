use artisan_account::network::fleet::Preferences;
use artisan_api::{EngineId, SettingOwner};
use serde_json::json;

#[test]
fn a_late_acknowledgement_preserves_edits_made_while_offline() {
    let mut sent = Preferences::default();
    sent.record("theme", &json!("light"));
    sent.record("codex_enabled", &json!(true));
    let mut pending = sent.clone();
    pending.record("theme", &json!("dark"));
    pending.record("claude_enabled", &json!(true));
    pending.acknowledge(&sent);
    assert!(pending.selected(EngineId::Claude));
    assert!(!pending.selected(EngineId::Codex));
    assert!(pending.matches("theme", &json!("dark")));
}

#[test]
fn remote_preferences_cannot_turn_on_computer_control_or_forward_credentials() {
    let remote: Preferences = serde_json::from_value(json!({
        "theme":"\"dark\"",
        "codex_enabled":"true",
        "computer_use":"true",
        "mcp_auth":"{}",
        "claude_enabled":"\"yes\"",
        "thread_retention_days":"7",
        "default_engine_config":"{\"engine\":\"missing\"}"
    }))
    .unwrap();
    assert_eq!(
        remote.values(SettingOwner::Forge).collect::<Vec<_>>(),
        vec![("codex_enabled", json!(true))]
    );
    assert_eq!(
        remote.values(SettingOwner::Editor).collect::<Vec<_>>(),
        vec![("theme", json!("dark"))]
    );
}

#[test]
fn changing_a_model_keeps_other_engines_and_sends_only_changed_maps() {
    let mut preferences = Preferences::default();
    preferences.record("theme", &json!("dark"));
    preferences.remember_model(&artisan_api::EngineConfig::new(EngineId::Claude));
    let previous = preferences.clone();
    let mut config = artisan_api::EngineConfig::new(EngineId::Codex);
    config.model = Some("test-model".into());
    preferences.remember_model(&config);
    preferences.acknowledge(&previous);
    let changes: std::collections::BTreeMap<_, _> =
        preferences.values(SettingOwner::Forge).collect();
    assert_eq!(
        changes[artisan_api::HARNESS_CONFIGS_KEY]["codex"]["model"],
        "test-model"
    );
    assert_eq!(
        changes[artisan_api::HARNESS_CONFIGS_KEY]["claude"]["engine"],
        "claude"
    );
    assert!(preferences.values(SettingOwner::Editor).next().is_none());
}

#[test]
fn fleet_endpoint_edits_keep_secrets_local_and_propagate_removal() {
    use artisan_api::{McpMutation, McpServer};
    let mut preferences = Preferences::default();
    let public = McpServer {
        name: "docs".into(),
        url: Some("https://example.org/mcp".into()),
        ..McpServer::default()
    };
    let mut private = public.clone();
    private.name = "private".into();
    private
        .headers
        .insert("Authorization".into(), "secret".into());
    let token = McpServer {
        name: "token".into(),
        url: Some("https://example.org/mcp?key=secret".into()),
        ..McpServer::default()
    };
    preferences.remember_servers(&[public.clone(), private, token]);
    assert!(preferences.matches("mcp_endpoints", &json!({"docs": public})));
    preferences.change_server(&McpMutation::Remove { previous: public });
    assert!(preferences.matches("mcp_endpoints", &json!({"docs": null})));
}
