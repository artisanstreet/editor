use forge_store::{SETTINGS_BYTES, SettingFailure, Store, WriteFailure};

#[tokio::test]
async fn sync_reads_the_prompt_and_explicit_nulls_without_inventing_missing_settings() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .save_prompt_version(0, "Keep replies short.".into())
        .await
        .unwrap()
        .unwrap();
    store
        .set_setting(
            artisan_api::SUBAGENT_LIMIT_KEY.into(),
            serde_json::Value::Null,
        )
        .await
        .unwrap();

    let before = store.read_count();
    let settings = store
        .settings(&[
            artisan_api::SUBAGENT_LIMIT_KEY,
            artisan_api::THREAD_RETENTION_DAYS_KEY,
            "global_prompt",
        ])
        .await
        .unwrap();
    assert_eq!(
        settings,
        std::collections::BTreeMap::from([
            (
                artisan_api::SUBAGENT_LIMIT_KEY.into(),
                serde_json::Value::Null
            ),
            (
                "global_prompt".into(),
                serde_json::json!("Keep replies short.")
            ),
        ]),
        "only the requested values that were saved should sync, excluding the prompt version"
    );
    assert_eq!(store.read_count() - before, 1, "one read for all keys");
}

#[tokio::test]
async fn a_prompt_taken_over_before_the_first_save_can_be_edited_but_not_overwritten_by_a_stale_copy()
 {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    assert!(store.prompt_snapshot().await.unwrap().text.is_none());
    store
        .set_setting_if_absent("global_prompt".into(), "Existing instructions".into())
        .await
        .unwrap();
    let imported = store.prompt_snapshot().await.unwrap();
    assert_eq!(imported.text.as_deref(), Some("Existing instructions"));
    assert_eq!(imported.version, 0);
    let saved = store
        .save_prompt_version(imported.version, String::new())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .save_prompt_version(imported.version, "Stale edit".into())
            .await
            .unwrap(),
        Err(saved)
    );
    let current = store.prompt_snapshot().await.unwrap();
    assert_eq!(current.version, saved);
    assert_eq!(current.text.as_deref(), Some(""));
}

#[tokio::test]
async fn a_damaged_value_only_breaks_reads_that_need_it_and_names_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .set_setting("suggestions".into(), serde_json::Value::Bool(true))
        .await
        .unwrap();
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .execute(include_str!("store/legacy_default_config.sql"), ["{"])
        .unwrap();

    let intact = store.settings(&["suggestions"]).await.unwrap();
    assert_eq!(intact["suggestions"], true);
    for keys in [
        ["suggestions", "default_engine_config"],
        ["default_engine_config", "suggestions"],
    ] {
        let error = store.setting_pair::<bool, bool>(keys).await.unwrap_err();
        assert!(matches!(
            error, forge_store::ReadSettingsError::Decode { key, .. } if key == "default_engine_config"
        ));
    }
    let error = store
        .settings(&["suggestions", "default_engine_config"])
        .await
        .unwrap_err();
    assert!(matches!(
        error, forge_store::ReadSettingsError::Decode { key, .. } if key == "default_engine_config"
    ));
    store
        .state()
        .await
        .expect_err("a workspace snapshot cannot skip a damaged value");
}

#[tokio::test]
async fn a_failed_settings_group_leaves_no_partial_edits_or_events() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let before = store.head();
    let error = store
        .set_settings(vec![
            ("suggestions".into(), false.into()),
            (
                artisan_api::MODEL_CUSTOMIZATIONS_KEY.into(),
                serde_json::json!({"version":2,"rules":[]}),
            ),
        ])
        .await
        .unwrap_err();
    assert!(matches!(*error.cause, SettingFailure::Customizations(_)));
    assert_eq!(store.head(), before);
    assert!(store.setting("suggestions").await.unwrap().is_none());
}

#[tokio::test]
async fn a_settings_group_counts_every_insert_and_releases_space_after_a_shrink() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let budget = usize::try_from(SETTINGS_BYTES).unwrap();
    store
        .set_setting("reserved".into(), "x".repeat(budget - 14).into())
        .await
        .unwrap();
    let first = ("first".to_owned(), serde_json::json!("abc"));
    let second = ("second".to_owned(), serde_json::json!("def"));
    let error = store
        .set_settings(vec![
            first.clone(),
            second.clone(),
            ("third".into(), "ghi".into()),
        ])
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause,SettingFailure::Write(WriteFailure::SettingsFull{key,..}) if key=="third")
    );
    assert!(store.setting("first").await.unwrap().is_none());
    store
        .set_settings(vec![
            first,
            second,
            ("first".into(), "a".into()),
            ("third".into(), "gh".into()),
        ])
        .await
        .unwrap();
    assert_eq!(store.setting("third").await.unwrap(), Some("gh".into()));
    let error = store
        .set_setting("extra".into(), true.into())
        .await
        .unwrap_err();
    assert!(matches!(
        *error.cause,
        SettingFailure::Write(WriteFailure::SettingsFull { .. })
    ));
}

#[tokio::test]
async fn replacing_a_padded_setting_frees_the_space_its_old_encoding_used() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let padded = r#"    {"engine":"codex"}"#;
    let budget = usize::try_from(SETTINGS_BYTES).unwrap();
    store
        .set_setting(
            "reserved".into(),
            "x".repeat(budget - padded.len() - 2).into(),
        )
        .await
        .unwrap();
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .execute(include_str!("store/legacy_default_config.sql"), [padded])
        .unwrap();
    let replacement = (
        "default_engine_config".to_owned(),
        serde_json::json!({"engine":"claude"}),
    );
    store
        .set_settings(vec![replacement.clone(), ("last".into(), "a".into())])
        .await
        .unwrap();
    assert_eq!(
        store.setting("default_engine_config").await.unwrap(),
        Some(replacement.1)
    );
    let full = store
        .set_setting("last".into(), "ab".into())
        .await
        .unwrap_err();
    assert!(matches!(
        *full.cause,
        SettingFailure::Write(WriteFailure::SettingsFull { .. })
    ));
    assert_eq!(store.setting("last").await.unwrap(), Some("a".into()));
}

#[tokio::test]
async fn a_setting_that_would_overflow_the_settings_budget_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let bytes = usize::try_from(SETTINGS_BYTES / 2).unwrap();
    let half = serde_json::Value::String("🧵".repeat(bytes / "🧵".len()));
    store
        .set_setting("first".into(), half.clone())
        .await
        .unwrap();
    let error = store
        .set_setting("second".into(), half.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(
            *error.cause,
            SettingFailure::Write(WriteFailure::SettingsFull { .. })
        ),
        "{error:?}"
    );
    let state = store.state().await.unwrap();
    assert!(state.settings.contains_key("first"));
    assert!(
        !state.settings.contains_key("second"),
        "a refused setting is not saved"
    );
    store
        .set_setting("first".into(), serde_json::Value::Bool(true))
        .await
        .unwrap();
    store.set_setting("second".into(), half).await.unwrap();
}

#[tokio::test]
async fn opening_a_model_group_repairs_a_groups_setting_that_is_not_an_object() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .set_setting(
            artisan_api::MODEL_GROUPS_KEY.into(),
            serde_json::Value::String("damaged".into()),
        )
        .await
        .unwrap();
    store
        .set_model_group(
            artisan_api::EngineId::Claude,
            artisan_api::ModelGroup {
                name: "Opus".into(),
                open: true,
            },
        )
        .await
        .expect("the group is saved over the damaged setting");
    assert_eq!(
        store.setting(artisan_api::MODEL_GROUPS_KEY).await.unwrap(),
        Some(serde_json::json!({"claude": {"Opus": true}}))
    );
}

#[tokio::test]
async fn choosing_a_model_repairs_remembered_configs_that_are_not_an_object() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    for key in [
        artisan_api::MODEL_CONFIGS_KEY,
        artisan_api::HARNESS_CONFIGS_KEY,
    ] {
        store
            .set_setting(key.into(), serde_json::json!(["damaged"]))
            .await
            .unwrap();
    }
    let model = artisan_api::Model {
        id: "opus".into(),
        ..artisan_api::Model::default()
    };
    store
        .set_model_config(
            artisan_api::EngineConfig::new(artisan_api::EngineId::Claude),
            &model,
        )
        .await
        .expect("the model's config is remembered over the damaged settings");
    let remembered = store
        .setting(artisan_api::MODEL_CONFIGS_KEY)
        .await
        .unwrap()
        .expect("the configs are saved");
    let configs: std::collections::BTreeMap<String, artisan_api::EngineConfig> =
        serde_json::from_value(remembered.clone()).unwrap();
    assert!(
        artisan_api::saved_model_config(&configs, artisan_api::EngineId::Claude, "opus").is_some(),
        "{remembered}"
    );
}

#[tokio::test]
async fn setup_changes_access_without_discarding_the_chosen_model_or_its_tuning() {
    use artisan_api::{EngineId, Model, Permissions};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let model = Model {
        id: "opus".to_owned(),
        efforts: vec!["low".to_owned(), "high".to_owned()],
        ..Model::default()
    };
    let mut config = store
        .set_default_model(EngineId::Claude, model.clone())
        .await
        .unwrap();
    config.effort = Some("high".to_owned());
    store
        .set_model_config(config.clone(), &model)
        .await
        .unwrap();
    let fresh = store
        .set_default_access(EngineId::Codex, Permissions::Auto)
        .await
        .unwrap();
    assert_eq!(fresh.engine, EngineId::Codex);
    assert_eq!(fresh.model, None);
    config.permissions = Permissions::Full;
    let restored = store
        .set_default_access(EngineId::Claude, Permissions::Full)
        .await
        .unwrap();
    assert_eq!(restored, config);
    assert_eq!(
        store
            .set_default_model(EngineId::Claude, model)
            .await
            .unwrap(),
        config
    );
}

#[tokio::test]
async fn choosing_a_model_uses_its_remembered_config_and_keeps_one_this_forge_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut opus = artisan_api::EngineConfig::new(artisan_api::EngineId::Claude);
    opus.model = Some("opus".into());
    opus.permissions = artisan_api::Permissions::Full;
    let unreadable = serde_json::json!({"engine": "a-newer-engine", "model": "x"});
    let other =
        serde_json::json!({"engine":"claude", "model":"other", "options":{"nested":[1,2,3]}});
    store
        .set_setting(
            artisan_api::MODEL_CONFIGS_KEY.into(),
            serde_json::json!({
                "claude/opus": serde_json::to_value(&opus).unwrap(),
                "a-legacy-key": {"engine":"claude","model":"opus","permissions":"auto"},
                "claude/other": other.clone(),
                "a-newer-engine/x": unreadable.clone(),
            }),
        )
        .await
        .unwrap();

    let chosen = store
        .set_default_model(
            artisan_api::EngineId::Claude,
            artisan_api::Model {
                id: "opus".into(),
                ..artisan_api::Model::default()
            },
        )
        .await
        .expect("choose the default model");

    assert_eq!(chosen.permissions, artisan_api::Permissions::Full);
    let remembered = store
        .setting(artisan_api::MODEL_CONFIGS_KEY)
        .await
        .unwrap()
        .expect("the configs are saved");
    assert_eq!(remembered["a-newer-engine/x"], unreadable);
    assert_eq!(remembered["claude/other"], other);
    assert_eq!(remembered["claude/opus"]["model"], "opus");
    assert!(remembered.get("a-legacy-key").is_none());
}

#[tokio::test]
async fn choosing_a_model_keeps_its_remembered_config_that_this_forge_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let newer = serde_json::json!({
        "engine": "claude",
        "model": "opus",
        "effort": null,
        "permissions": "a-newer-permission-mode",
    });
    store
        .set_setting(
            artisan_api::MODEL_CONFIGS_KEY.into(),
            serde_json::json!({ "claude/opus": newer.clone() }),
        )
        .await
        .unwrap();

    store
        .set_model_config(
            artisan_api::EngineConfig::new(artisan_api::EngineId::Claude),
            &artisan_api::Model {
                id: "opus".into(),
                ..artisan_api::Model::default()
            },
        )
        .await
        .expect("the choice applies even though it isn't remembered");

    let remembered = store
        .setting(artisan_api::MODEL_CONFIGS_KEY)
        .await
        .unwrap()
        .expect("the configs are still saved");
    assert_eq!(
        remembered["claude/opus"], newer,
        "the config a newer Forge remembered for this model is not overwritten"
    );
}

#[tokio::test]
async fn a_snapshot_covers_every_setting_it_holds_with_its_head() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .set_setting("suggestions".into(), serde_json::Value::Bool(true))
        .await
        .unwrap();
    let other_writer = Store::join(dir.path()).unwrap();
    let committed_elsewhere = other_writer
        .set_setting("suggestions".into(), serde_json::Value::Bool(false))
        .await
        .unwrap();
    let state = store.state().await.unwrap();
    assert_eq!(
        state.settings.get("suggestions"),
        Some(&serde_json::Value::Bool(false)),
        "the snapshot reads the newest value"
    );
    assert_eq!(
        state.head, committed_elsewhere,
        "the snapshot's head is read with its settings, so a client resuming from it does not replace the value with an older acknowledgement"
    );
}

#[tokio::test]
async fn prompt_snapshots_pair_every_revision_with_the_text_that_was_saved() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let initial = store.prompt_snapshot().await.unwrap();
    assert_eq!((initial.text, initial.version), (None, 0));
    let write = async {
        for revision in 1..=24 {
            store
                .save_prompt_version(revision - 1, revision.to_string())
                .await
                .unwrap()
                .unwrap();
        }
    };
    let read = async {
        for _ in 0..24 {
            let snapshot = store.prompt_snapshot().await.unwrap();
            assert_eq!(
                snapshot.text,
                (snapshot.version > 0).then(|| snapshot.version.to_string())
            );
        }
    };
    tokio::join!(write, read);
    let saved = store.prompt_snapshot().await.unwrap();
    assert_eq!((saved.text, saved.version), (Some("24".into()), 24));
}

#[tokio::test]
async fn sync_removals_distinguish_missing_entries_from_null_and_preserve_other_models() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let key = artisan_api::MODEL_CONFIGS_KEY;
    let kept = serde_json::json!({"model": "opus"});
    store
        .set_setting(
            key.into(),
            serde_json::json!({"opus": kept, "retired": null}),
        )
        .await
        .unwrap();
    let before = store.head();
    store
        .set_map_entry(key, "opus".into(), Some(kept.clone()))
        .await
        .unwrap();
    store
        .set_map_entry(key, "absent".into(), None)
        .await
        .unwrap();
    assert_eq!(store.head(), before);
    store
        .set_map_entry(key, "retired".into(), None)
        .await
        .unwrap();
    assert_eq!(
        store.setting(key).await.unwrap(),
        Some(serde_json::json!({"opus": kept}))
    );
    store
        .set_setting(key.into(), serde_json::Value::Null)
        .await
        .unwrap();
    store
        .set_map_entry(key, "absent".into(), None)
        .await
        .unwrap();
    assert_eq!(
        store.setting(key).await.unwrap(),
        Some(serde_json::json!({}))
    );
}

#[tokio::test]
async fn sync_reads_only_selected_settings_and_active_repositories() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut active = Vec::new();
    for path in ["/work/z", "/work/old", "/work/a"] {
        let project = store
            .create_project(artisan_api::CreateProject {
                id: artisan_api::ProjectId::new(),
                path: path.to_owned(),
                name: None,
            })
            .await
            .unwrap();
        if path == "/work/old" {
            store.remove_project(&project.id).await.unwrap().unwrap();
        } else {
            active.push(project);
        }
    }
    store
        .set_setting("suggestions".into(), false.into())
        .await
        .unwrap();
    store
        .set_setting("subagent_limit".into(), serde_json::Value::Null)
        .await
        .unwrap();
    let snapshot = store
        .sync_settings(
            &["subagent_limit", "global_prompt"],
            forge_store::SyncProjects::All,
        )
        .await
        .unwrap();
    let forge_store::SyncMemories::Discover(projects) = snapshot.memories else {
        panic!("full discovery needs active projects even without memories");
    };
    assert_eq!(projects, active);
    assert_eq!(
        snapshot.values,
        std::collections::BTreeMap::from([("subagent_limit".to_owned(), serde_json::Value::Null)])
    );

    for name in ["build", "deploy"] {
        let memory = forge_store::memories::NewMemory::new(
            forge_store::memories::MemoryScope::Project(active[1].id.clone()),
            name,
            forge_store::memories::MemoryKind::Project,
            "project instruction",
            "ask first",
        )
        .unwrap();
        store.remember(memory).await.unwrap();
    }
    let scoped = store
        .sync_settings(&["subagent_limit"], forge_store::SyncProjects::WithMemories)
        .await
        .unwrap();
    let forge_store::SyncMemories::Discover(projects) = scoped.memories else {
        panic!("a project with memories needs discovery");
    };
    assert_eq!(projects, active[1..]);
    assert_eq!(scoped.values, snapshot.values);

    store.remove_project(&active[1].id).await.unwrap().unwrap();
    let global = forge_store::memories::NewMemory::new(
        forge_store::memories::MemoryScope::Global,
        "deploy",
        forge_store::memories::MemoryKind::Feedback,
        "shared instruction",
        "globally visible",
    )
    .unwrap();
    store.remember(global).await.unwrap();
    let idle = store
        .sync_settings(&["subagent_limit"], forge_store::SyncProjects::WithMemories)
        .await
        .unwrap();
    let forge_store::SyncMemories::Ready(memories) = idle.memories else {
        panic!("the removed project should not need discovery");
    };
    assert_eq!(memories.len(), 1);
    assert_eq!(
        memories[0].entry.scope,
        forge_store::memories::MemoryScope::Global
    );
    assert_eq!(memories[0].entry.name.as_str(), "deploy");
    assert_eq!(memories[0].body, "globally visible");
    assert_eq!(idle.values, snapshot.values);
}
