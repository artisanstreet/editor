use super::*;
use test_support::wait::{LIVENESS, eventually};

#[tokio::test]
async fn a_restart_cannot_interrupt_an_agent_or_lose_messages_sent_during_maintenance() {
    let finish = Arc::new(Notify::new());
    let waiting = Arc::clone(&finish);
    let fixture = fixture(Arc::new(move |turn, io| {
        let waiting = Arc::clone(&waiting);
        Box::pin(async move {
            if turn.input.text == "first" {
                waiting.notified().await;
            }
            io.emit(reply("response", &turn.input.text)).await;
            Outcome::done()
        })
    }))
    .await;
    let hub = &fixture.hub;
    let thread = &fixture.thread_id;
    hub.send_message(thread, message("first")).await.unwrap();
    eventually("first message delivered", LIVENESS, || {
        fixture.delivered(thread)
    })
    .await;
    assert!(
        maintenance::pause_if_idle(hub.data_dir())
            .unwrap()
            .is_none()
    );
    finish.notify_one();
    fixture.settled().await;
    fixture.quiescent().await;

    let updating = maintenance::pause_if_idle(hub.data_dir()).unwrap().unwrap();
    hub.send_message(thread, message("second")).await.unwrap();
    assert!(maintenance::start_work(hub.data_dir()).unwrap().is_none());
    assert_eq!(undelivered(hub.store(), thread).await.len(), 1);
    drop(updating);
    hub.resume_pending();
    fixture.settled().await;
    assert!(undelivered(hub.store(), thread).await.is_empty());
    assert_eq!(
        fixture
            .items()
            .await
            .iter()
            .filter(|item| matches!(
                &item.kind,ItemKind::AssistantMessage {text,..} if text.inline() == Some("second")
            ))
            .count(),
        1
    );
}
