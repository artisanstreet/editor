use super::{CallSecret, Computers, Held, Home, PeerAnswer, PeerCall};
use crate::{
    command::Command,
    desk::{DeskFailure, Origin, Reply, Run},
};
use artisan_api::{DeviceId, ThreadId};
use forge_mcp::machines::Machines;
use futures::{FutureExt as _, future::BoxFuture};
use std::{
    future::pending,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    time::{advance, timeout},
};

#[derive(Default)]
struct Room {
    asked: Mutex<Vec<(ThreadId, String)>>,
    finish: Notify,
    started: Notify,
    running: watch::Sender<u32>,
}

struct Leaves<'a>(&'a watch::Sender<u32>);

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|running| *running -= 1);
    }
}

impl Run for Room {
    fn installed(&self) -> bool {
        true
    }

    fn installed_differs(&self, _from: bool) -> BoxFuture<'_, ()> {
        pending().boxed()
    }

    fn run<'a>(
        &'a self,
        origin: Origin,
        thread: &'a ThreadId,
        name: &'a str,
        _command: &'a Command,
    ) -> BoxFuture<'a, Result<Reply, DeskFailure>> {
        async move {
            assert_eq!(
                origin,
                Origin::Elsewhere,
                "a peer's call comes from elsewhere"
            );
            self.asked
                .lock()
                .expect("test lock")
                .push((thread.clone(), name.to_owned()));
            self.running.send_modify(|running| *running += 1);
            let _leaves = Leaves(&self.running);
            self.started.notify_one();
            self.finish.notified().await;
            Ok(Reply::Named {
                app: "Notes".to_owned(),
            })
        }
        .boxed()
    }
}

fn start() -> (Arc<Room>, Computers) {
    let room = Arc::new(Room::default());
    let desk: Arc<dyn Run> = Arc::<Room>::clone(&room);
    let computers = Computers::at(Home::Desk(desk), Machines::Unenrolled);
    (room, computers)
}

fn call(name: &str) -> PeerCall {
    PeerCall {
        secret: CallSecret::fresh().expect("random bytes"),
        computer: "Laptop".to_owned(),
        thread: ThreadId("t1".to_owned()),
        name: name.to_owned(),
        command: Command::Windows { app: None },
    }
}

fn held(call: &PeerCall) -> Held {
    Held {
        secret: call.secret.clone(),
    }
}

fn device(name: &str) -> DeviceId {
    DeviceId(name.to_owned())
}

async fn emptied(room: &Room) {
    timeout(
        Duration::from_secs(60),
        room.running.subscribe().wait_for(|running| *running == 0),
    )
    .await
    .expect("the action stopped")
    .expect("the room is open");
}

#[tokio::test(start_paused = true)]
async fn an_answer_can_be_fetched_after_a_lost_reply_and_is_then_forgotten() {
    let (room, computers) = start();
    let asked = call("Fix the invoice");
    room.finish.notify_one();
    let first = computers
        .start_for_peer(&device("a"), asked.clone(), pending())
        .await;
    let PeerAnswer::Answered { reply } = &first else {
        panic!("expected an answer, got {first:?}");
    };
    assert_eq!(
        *reply,
        Reply::Named {
            app: "Notes".to_owned()
        }
    );
    assert_eq!(computers.wait_for_peer(&held(&asked)).await, first);
    advance(Duration::from_secs(11)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        computers.wait_for_peer(&held(&asked)).await,
        PeerAnswer::Unknown {}
    );
}

#[tokio::test(start_paused = true)]
async fn a_secret_in_use_cannot_start_a_second_call() {
    let (room, computers) = start();
    let asked = call("One");
    let first = tokio::spawn({
        let (computers, asked) = (computers.clone(), asked.clone());
        async move {
            computers
                .start_for_peer(&device("a"), asked, pending())
                .await
        }
    });
    room.started.notified().await;
    assert_eq!(
        computers
            .start_for_peer(&device("b"), asked, pending())
            .await,
        PeerAnswer::InUse {}
    );
    assert_eq!(room.asked.lock().expect("test lock").len(), 1);
    room.finish.notify_one();
    assert!(matches!(
        first.await.expect("joins"),
        PeerAnswer::Answered { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn an_unknown_secret_reveals_and_stops_nothing() {
    let (room, computers) = start();
    let running = tokio::spawn({
        let computers = computers.clone();
        async move {
            computers
                .start_for_peer(&device("a"), call("One"), pending())
                .await
        }
    });
    room.started.notified().await;
    let guess = held(&call("Guess"));
    assert_eq!(
        computers.wait_for_peer(&guess).await,
        PeerAnswer::Unknown {}
    );
    assert_eq!(computers.withdraw_for_peer(&guess), PeerAnswer::Unknown {});
    assert_eq!(*room.running.borrow(), 1);
    running.abort();
}

#[tokio::test(start_paused = true)]
async fn a_dropped_connection_stops_the_action() {
    let (room, computers) = start();
    let connection = tokio::spawn({
        let computers = computers.clone();
        async move {
            computers
                .start_for_peer(&device("a"), call("One"), pending())
                .await
        }
    });
    room.started.notified().await;
    connection.abort();
    emptied(&room).await;
}

#[tokio::test(start_paused = true)]
async fn a_long_action_keeps_running_while_the_caller_polls() {
    let (room, computers) = start();
    let asked = call("One");
    assert_eq!(
        computers
            .start_for_peer(&device("a"), asked.clone(), pending())
            .await,
        PeerAnswer::Working {}
    );
    advance(Duration::from_secs(5)).await;
    assert_eq!(
        computers.wait_for_peer(&held(&asked)).await,
        PeerAnswer::Working {}
    );
    room.finish.notify_one();
    assert!(matches!(
        computers.wait_for_peer(&held(&asked)).await,
        PeerAnswer::Answered { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn removing_a_device_stops_its_running_action() {
    let (room, computers) = start();
    let removed = Arc::new(Notify::new());
    let asked = call("One");
    let connection = tokio::spawn({
        let (computers, asked, removed) = (computers.clone(), asked.clone(), Arc::clone(&removed));
        async move {
            computers
                .start_for_peer(&device("a"), asked, async move {
                    removed.notified().await;
                })
                .await
        }
    });
    room.started.notified().await;
    removed.notify_one();
    emptied(&room).await;
    assert_eq!(
        connection.await.expect("joins"),
        PeerAnswer::Unknown {},
        "the removed device learns nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn withdrawing_stops_the_action() {
    let (room, computers) = start();
    let asked = call("One");
    let connection = tokio::spawn({
        let (computers, asked) = (computers.clone(), asked.clone());
        async move {
            computers
                .start_for_peer(&device("a"), asked, pending())
                .await
        }
    });
    room.started.notified().await;
    computers.withdraw_for_peer(&held(&asked));
    emptied(&room).await;
    connection.abort();
}

#[tokio::test(start_paused = true)]
async fn threads_of_two_devices_stay_apart_and_names_are_marked_as_claims() {
    let (room, computers) = start();
    for client in ["a", "b"] {
        room.finish.notify_one();
        computers
            .start_for_peer(&device(client), call("Fix\n\u{7}it"), pending())
            .await;
    }
    let asked = room.asked.lock().expect("test lock").clone();
    assert_ne!(asked[0].0, asked[1].0);
    assert_eq!(asked[0].1, "Fix it (an agent, says it is on Laptop)");
}

#[test]
fn a_secret_must_be_whole_and_stays_out_of_logs() {
    CallSecret::try_from("abcd".to_owned()).expect_err("too short");
    let secret = CallSecret::fresh().expect("random bytes");
    let written = String::from(secret.clone());
    assert_eq!(CallSecret::try_from(written.clone()), Ok(secret.clone()));
    let asked = PeerCall {
        secret,
        ..call("One")
    };
    assert!(!format!("{asked:?}").contains(&written));
}
