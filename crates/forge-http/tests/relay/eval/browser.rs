use super::super::linked_machines;
use super::{TwoMachines, app_in, gateway};
use artisan_api::{Answer, Decision, EngineId, ItemId, SendMessage, Steer, ThreadId};
use forge_browser::{BrowserMcp, Peers};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use test_support::browser::ExtensionStandIn;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reply {
    Ok(Value),
    Error { kind: String, message: String },
    NoAnswer,
}

pub(super) fn tools(machines: &TwoMachines) -> BrowserMcp {
    BrowserMcp::new(
        machines.desktop.hub.clone(),
        Peers::new(machines.reach.clone(), machines.desktop.browsers.clone()),
    )
}

async fn approve_in_fixture(machines: &TwoMachines) {
    let hub = &machines.desktop.hub;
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

async fn respond(extension: &mut ExtensionStandIn, machines: &TwoMachines, reply: Reply) {
    let mut frame = extension.hear().await;
    if matches!(reply, Reply::NoAnswer) {
        assert_eq!(frame["command"]["op"], "screenshot");
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(61)).await;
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
        approve_in_fixture(machines).await;
        frame = extension.hear().await;
        assert_eq!(frame["command"]["op"], "eval");
    }
    let mut result = json!(reply);
    result["type"] = json!("result");
    result["id"] = frame["id"].clone();
    extension.say(result).await;
}

pub(super) async fn call(name: String, arguments: Value, reply: Reply) -> Value {
    let local = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    let (desktop, mut running) = super::super::parked_in(local.path());
    let machines = linked_machines(
        desktop,
        app_in(remote.path().into()),
        EngineId::Claude,
        ThreadId::from("caller"),
    )
    .await;
    machines
        .desktop
        .hub
        .send_message(
            &machines.caller,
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
    let address = super::super::listening(&machines.desktop).await;
    let code = machines.desktop.browsers.pair_code().await.unwrap().code;
    let mut extension = ExtensionStandIn::pair(&address, &code, "Test browser").await;
    let set = tools(&machines);
    let caller = gateway(&machines);
    let request = forge_mcp::server::handle(
        &set,
        &caller,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    );
    tokio::pin!(request);
    tokio::select! {
        result = &mut request => result.unwrap(),
        () = respond(&mut extension, &machines, reply) => request.await.unwrap(),
    }
}
