use super::MarkdownEngine;

const QUEUE_DEPTH: usize = 8;

#[cfg(target_arch = "wasm32")]
pub(super) type StartError = std::convert::Infallible;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub(super) enum StartError {
    #[error("Couldn't start Markdown preparation")]
    Spawn(#[source] std::io::Error),
}

pub(super) type Queue = tokio::sync::mpsc::Sender<WorkerJob>;
pub(super) type WorkerJob = Box<dyn FnOnce(&MarkdownEngine) + Send>;

#[cfg_attr(
    target_arch = "wasm32",
    expect(
        clippy::unnecessary_wraps,
        reason = "only a native worker can fail to start"
    )
)]
pub(super) fn preparation_worker() -> Result<Queue, StartError> {
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<WorkerJob>(QUEUE_DEPTH);
    #[cfg(target_arch = "wasm32")]
    drop(editor_core::runtime::runtime().spawn(async move {
        let engine = MarkdownEngine::new();
        while let Some(job) = receiver.recv().await {
            job(&engine);
            editor_core::runtime::defer(std::time::Duration::ZERO).await;
        }
    }));
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new()
        .name("artisan-markdown-stored".to_owned())
        .spawn(move || {
            let engine = MarkdownEngine::new();
            while let Some(job) = receiver.blocking_recv() {
                job(&engine);
            }
        })
        .map_err(StartError::Spawn)?;
    Ok(sender)
}
