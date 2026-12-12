use artisan_api::{ContextWindow, EngineConfig, EngineId, MODEL_CUSTOMIZATIONS_KEY, Model};
use forge_store::Store;
use serde_json::json;

#[tokio::test]
async fn custom_compaction_survives_persistence_and_invalid_customizations_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let rules = json!({"version":1,"rules":[{
        "name":"Smaller working conversation", "scope":{"harness":"claude","model":"claude-test"},
        "axis":"compaction", "native_id":"250000", "label":null, "semantic":null, "hidden":null
    }]});
    store
        .set_setting(MODEL_CUSTOMIZATIONS_KEY.into(), rules.clone())
        .await
        .unwrap();
    let model = Model {
        id: "claude-test".into(),
        context_window: Some(1_000_000),
        context_windows: vec![ContextWindow {
            tokens: 1_000_000,
            override_tokens: None,
        }],
        ..Model::default()
    };
    let mut requested = EngineConfig {
        model: Some(model.id.clone()),
        ..EngineConfig::new(EngineId::Claude)
    };
    requested
        .options
        .insert("compaction_window".into(), 250_000.into());
    let saved = store
        .set_model_config(requested.clone(), &model)
        .await
        .unwrap();
    assert_eq!(saved, requested);
    store
        .set_setting(
            MODEL_CUSTOMIZATIONS_KEY.into(),
            json!({"version":99,"rules":[]}),
        )
        .await
        .expect_err("an unknown customization version is refused");
    assert_eq!(
        store.setting(MODEL_CUSTOMIZATIONS_KEY).await.unwrap(),
        Some(rules)
    );
}

#[tokio::test]
async fn saving_default_does_not_pin_a_reported_effort_or_variant() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let model = Model {
        id: "gpt-test".into(),
        efforts: vec!["medium".into(), "high".into()],
        default_effort: Some("medium".into()),
        ..Model::default()
    };
    let requested = EngineConfig::new(EngineId::Codex);
    let saved = store.set_model_config(requested, &model).await.unwrap();
    assert_eq!(saved.effort, None);
    let setting = store
        .setting(artisan_api::MODEL_CONFIGS_KEY)
        .await
        .unwrap()
        .unwrap();
    let remembered: std::collections::BTreeMap<String, EngineConfig> =
        serde_json::from_value(setting).unwrap();
    let restored =
        artisan_api::saved_model_config(&remembered, EngineId::Codex, &model.id).unwrap();
    assert_eq!(restored.effort, None);
}

#[tokio::test]
async fn persistent_replaces_a_saved_fixed_effort_without_resetting_context() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let model = Model {
        id: "astra".into(),
        efforts: vec!["xhigh".into(), "persistent".into()],
        context_windows: vec![ContextWindow {
            tokens: 872_000,
            override_tokens: Some(872_000),
        }],
        ..Model::default()
    };
    let mut config = EngineConfig {
        model: Some(model.id.clone()),
        effort: Some("xhigh".into()),
        ..EngineConfig::new(EngineId::Codex)
    };
    config
        .options
        .insert("context_window".into(), json!(872_000));
    store
        .set_model_config(config.clone(), &model)
        .await
        .unwrap();
    config.effort = Some("persistent".into());
    store
        .set_model_config(config.clone(), &model)
        .await
        .unwrap();
    let saved = store
        .setting(artisan_api::MODEL_CONFIGS_KEY)
        .await
        .unwrap()
        .unwrap();
    let remembered = serde_json::from_value(saved).unwrap();
    let restored =
        artisan_api::saved_model_config(&remembered, EngineId::Codex, &model.id).unwrap();
    assert_eq!(restored.effort, config.effort);
    assert_eq!(restored.context_window_override(), Some(872_000));
}
