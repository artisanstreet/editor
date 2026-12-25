#[path = "../../src/ui/markdown/worker.rs"]
#[expect(
    dead_code,
    unreachable_pub,
    reason = "this test compiles the module on its own and drives only its queue"
)]
mod worker;

use std::time::Duration;
use tokio::sync::oneshot;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen_test]
#[expect(
    clippy::future_not_send,
    reason = "the browser deadline belongs to the current window"
)]
async fn queued_markdown_work_yields_between_jobs() {
    let engine = worker::MarkdownEngine::new();
    let (first, ready) = oneshot::channel();
    let (second, mut finished) = oneshot::channel();
    engine
        .run(move || {
            first.send(()).expect("first receiver is live");
            std::future::ready(())
        })
        .expect("enqueue the first job");
    engine
        .run(move || {
            second.send(()).expect("second receiver is live");
            std::future::ready(())
        })
        .expect("enqueue the second job");
    editor_core::runtime::timeout(Duration::from_secs(3), async {
        ready.await.expect("first job ran");
        assert_eq!(
            finished.try_recv(),
            Err(oneshot::error::TryRecvError::Empty),
            "the browser must be able to use the first result before the next job"
        );
        finished.await.expect("the second job ran");
    })
    .await
    .expect("the browser did not finish both jobs");
}
