use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::runtime::{Builder, Runtime};

use crate::DeadlineError;

#[expect(
    clippy::expect_used,
    reason = "the Editor requires a runtime for Forge requests"
)]
pub fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("forge-net")
            .enable_all()
            .build()
            .expect("invariant: the OS can start the two Forge network threads")
    })
}

pub async fn sleep(duration: Duration) -> Result<(), DeadlineError> {
    tokio::time::sleep(duration).await;
    Ok(())
}

pub fn timeout<F: Future>(
    duration: Duration,
    future: F,
) -> impl Future<Output = Result<F::Output, DeadlineError>> {
    let deadline = tokio::time::timeout(duration, future);
    async move {
        deadline
            .await
            .map_err(|source| DeadlineError::Elapsed { duration, source })
    }
}
