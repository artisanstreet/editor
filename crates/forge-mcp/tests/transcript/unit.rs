#[test]
fn times_read_as_utc_dates() {
    assert_eq!(super::time(0), "1970-01-01 00:00 UTC");
    assert_eq!(super::time(1_792_066_918_056), "2026-10-15 12:21 UTC");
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
    let text = super::render(&store, std::slice::from_ref(&whole), &options)
        .await
        .unwrap();
    assert!(text.contains("make test"), "{text}");
    let error = super::render(&store, &[whole.for_transcript()], &options)
        .await
        .unwrap_err();
    assert!(
        matches!(&error.source, super::ResolveError::Elided(elided) if elided.item == whole.id),
        "{error:?}"
    );
}
