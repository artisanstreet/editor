#[path = "../../../src/ui/markdown/stored/worker.rs"]
mod worker;

use editor_ui::markdown::MarkdownEngine;
use std::time::Duration;
use tokio::sync::oneshot;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen_test]
#[expect(
    clippy::future_not_send,
    reason = "the browser deadline belongs to the current window"
)]
async fn queued_markdown_leaves_yield_between_completions() {
    let queue = worker::preparation_worker().expect("start browser Markdown preparation");
    let (first, ready) = oneshot::channel();
    let (second, mut finished) = oneshot::channel();
    queue
        .try_send(Box::new(move |_| {
            first.send(()).expect("first receiver is live");
        }))
        .expect("enqueue the first leaf");
    queue
        .try_send(Box::new(move |_| {
            second.send(()).expect("second receiver is live");
        }))
        .expect("enqueue the second leaf");
    drop(queue);
    editor_core::runtime::timeout(Duration::from_secs(3), async {
        ready.await.expect("first leaf was delivered");
        assert_eq!(
            finished.try_recv(),
            Err(oneshot::error::TryRecvError::Empty),
            "browser must be able to consume the first leaf before the next job"
        );
        finished
            .await
            .expect("remaining work drained after the queue closed");
    })
    .await
    .expect("browser did not finish preparing both leaves");
}
