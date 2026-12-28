use super::{Coverage, Cursor, Demand};

#[test]
fn counts_never_consume_an_unseen_conversation_and_promotion_restores_omitted_settings() {
    let mut cursor = Cursor {
        requested: Demand::Conversation,
        snapshot: Some(Coverage::Workspace),
        since: Some(71),
        ..Cursor::default()
    };
    cursor.select(Demand::Activity);
    cursor.select(Demand::Conversation);
    assert_eq!(cursor.since, Some(71));
    cursor.select(Demand::Sidebar);
    assert_eq!(cursor.since, Some(71));
    cursor.since = Some(95);
    cursor.select(Demand::Activity);
    cursor.select(Demand::Sidebar);
    assert_eq!(cursor.since, Some(95));
    cursor.select(Demand::Desktop);
    assert!(cursor.needs_metadata());
    assert_eq!(cursor.since, Some(95));
}

#[test]
fn older_forges_do_not_loop_on_an_unknown_activity_view() {
    let mut cursor = Cursor {
        legacy: true,
        ..Cursor::default()
    };
    cursor.select(Demand::Activity);
    assert_eq!(cursor.scope(), Demand::Workspace);
    cursor.select(Demand::Conversation);
    assert_eq!(cursor.scope(), Demand::Conversation);
}

#[tokio::test]
async fn selecting_a_computer_bypasses_busy_background_connections_even_after_legacy_fallback() {
    use futures::FutureExt as _;
    let queue = super::BackgroundStarts(std::sync::Arc::new(tokio::sync::Semaphore::new(1)));
    let mut first = Cursor::restored(None, queue.clone());
    first.select(Demand::Sidebar);
    let occupied = first.start().now_or_never().unwrap().unwrap();

    let mut second = Cursor::restored(Some(41), queue.clone());
    second.select(Demand::Activity);
    assert!(second.start().now_or_never().is_none());
    second.select(Demand::Conversation);
    assert!(second.start().now_or_never().unwrap().is_none());
    assert!(second.needs_metadata());

    let mut older = Cursor::restored(None, queue);
    older.select(Demand::Activity);
    assert!(older.needs_fallback(false));
    older.select(Demand::Activity);
    assert!(older.start().now_or_never().is_none());
    older.select(Demand::Desktop);
    assert!(older.start().now_or_never().unwrap().is_none());
    older.select(Demand::Sidebar);
    drop(occupied);
    assert!(older.start().now_or_never().unwrap().is_some());
}

#[tokio::test]
async fn a_full_refresh_after_resuming_ignores_the_earlier_startup_snapshot() {
    use artisan_api::tls::Identity;
    use axum::{Json, Router, routing::get};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use test_support::editor::forge::{TlsServer, empty_state};
    use test_support::wait::within;

    let requested = Arc::new(tokio::sync::Notify::new());
    let started = Arc::clone(&requested);
    let head = Arc::new(AtomicU64::new(9));
    let router = Router::new().route(
        "/state",
        get(move || {
            let mut state = empty_state();
            state.head = head.fetch_add(1, Ordering::SeqCst);
            started.notify_one();
            async move { Json(state) }
        }),
    );
    let server = super::runtime()
        .spawn(TlsServer::serve(router))
        .await
        .unwrap();
    let identity = Identity::generate("editor").unwrap();
    let client =
        super::ForgeClient::new(server.address(), server.fingerprint(), &identity).unwrap();
    let (updates, _receiver) = tokio::sync::mpsc::channel(2);
    let mut cursor = Cursor::restored(Some(9), super::BackgroundStarts::default());

    client.prefetch_state();
    within(
        "initial state request",
        std::time::Duration::from_secs(10),
        requested.notified(),
    )
    .await;
    assert_eq!(
        super::load_snapshot(&client, &mut cursor, &updates)
            .await
            .unwrap(),
        Some(10)
    );
    cursor.since = None;
    assert_eq!(
        super::load_snapshot(&client, &mut cursor, &updates)
            .await
            .unwrap(),
        Some(11)
    );
}
