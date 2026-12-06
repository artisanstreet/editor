use crate::events::Cursor;
use crate::tests::{forge, paired, read_events};
use artisan_api::{Envelope, Event, ItemId, LiveCoverage, LiveTarget, ThreadId};

fn live(text: &str, append: bool, total: u64, revision: u64) -> Envelope {
    Envelope {
        seq: None,
        live_revision: revision,
        event: Event::Live {
            thread_id: ThreadId::from("thread"),
            target: LiveTarget::Text {
                item_id: ItemId::from("reply"),
            },
            text: text.into(),
            append,
            coverage: LiveCoverage { start: 0, total },
        },
    }
}

fn render(snapshot: &[Event], queued: &[Envelope], cursor: &mut Cursor) -> String {
    let mut rendered = String::new();
    let snapshot = snapshot.iter().cloned().map(|event| Envelope {
        seq: None,
        live_revision: u64::MAX,
        event,
    });
    let delivered = queued
        .iter()
        .filter(|envelope| cursor.accept(envelope))
        .cloned();
    for envelope in snapshot.chain(delivered.collect::<Vec<_>>()) {
        if let Event::Live { text, append, .. } = envelope.event {
            if !append {
                rendered.clear();
            }
            rendered.push_str(&text);
        }
    }
    rendered
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_ahead_of_the_forge_database_is_told_to_reset() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let ahead = store.head() + 1_000;
    let response = editor
        .http()
        .get(editor.url(&format!("/events?since={ahead}")))
        .send()
        .await
        .unwrap();
    let events = read_events(
        response,
        "the reset for a cursor from a newer database",
        |envelope| envelope.event == Event::Reset,
    )
    .await;
    assert!(matches!(events[0].event, Event::Hello { .. }));
    assert_eq!(events.len(), 2, "nothing is sent between Hello and Reset");
}

#[test]
fn a_reset_published_before_the_live_snapshot_still_reaches_the_client() {
    let mut cursor = Cursor::after_snapshot(10, 5, &[]);
    let reset = Envelope {
        seq: None,
        live_revision: 3,
        event: Event::Reset,
    };
    assert!(
        cursor.accept(&reset),
        "a reset stands for durable changes the snapshot never carries"
    );
}

#[test]
fn a_relayed_delta_already_in_a_peer_snapshot_is_not_appended_twice() {
    let snapshot = [live("hello world", false, 11, 0).event];
    let mut cursor = Cursor::after_snapshot(0, 5, &snapshot);
    let queued = [
        live("hello", false, 5, 6),
        live(" world", true, 11, 7),
        live("!", true, 12, 8),
    ];
    assert_eq!(render(&snapshot, &queued, &mut cursor), "hello world!");
}

#[test]
fn a_relayed_append_covered_by_the_snapshot_is_dropped() {
    let snapshot = [live("hello world", false, 11, 0).event];
    let mut cursor = Cursor::after_snapshot(0, 5, &snapshot);
    let queued = [live(" world", true, 11, 6), live("!", true, 12, 7)];
    assert_eq!(render(&snapshot, &queued, &mut cursor), "hello world!");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_editors_that_ask_for_browsers_are_sent_them() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "laptop").await;
    let last_engine = *artisan_api::EngineId::ALL
        .last()
        .expect("invariant: Forge knows at least one engine");
    let is_last_engine = |envelope: &Envelope| matches!(&envelope.event, Event::Engine { status, .. } if status.engine == last_engine);
    let released = editor
        .http()
        .get(editor.url("/events?since=0"))
        .send()
        .await
        .unwrap();
    let sentinel = |envelope: &Envelope| matches!(&envelope.event, Event::Setting { key, .. } if key == "after_browsers");
    let publish_after_hello = |envelope: &Envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            store.publish_live(Event::Browsers {
                browsers: artisan_api::Browsers::Starting {
                    address: "127.0.0.1:1".to_owned(),
                },
                revision: None,
            });
            store.publish_live(Event::Setting {
                key: "after_browsers".to_owned(),
                value: serde_json::Value::Null,
            });
        }
        sentinel(envelope)
    };
    let released = read_events(
        released,
        "the event after the browsers",
        publish_after_hello,
    )
    .await;
    assert!(
        released.iter().any(is_last_engine),
        "the released Editor read the whole stream"
    );
    assert!(
        !released
            .iter()
            .any(|envelope| matches!(envelope.event, Event::Browsers { .. })),
        "an Editor released before browsers existed can't read them"
    );

    let current = editor
        .http()
        .get(editor.url("/events?since=0&browsers=true"))
        .send()
        .await
        .unwrap();
    read_events(current, "the browsers", |envelope| {
        matches!(envelope.event, Event::Browsers { .. })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn current_revisions_skip_initial_engine_and_browser_bursts_and_deltas_gate_granular_events()
{
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "delta-client").await;
    let warmup = editor
        .http()
        .get(editor.url("/events?since=0&browsers=true&deltas=true"))
        .send()
        .await
        .unwrap();
    read_events(warmup, "browser listener settled", |envelope| {
        matches!(
            &envelope.event,
            Event::Browsers { browsers, .. }
                if !matches!(browsers, artisan_api::Browsers::Starting { .. })
        )
    })
    .await;
    let state: artisan_api::State = editor
        .http()
        .get(editor.url("/state?compact=true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let engines_rev = state.engines_revision.expect("engines_revision");
    let browsers_rev = state.browsers_revision.expect("browsers_revision");
    let publish = |rev| {
        store.publish_live(Event::EngineDiscovery {
            engine: artisan_api::EngineId::Claude,
            discovery: artisan_api::DiscoveryState::Refreshing {
                last_success_at: None,
            },
            revision: Some(rev),
        });
        store.publish_live(Event::Setting {
            key: "after_delta".to_owned(),
            value: serde_json::Value::Null,
        });
    };
    let sentinel = |envelope: &Envelope| matches!(&envelope.event, Event::Setting { key, .. } if key == "after_delta");

    let delta_url = format!(
        "/events?since={}&summary=true&browsers=true&deltas=true&engines_since={engines_rev}&browsers_since={browsers_rev}",
        state.head
    );
    let stream = editor
        .http()
        .get(editor.url(&delta_url))
        .send()
        .await
        .unwrap();
    let received = read_events(stream, "delta events", |envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            publish(engines_rev + 1);
        }
        sentinel(envelope)
    })
    .await;
    assert!(
        !received
            .iter()
            .any(|e| matches!(e.event, Event::Engine { .. } | Event::Browsers { .. }))
    );
    assert!(received.iter().any(|e| matches!(
        e.event,
        Event::EngineDiscovery {
            engine: artisan_api::EngineId::Claude,
            revision: Some(_),
            ..
        }
    )));

    let legacy = editor
        .http()
        .get(editor.url(&format!("/events?since={}", state.head)))
        .send()
        .await
        .unwrap();
    let legacy_events = read_events(legacy, "legacy translated engine event", |envelope| {
        if matches!(envelope.event, Event::Hello { .. }) {
            publish(engines_rev + 2);
        }
        sentinel(envelope)
    })
    .await;
    assert!(!legacy_events.iter().any(|e| matches!(
        e.event,
        Event::EngineDiscovery { .. } | Event::EngineUsage { .. } | Event::EngineSignIn { .. }
    )));
}
