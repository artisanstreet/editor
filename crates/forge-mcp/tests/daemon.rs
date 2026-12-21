use super::{Fixture, Value, json};
use artisan_api::daemon::ENABLED;
use forge_mcp::ToolSet as _;

async fn active() -> Fixture {
    let mut fixture = Fixture::new().await;
    let store = fixture.hub.store();
    store
        .set_setting(ENABLED.to_owned(), true.into())
        .await
        .unwrap();
    for index in [0, 2] {
        let id = store
            .thread(&fixture.threads[index])
            .await
            .unwrap()
            .unwrap()
            .project_id
            .conversation();
        test_support::wait::while_progressing(
            "the project's conversation",
            test_support::wait::LIVENESS,
            || store.head(),
            || async { store.thread(&id).await.unwrap() },
        )
        .await;
        fixture.threads.push(id);
    }
    fixture
}

async fn tool(fixture: &Fixture, index: usize, name: &str, args: Value) -> Value {
    serde_json::from_str(&fixture.ok(index, name, args).await).unwrap()
}

#[tokio::test]
async fn notes_can_be_edited_in_one_project_without_exposing_other_files() {
    let fixture = active().await;
    let name = "daemon_workspace";
    assert!(
        !fixture
            .mcp
            .tools_for(&fixture.threads[0])
            .iter()
            .any(|tool| tool.name == name)
    );
    for text in ["Original plan", "Update one"] {
        let written = tool(
            &fixture,
            3,
            name,
            json!({"action":"write","name":"release","text":text}),
        )
        .await;
        let file = written["response"]["path"].as_str().unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }
    let list = tool(&fixture, 4, name, json!({"action":"list"})).await;
    assert_eq!(list["response"]["notes"], json!([]));
    let read = tool(&fixture, 3, name, json!({"action":"read","name":"release"})).await;
    assert_eq!(read["response"]["text"], "Update one");
    for outside in ["../release", "a/b", "file:alternate", "foo\\bar", "file.md"] {
        let (failed, _) = fixture
            .call(3, name, json!({"action":"read","name":outside}))
            .await;
        assert!(failed);
    }
    #[cfg(unix)]
    {
        let folder = list["response"]["folder"].as_str().unwrap();
        let link = std::path::Path::new(folder).join("note-copy.md");
        std::os::unix::fs::symlink(read["response"]["path"].as_str().unwrap(), &link).unwrap();
        let (failed, _) = fixture
            .call(4, name, json!({"action":"read","name":"copy"}))
            .await;
        assert!(failed);
        tool(
            &fixture,
            4,
            name,
            json!({"action":"write","name":"copy","text":"New content"}),
        )
        .await;
        let check = tool(&fixture, 3, name, json!({"action":"read","name":"release"})).await;
        assert_eq!(check["response"]["text"], "Update one");
    }
}

#[tokio::test]
async fn reminders_are_scoped_idempotent_and_can_be_snoozed_and_cancelled() {
    let fixture = active().await;
    let name = "daemon_watch";
    for _ in 0..2 {
        let result = tool(
            &fixture,
            3,
            name,
            json!({"action":"tests","purpose":"Alert on failures"}),
        )
        .await;
        assert_eq!(result["watches"].as_object().unwrap().len(), 1);
    }
    let result = tool(
        &fixture,
        3,
        name,
        json!({"action":"remind","minutes":1,"purpose":"Retest"}),
    )
    .await;
    let watches = result["watches"].as_object().unwrap();
    assert_eq!(watches.len(), 2);
    let (id, watch) = watches
        .iter()
        .find(|(_, value)| value["purpose"] == "Retest")
        .unwrap();
    let (failed, _) = fixture
        .call(4, name, json!({"action":"remove","id":id}))
        .await;
    assert!(failed);
    let deferred = tool(
        &fixture,
        3,
        name,
        json!({"action":"defer","id":id,"minutes":90}),
    )
    .await;
    assert!(
        deferred["watches"][id]["condition"]["at"].as_i64().unwrap()
            > watch["condition"]["at"].as_i64().unwrap() + 5_000_000
    );
    let result = tool(&fixture, 3, name, json!({"action":"remove","id":id})).await;
    assert_eq!(result["watches"].as_object().unwrap().len(), 1);
    fixture
        .hub
        .store()
        .set_setting(ENABLED.to_owned(), false.into())
        .await
        .unwrap();
    let (failed, _) = fixture.call(3, name, json!({"action":"list"})).await;
    assert!(failed);
}
