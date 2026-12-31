use super::*;
use crate::relay::relay_tests::{
    CONNECTED, DESKTOP, DESKTOP_SECRET, TwoMachines, quiet_side_queries, two_machines,
};
use crate::relay::tests::{ACCOUNT, MACHINE, app_in, test_app};
use test_support::replay::ReplayingEngine;

async fn ask(machines: &TwoMachines, connection: &str, message: Value) -> Option<Value> {
    let door = Door {
        core: crate::core::CoreClient::new(machines.core.url()).unwrap(),
        app: crate::routes::App {
            machines: machines.reach.clone(),
            ..machines.desktop.clone()
        },
        account: ACCOUNT.to_owned(),
        machine: DESKTOP.to_owned(),
        secret: DESKTOP_SECRET,
    };
    let answered = answer(door, "call-1".to_owned(), connection.to_owned(), message).await;
    assert_eq!(answered.id, "call-1");
    answered.message
}

async fn tool(machines: &TwoMachines, name: &str, arguments: Value) -> Value {
    ask(
        machines,
        CONNECTED,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
    )
    .await
    .unwrap()["result"]
        .clone()
}

async fn told(machines: &TwoMachines, name: &str, arguments: Value) -> Value {
    let result = tool(machines, name, arguments).await;
    assert_ne!(result["isError"], true, "{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn computers() -> TwoMachines {
    two_machines(test_app(), EngineId::Codex, ThreadId::new()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_app_hands_a_task_to_another_computer_and_gets_the_reply() {
    let dir = tempfile::tempdir().unwrap();
    let engine = ReplayingEngine::install(dir.path(), "replay_engine", EngineId::Claude, "reply");
    let mini = app_in(dir.path().to_owned());
    quiet_side_queries(&mini).await;
    let machines = two_machines((dir, mini), EngineId::Claude, ThreadId::new()).await;

    let created = told(
        &machines,
        "create_thread",
        json!({"host": "mac mini", "project": "editor", "harness": "claude", "prompt": "Say hello"}),
    )
    .await;
    let link = created["thread"].as_str().unwrap();
    assert!(
        link.starts_with(&format!("artisan://thread/{MACHINE}/")),
        "{link}"
    );
    let finished = told(&machines, "wait_for_thread", json!({"thread": link})).await;

    assert_eq!(
        (&finished["state"], &finished["reply"]),
        (&json!("done"), &json!("Hello from the replay."))
    );
    let read = tool(&machines, "read_thread", json!({"thread": link})).await;
    let transcript = read["content"][0]["text"].as_str().unwrap();
    assert!(
        transcript.contains("Say hello") && transcript.contains("Hello from the replay."),
        "{transcript}"
    );
    assert_eq!(engine.launches(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_the_user_disconnected_can_no_longer_use_the_tools() {
    let machines = computers().await;
    let list = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"});

    let connected = ask(&machines, CONNECTED, list.clone()).await.unwrap();
    let disconnected = ask(&machines, "app_gone", list).await.unwrap();

    assert!(!connected["result"]["tools"].as_array().unwrap().is_empty());
    assert_eq!(disconnected["id"], 3);
    assert_eq!(disconnected["error"]["code"], -32001);
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_are_listed_across_computers_without_the_agents_they_started() {
    let machines = computers().await;
    let on_the_mini = |title: &str, parent: Option<ThreadId>| {
        machines.mini.hub.store().create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: machines.mini_project.clone(),
            config: EngineConfig::new(EngineId::Codex),
            title: Some(title.to_owned()),
            parent_thread_id: parent,
            spawned_by: None,
        })
    };
    let build = on_the_mini("Build on the Mac", None).await.unwrap();
    on_the_mini("Look into the linker", Some(build.id.clone()))
        .await
        .unwrap();

    let listed = told(&machines, "list_threads", json!({"project": "editor"})).await;

    let mut found: Vec<_> = listed["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["title"].as_str().unwrap(),
                row["thread"].as_str().unwrap(),
            )
        })
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            (
                "Build on the Mac",
                format!("artisan://thread/{MACHINE}/{}", build.id).as_str()
            ),
            (
                "Plan the release",
                format!("artisan://thread/{DESKTOP}/{}", machines.caller).as_str()
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_that_is_off_is_named_and_does_not_hide_the_others() {
    let machines = computers().await;
    machines.unplug_the_mini();

    let listed = told(&machines, "list_projects", json!({})).await;

    assert_eq!(listed["unreachable_hosts"], json!(["Mac mini"]));
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);
    assert_eq!(listed["projects"][0]["host"], "desktop");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_without_a_computer_is_refused_when_there_are_several() {
    let machines = computers().await;

    let refused = tool(
        &machines,
        "create_thread",
        json!({"project": "editor", "prompt": "Say hello"}),
    )
    .await;

    assert_eq!(refused["isError"], true);
    let message = refused["content"][0]["text"].as_str().unwrap();
    assert!(message.contains("`host`"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_app_cannot_read_memories_while_they_are_off() {
    let machines = computers().await;
    let offers_recall = async || {
        let listed = ask(
            &machines,
            CONNECTED,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        )
        .await
        .unwrap();
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "recall")
    };
    assert!(offers_recall().await);
    assert_ne!(tool(&machines, "recall", json!({})).await["isError"], true);

    machines
        .desktop
        .hub
        .store()
        .set_setting(artisan_api::MEMORIES_KEY.to_owned(), json!(false))
        .await
        .unwrap();
    assert!(!offers_recall().await);
    let refused = tool(&machines, "recall", json!({})).await;
    assert_eq!(refused["isError"], true);
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("turned memories off"),
        "{refused}"
    );
}
