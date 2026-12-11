#[cfg(target_arch = "wasm32")]
pub use artisan_runtime::AbortOnDropHandle;
pub use artisan_runtime::runtime;
#[cfg(not(target_arch = "wasm32"))]
pub use tokio_util::task::AbortOnDropHandle;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn run_http<T: Send + 'static>(
    future: impl Future<Output = Result<T, artisan_account::network::NetworkError>> + Send + 'static,
) -> Result<T, artisan_account::network::NetworkError> {
    match AbortOnDropHandle::new(runtime().spawn(future)).await {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!("Core request task did not finish: {error}");
            Err(artisan_account::network::NetworkError::Stopped {
                action: "call Core",
                source: error,
            })
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn run_http<T>(
    future: impl Future<Output = Result<T, artisan_account::network::NetworkError>>,
) -> Result<T, artisan_account::network::NetworkError> {
    future.await
}

#[cfg(not(target_arch = "wasm32"))]
pub use futures::future::BoxFuture;
#[cfg(target_arch = "wasm32")]
pub use futures::future::LocalBoxFuture as BoxFuture;

pub use artisan_runtime::{sleep, timeout};

#[cfg(target_arch = "wasm32")]
pub use artisan_runtime::{
    AbortHandle, Task as JoinHandle, TaskError as JoinError, spawn_blocking,
};
#[cfg(not(target_arch = "wasm32"))]
pub use tokio::task::{AbortHandle, JoinError, JoinHandle, spawn_blocking};

#[cfg(not(target_arch = "wasm32"))]
pub trait TaskFuture<T>: Future<Output = T> + Send + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<T, F: Future<Output = T> + Send + 'static> TaskFuture<T> for F {}

#[cfg(target_arch = "wasm32")]
pub trait TaskFuture<T>: Future<Output = T> + 'static {}
#[cfg(target_arch = "wasm32")]
impl<T, F: Future<Output = T> + 'static> TaskFuture<T> for F {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use tokio::time::Instant as TimerInstant;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant as TimerInstant;
