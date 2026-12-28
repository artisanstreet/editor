use super::*;

fn handoff(from: &str, to: &str) -> EngineEvent {
    EngineEvent::Item {
        key: "reroute".to_owned(),
        parent: None,
        status: Status::Done,
        kind: ItemKind::Notice {
            kind: artisan_api::NoticeKind::Reroute {
                model: to.to_owned(),
                from: Some(from.to_owned()),
                reason: Some("cryptanalysis".to_owned()),
            },
            text: "flagged".into(),
        },
    }
}

async fn flagged_turn(to: &'static str) -> (RunStatus, Vec<String>) {
    let fixture = fixture(Arc::new(move |_, io| {
        Box::pin(async move {
            io.emit(handoff("claude-opus-5-5", to)).await;
            if forge_engines::is_downgrade("claude-opus-5-5", to) {
                io.cancel.cancelled().await;
            }
            io.emit(reply("answer", "from the other model")).await;
            Outcome::done()
        })
    }))
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("work"))
        .await
        .unwrap();
    let runs = tokio::time::timeout(test_support::wait::LIVENESS, fixture.settled_runs())
        .await
        .unwrap();
    let replies = fixture
        .items()
        .await
        .iter()
        .filter_map(|item| {
            if let ItemKind::AssistantMessage { text, .. } = &item.kind {
                text.inline().map(str::to_owned)
            } else {
                None
            }
        })
        .collect();
    (runs.last().unwrap().status(), replies)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flagged_turn_stops_before_a_weaker_model_answers() {
    assert_eq!(
        flagged_turn("claude-opus-5").await,
        (RunStatus::Refused, Vec::new())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flagged_turn_continues_on_a_model_that_keeps_up() {
    assert_eq!(
        flagged_turn("claude-fable-5-2").await,
        (RunStatus::Done, vec!["from the other model".to_owned()])
    );
}
