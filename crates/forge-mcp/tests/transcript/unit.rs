#[test]
fn times_read_as_utc_dates() {
    assert_eq!(super::time(0).to_string(), "1970-01-01 00:00 UTC");
    assert_eq!(
        super::time(1_792_066_918_056).to_string(),
        "2026-10-15 12:21 UTC"
    );
}

#[tokio::test]
async fn a_preview_omits_the_entire_split_character_without_fetching_it_again() {
    use artisan_api::{
        CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
        Status, ThreadId,
    };
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(directory.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: directory.path().display().to_string(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            title: None,
            config: EngineConfig::new(EngineId::Claude),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    for (whole, limit) in [(false, super::CLIPPED), (true, super::WHOLE)] {
        let prefix = "a".repeat(limit - 1);
        let text = format!("{prefix}🐈{}", "後".repeat(6000));
        let item = store
            .upsert_item(forge_store::NewItem {
                id: ItemId::new(),
                thread_id: thread.id.clone(),
                parent_id: None,
                run_id: None,
                native_id: None,
                status: Status::Done,
                kind: ItemKind::AssistantMessage {
                    text: text.into(),
                    phase: Phase::Final,
                },
            })
            .await
            .unwrap();
        let options = super::Options {
            whole,
            output: true,
        };
        let before = store.read_count();
        let shown = super::render(&store, &[item], &options, String::new())
            .await
            .unwrap();
        assert!(shown.contains(&format!("{prefix}\n\n_18004 more bytes")));
        assert_eq!(store.read_count() - before, 1);
    }
}

#[tokio::test]
async fn an_agent_reading_a_thread_is_told_which_item_lacks_its_text_instead_of_seeing_part_of_it()
{
    let directory = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(&directory.path().join("store")).unwrap();
    let whole = artisan_api::Item {
        id: "call".into(),
        thread_id: "thread".into(),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: artisan_api::Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: artisan_api::ItemKind::Tool {
            tool: artisan_api::ToolKind::Shell {
                command: "make\nmake test".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: Some(artisan_api::Output::from_text("ok")),
            exit_code: Some(0),
            approval: None,
        },
    };
    let options = super::Options {
        whole: true,
        output: true,
    };
    let text = super::render(
        &store,
        std::slice::from_ref(&whole),
        &options,
        String::new(),
    )
    .await
    .unwrap();
    assert!(text.contains("make test"), "{text}");
    let error = super::render(&store, &[whole.for_transcript()], &options, String::new())
        .await
        .unwrap_err();
    assert!(
        matches!(&error.source, super::ResolveError::Elided(elided) if elided.item == whole.id),
        "{error:?}"
    );
}
