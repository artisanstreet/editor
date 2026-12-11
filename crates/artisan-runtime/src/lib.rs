use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
mod desktop;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{runtime, sleep, timeout};
#[cfg(target_arch = "wasm32")]
pub use web::{
    AbortHandle, AbortOnDropHandle, Runtime, Task, TaskError, runtime, sleep, spawn,
    spawn_blocking, timeout,
};

#[derive(Debug, thiserror::Error)]
pub enum DeadlineError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("the deadline of {duration:?} elapsed")]
    Elapsed {
        duration: Duration,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[cfg(target_arch = "wasm32")]
    #[error("the deadline of {duration:?} elapsed")]
    Elapsed { duration: Duration },
    #[cfg(target_arch = "wasm32")]
    #[error("the browser is unavailable to schedule a deadline of {duration:?}")]
    NoWindow { duration: Duration },
    #[cfg(target_arch = "wasm32")]
    #[error("the browser rejected a deadline of {duration:?}: {reason}")]
    Schedule { duration: Duration, reason: String },
    #[cfg(target_arch = "wasm32")]
    #[error("the browser deadline of {duration:?} closed before firing")]
    Closed {
        duration: Duration,
        #[source]
        source: futures::channel::oneshot::Canceled,
    },
}
