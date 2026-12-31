use super::super::{WAIT, listening, parked_in, project_thread};
use super::gateway;
use crate::routes::App;
use artisan_api::{Answer, Decision, EngineId, ItemId, SendMessage, Steer, ThreadId};
use forge_browser::{BrowserMcp, Peers};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use test_support::browser::ExtensionStandIn;

const NO_ANSWER: Duration = Duration::from_secs(61);

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reply {
    Ok(Value),
    Error { kind: String, message: String },
    NoAnswer,
}

pub(super) fn tools(desktop: &App) -> BrowserMcp {
    BrowserMcp::new(
        desktop.hub.clone(),
        Peers::new(
            forge_mcp::machines::Machines::Unenrolled,
            desktop.browsers.clone(),
        ),
    )
}

async fn approve_in_fixture(hub: &forge_runs::Hub) {
    let mut events = hub.store().subscribe();
    loop {
        if let Some(card) = hub.store().items_awaiting_user().await.unwrap().first() {
            hub.answer(
                &card.id,
                Answer::Approval {
                    decision: Decision::AllowOnce,
                },
            )
            .await
            .unwrap();
            break;
        }
        events.recv().await.unwrap();
    }
}

async fn respond(extension: &mut ExtensionStandIn, hub: &forge_runs::Hub, reply: Reply) {
    let mut frame = extension.hear().await;
    if matches!(reply, Reply::NoAnswer) {
        assert_eq!(frame["command"]["op"], "screenshot");
        tokio::time::pause();
        tokio::time::advance(NO_ANSWER).await;
        tokio::time::resume();
        return;
    }
    if frame["command"]["op"] == "locate" {
        extension
            .say(json!({
                "type":"result","id":frame["id"],
                "ok":{"url":"https://fixture.invalid/","document":"page"}
            }))
            .await;
        approve_in_fixture(hub).await;
        frame = extension.hear().await;
        assert_eq!(frame["command"]["op"], "eval");
    }
    let mut result = json!(reply);
    result["type"] = json!("result");
    result["id"] = frame["id"].clone();
    extension.say(result).await;
}

pub(super) async fn call(name: String, arguments: Value, reply: Reply) -> Value {
    if matches!(reply, Reply::NoAnswer) {
        return tokio::task::spawn_blocking(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    tokio::time::timeout(WAIT + NO_ANSWER, exchange(name, arguments, reply))
                        .await
                        .expect("the screenshot must time out within the simulated minute")
                })
        })
        .await
        .unwrap();
    }
    exchange(name, arguments, reply).await
}

async fn exchange(name: String, arguments: Value, reply: Reply) -> Value {
    let local = tempfile::tempdir().unwrap();
    let (desktop, mut running) = parked_in(local.path());
    let _shutdown = desktop.hub.shutdown_on_drop();
    let _listener = desktop.shutdown.clone().drop_guard();
    let thread = ThreadId::from("caller");
    project_thread(
        &desktop,
        EngineId::Claude,
        &thread,
        &local.path().display().to_string(),
    )
    .await;
    desktop
        .hub
        .send_message(
            &thread,
            SendMessage {
                draft: None,
                id: ItemId::new(),
                text: "Read the preview".to_owned(),
                images: Vec::new(),
                config: None,
                steer: Steer::Queue,
            },
        )
        .await
        .unwrap();
    running.recv().await.unwrap();
    let address = listening(&desktop).await;
    let code = desktop.browsers.pair_code().await.unwrap().code;
    let mut extension = ExtensionStandIn::pair(&address, &code, "Test browser").await;
    let set = tools(&desktop);
    let caller = gateway(&thread);
    let request = forge_mcp::server::handle(
        &set,
        &caller,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    );
    tokio::pin!(request);
    tokio::select! {
        result = &mut request => result.unwrap(),
        () = respond(&mut extension, &desktop.hub, reply) => request.await.unwrap(),
    }
}
