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
fn core_accepts_every_setting_the_editor_shares_between_computers() {
    use artisan_account::network::fleet::{DEFAULT_ENGINE, PROMPT};
    let mut shared = Preferences::default();
    for decl in artisan_api::SETTINGS {
        let value = decl.default_value();
        decl.check(&value)
            .unwrap_or_else(|error| panic!("{} declares a default it refuses: {error}", decl.key));
        shared.record(decl.key, &value);
    }
    let mut choice = artisan_api::EngineConfig::new(EngineId::Codex);
    choice.model = Some("test-model".into());
    shared.record(DEFAULT_ENGINE, &json!(choice));
    shared.record(PROMPT, &json!("Keep changes small."));
    shared.remember_model(&choice);
    shared.remember_group(
        EngineId::Codex,
        &artisan_api::ModelGroup {
            name: "Older".into(),
            open: false,
        },
    );
    shared.remember_skills(&[]);
    shared.remember_servers(&[]);
    shared.complete_setup();
    let sent: std::collections::BTreeMap<String, String> =
        serde_json::from_value(serde_json::to_value(&shared).unwrap()).unwrap();
    let accepted: std::collections::BTreeSet<&str> = include_str!("fleet/keys_core_accepts.txt")
        .lines()
        .collect();
    let refused: Vec<&str> = sent
        .keys()
        .map(String::as_str)
        .filter(|key| !accepted.contains(key))
        .collect();
    assert!(
        refused.is_empty(),
        "Core refuses any write carrying {refused:?}, so these settings never reach the account's other computers. Add them to FleetPreferences in apps/core/src/contracts/v1.ts in the cloud repository, then to crates/artisan-account/tests/network/fleet/keys_core_accepts.txt here."
    );
}

#[test]
fn remote_preferences_cannot_change_approved_settings_or_forward_credentials() {
    let remote: Preferences = serde_json::from_value(json!({
        "theme":"\"dark\"",
        "codex_enabled":"true",
        "microphone":"\"remote device\"",
        "zoom":"175",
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
fn editing_a_damaged_model_map_keeps_valid_groups_and_unrelated_preferences() {
    let mut preferences: Preferences = serde_json::from_value(json!({
        (artisan_api::MODEL_CONFIGS_KEY): "{\"old\":{\"engine\":\"missing\"}}",
        (artisan_api::MODEL_GROUPS_KEY): "{\"codex\":{\"Older\":false}}",
        "theme": "\"dark\""
    }))
    .unwrap();
    let mut config = artisan_api::EngineConfig::new(EngineId::Claude);
    config.model = Some("new".into());
    preferences.remember_model(&config);
    let models = json!({(artisan_api::model_config_key(EngineId::Claude, "new")):config});
    assert!(preferences.matches(artisan_api::MODEL_CONFIGS_KEY, &models));
    assert!(preferences.matches(
        artisan_api::MODEL_GROUPS_KEY,
        &json!({"codex":{"Older":false}})
    ));
    assert!(preferences.matches("theme", &json!("dark")));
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

#[tokio::test]
async fn an_enrolled_reader_gets_the_selected_engine_without_the_editors_session() {
    use super::{CoreSessionClient, HeaderMap, SessionToken, StubServer, authorized};
    use artisan_account::{CoreMachineClient, MachineCredential, network::fleet::Update};
    use axum::routing::post;
    let saved = std::sync::Arc::new(std::sync::OnceLock::new());
    let output = std::sync::Arc::clone(&saved);
    let router = axum::Router::new().route(
        "/v1/config/fleet",
        post(move |headers: HeaderMap, body: String| async move {
            assert!(authorized(&headers));
            let update: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(update["initialize"], true);
            let state = json!({"revision":1,"preferences":update["preferences"]}).to_string();
            output.set(state.clone()).unwrap();
            state
        })
        .get(move |headers: HeaderMap| async move {
            assert_eq!(headers["X-AST-Machine"], "second");
            assert!(
                headers["authorization"]
                    .as_bytes()
                    .starts_with(b"AST-Machine ")
            );
            saved.get().unwrap().clone()
        }),
    );
    let server = StubServer::serve(router).await;
    let editor = CoreSessionClient::new(server.url()).unwrap();
    let machine = CoreMachineClient::new(
        server.url(),
        MachineCredential::new("account".into(), "second".into(), [17; 32]),
    )
    .unwrap();
    let mut preferences = Preferences::default();
    preferences.record("codex_enabled", &json!(true));
    preferences.record(
        "global_prompt",
        &json!("Use a test project.\nKeep changes small."),
    );
    let desktops = json!({
        "quality": "Balanced",
        "actual": true,
        "limit": "Fifty",
        "keyboard": "Custom",
        "bindings": [[{"code":38,"flags":2},{"code":40,"flags":8}]]
    });
    preferences.record(artisan_api::desktop::SETTINGS_KEY, &desktops);
    let update = Update {
        initialize: true,
        preferences,
    };
    let published = editor
        .fleet(
            &SessionToken::new("session".into()),
            artisan_account::network::fleet::FleetSync::Write(&update),
        )
        .await
        .unwrap();
    let restored = machine.fleet().await.unwrap();
    assert!(restored.preferences.selected(EngineId::Codex));
    assert_eq!(
        restored
            .preferences
            .values(SettingOwner::Editor)
            .collect::<Vec<_>>(),
        vec![(artisan_api::desktop::SETTINGS_KEY, desktops)]
    );
    assert_eq!(restored.preferences, published.preferences);
    assert_eq!(restored.preferences, update.preferences);
}

#[path = "fleet/outbox.rs"]
mod outbox;
