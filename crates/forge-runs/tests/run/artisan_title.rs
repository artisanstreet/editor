use super::*;
use artisan_api::{CreateProject, CreateThread, ProjectId, fallback_agent_name};

#[tokio::test]
async fn artisan_titles_resolve_agent_items_once_in_request_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: dir.path().display().to_string(),
            name: None,
        })
        .await
        .unwrap();
    let parent = CreateThread {
        id: "parent".into(),
        project_id: project.id,
        config: EngineConfig::new(EngineId::Claude),
        title: None,
        parent_thread_id: None,
        spawned_by: None,
    };
    store.create_thread(parent.clone()).await.unwrap();
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .execute_batch(include_str!("artisan_title.sql"))
        .unwrap();
    store
        .create_thread(CreateThread {
            id: "child".into(),
            parent_thread_id: Some(parent.id),
            spawned_by: Some("a".into()),
            ..parent
        })
        .await
        .unwrap();

    let before = store.read_count();
    let input = r#"{"agents":["z",null,"missing","message","child","a","legacy","z"]}"#;
    let title = artisan_title(&store, input).await.unwrap();
    let fallback = fallback_agent_name("legacy");
    assert_eq!(title, Some(format!("Zoe, Ada, {fallback}, Zoe")));
    assert_eq!(
        store.read_count() - before,
        1,
        "one read for the agent list"
    );

    for (input, expected) in [
        (
            r#"{"thread":"parent","agent":"a","agents":["z"]}"#,
            Some("an untitled thread"),
        ),
        (r#"{"thread":"missing","agents":["z","a"]}"#, None),
        (r#"{"agent":"a","agents":["z","a"]}"#, Some("Ada")),
        (r#"{"agent":"missing","agents":["z","a"]}"#, None),
        (r#"{"agents":[null,"legacy"]}"#, Some(fallback)),
        (r#"{"agents":["child","message","missing"]}"#, None),
    ] {
        assert_eq!(
            artisan_title(&store, input).await.unwrap().as_deref(),
            expected,
            "{input}"
        );
    }
    let before = store.read_count();
    assert_eq!(
        artisan_title(&store, r#"{"agents":[null,1]}"#)
            .await
            .unwrap(),
        None
    );
    assert_eq!(store.read_count(), before, "no ids to look up");

    let error = artisan_title(&store, r#"{"agents":["z","broken"]}"#)
        .await
        .expect_err("corrupt items must fail the title lookup");
    assert!(matches!(error, ApplyError::AgentLabels(_)), "{error:?}");
}
