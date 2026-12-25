use artisan_api::{Event, ItemId, LiveCoverage, LiveTarget, ThreadId};
use forge_store::Change;
use tokio::sync::broadcast::error::RecvError;

const MIB: usize = 1024 * 1024;

fn live(text: &str) -> Event {
    Event::Live {
        thread_id: ThreadId("thread".into()),
        target: LiveTarget::Text {
            item_id: ItemId("item".into()),
        },
        text: text.into(),
        append: true,
        coverage: LiveCoverage {
            start: 0,
            total: text.len() as u64,
        },
    }
}

fn store() -> (tempfile::TempDir, forge_store::Store) {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let store = forge_store::Store::open(directory.path()).expect("a fresh store opens");
    (directory, store)
}

async fn save(store: &forge_store::Store, key: &str, value: u64) {
    store
        .set_setting(key.into(), value.into())
        .await
        .expect("the setting saves");
}

#[tokio::test]
async fn a_stalled_subscriber_holds_at_most_the_live_text_limit() {
    let (_directory, store) = store();
    let mut stalled = store.subscribe();
    let chunk = "x".repeat(512 * 1024);
    for _ in 0..96 {
        store.relay_live(live(&chunk));
    }
    assert!(
        store.unread_live_bytes() <= 32 * MIB,
        "{} bytes of live text kept for a stalled subscriber",
        store.unread_live_bytes()
    );
    assert!(matches!(stalled.recv().await, Err(RecvError::Lagged(_))));
    store.relay_live(live("after"));
    let mut caught_up = None;
    while let Ok(published) = stalled.try_recv() {
        caught_up = Some(published);
    }
    assert!(matches!(
        caught_up.as_deref().map(|published| &published.event),
        Some(Event::Live { text, .. }) if text == "after"
    ));
}

#[tokio::test]
async fn changes_every_subscriber_has_read_are_released() {
    let (_directory, store) = store();
    let mut first = store.subscribe();
    let mut second = store.subscribe();
    let chunk = "y".repeat(MIB);
    for _ in 0..4 {
        store.relay_live(live(&chunk));
    }
    for _ in 0..4 {
        first.recv().await.unwrap();
    }
    assert!(store.unread_live_bytes() >= 4 * MIB);
    for _ in 0..4 {
        second.recv().await.unwrap();
    }
    assert_eq!(store.unread_events(), 0);
    let mut late = store.subscribe();
    store.relay_live(live(&chunk));
    drop(first);
    drop(second);
    late.recv().await.unwrap();
    assert_eq!(store.unread_live_bytes(), 0);
}

#[tokio::test]
async fn nobody_listening_retains_nothing() {
    let (_directory, store) = store();
    store.relay_live(live(&"z".repeat(MIB)));
    assert_eq!(store.unread_events(), 0);
}

#[tokio::test]
async fn subscribers_share_one_event_and_one_encoding_of_it() {
    let (_directory, store) = store();
    let (mut first, mut second) = (store.subscribe(), store.subscribe());
    save(&store, "theme", 1).await;
    let (first, second) = (first.recv().await.unwrap(), second.recv().await.unwrap());
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    assert!(std::sync::Arc::ptr_eq(
        &first.json().unwrap(),
        &second.json().unwrap()
    ));
}

async fn step(follower: &forge_store::Follower) -> String {
    match follower.next().await.expect("the store stays open") {
        Change::Missed { through } => format!("missed through {through}"),
        Change::Event(event) => {
            if let Event::Live { text, .. } = &event.event {
                format!("live {text}")
            } else {
                format!("seq {:?}", event.seq)
            }
        }
    }
}

#[tokio::test]
async fn a_follower_blocked_on_its_reader_keeps_live_text_in_order_and_leaves_changes_in_the_store()
{
    let (_directory, store) = store();
    let start = store.head();
    let follower = store.follow(|_| true);
    save(&store, "unread", 1).await;

    follower
        .while_blocked(async {
            tokio::task::yield_now().await;
            save(&store, "theme", 1).await;
            store.relay_live(live("a"));
            save(&store, "theme", 2).await;
            save(&store, "font", 3).await;
            store.relay_live(live("b"));
            assert_eq!(
                store.unread_events(),
                2,
                "only live text, which the store does not have, stays in memory"
            );
        })
        .await;
    save(&store, "after", 4).await;

    let mut steps = Vec::new();
    for _ in 0..5 {
        steps.push(step(&follower).await);
    }
    assert_eq!(
        steps,
        [
            format!("missed through {}", start + 2),
            "live a".to_owned(),
            format!("missed through {}", start + 4),
            "live b".to_owned(),
            format!("seq {:?}", Some(start + 5)),
        ]
    );
    let page = store.changes_between(start + 2, start + 4).await.unwrap();
    assert_eq!(page.reached, start + 4);
    let caught_up: Vec<_> = page
        .changes
        .into_iter()
        .filter_map(|change| {
            if let Event::Setting { key, value } = change.event {
                Some((key, value))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        caught_up,
        [
            ("theme".to_owned(), 2.into()),
            ("font".to_owned(), 3.into())
        ],
        "a change overwritten meanwhile is sent once, in its latest version"
    );
}
