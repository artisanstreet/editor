use super::apply_launch_settings;
use artisan_api::{
    CustomizationScope, EngineId, MODEL_CUSTOMIZATIONS_KEY, Model, ModelAxis, ModelCustomization,
    SUBAGENT_LIMIT_KEY, model_customizations_value,
};
use forge_engines::Launch;
use forge_store::Store;

#[tokio::test]
async fn model_rules_follow_the_selected_model_and_launch_limits_change_between_turns() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let model = Model {
        id: "test".into(),
        ..Model::default()
    };
    let mut launch = Launch::default();
    for limit in [2, 4] {
        let rules = vec![ModelCustomization {
            name: format!("level {limit}"),
            scope: CustomizationScope::default(),
            axis: ModelAxis::Thinking,
            native_id: "high".into(),
            label: None,
            semantic: None,
            hidden: Some(true),
        }];
        store
            .set_setting(SUBAGENT_LIMIT_KEY.to_owned(), serde_json::json!(limit))
            .await
            .unwrap();
        store
            .set_setting(
                MODEL_CUSTOMIZATIONS_KEY.to_owned(),
                model_customizations_value(rules.clone()).unwrap(),
            )
            .await
            .unwrap();
        for engine in [EngineId::Codex, EngineId::Antigravity] {
            let mut configured = Launch::default();
            let reads = store.read_count();
            let loaded = apply_launch_settings(&store, engine, Some(&mut configured), Some(&model))
                .await
                .unwrap();
            assert_eq!(loaded, rules);
            assert_eq!(configured.subagent_limit.unwrap().get(), limit);
            assert_eq!(store.read_count() - reads, 1);
        }

        let unknown = apply_launch_settings(&store, EngineId::Codex, Some(&mut launch), None)
            .await
            .unwrap();
        assert!(unknown.is_empty());
        let isolated = apply_launch_settings(&store, EngineId::Codex, None, Some(&model))
            .await
            .unwrap();
        assert_eq!(isolated, rules);
    }
}
