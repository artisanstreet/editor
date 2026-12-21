#![cfg(target_arch = "wasm32")]

use editor_core::{
    delivery::OwnedDelivery,
    runtime::{TimerInstant, defer, timeout_at},
};
use mermaid_rs_renderer::{LayoutConfig, Theme, compute_layout, parse_mermaid_strict};
use std::{num::NonZeroUsize, time::Duration};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

#[path = "markdown/stored/worker.rs"]
mod stored_worker;

#[wasm_bindgen_test]
async fn superseding_a_delayed_completion_only_delivers_the_current_one() {
    let mut delivery = OwnedDelivery::new(NonZeroUsize::MIN);
    let sender = delivery.sender();
    let stale = async {
        defer(Duration::from_secs(1)).await;
        sender.offer("stale").await;
    };
    assert!(timeout_at(TimerInstant::now(), stale).await.is_err());
    defer(Duration::ZERO).await;
    sender.offer("current").await;
    assert_eq!(delivery.drain(), ["current"]);
}

#[wasm_bindgen_test]
fn account_reset_times_use_the_browser_clock() {
    let start = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let now = chrono::Utc::now();
    let local = chrono::Local::now();
    let displayed = editor_ui::local_time::date_and_time(now.timestamp_millis()).unwrap();
    assert!(displayed.ends_with(&editor_ui::local_time::time(now.timestamp_millis()).unwrap()));
    let end = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    for stamp in [now.timestamp_millis(), local.timestamp_millis()] {
        assert!((start..=end).contains(&u128::try_from(stamp).unwrap()));
    }
}

#[wasm_bindgen_test]
fn a_flowchart_routes_an_edge_between_its_nodes() {
    let parsed = parse_mermaid_strict("flowchart LR\nA[First] --> B[Second]").unwrap();
    let layout = compute_layout(&parsed.graph, &Theme::modern(), &LayoutConfig::default());
    let [edge] = layout.edges.as_slice() else {
        panic!("expected one routed edge");
    };
    assert_eq!((edge.from.as_str(), edge.to.as_str()), ("A", "B"));
    assert!(edge.points.len() >= 2);
}
