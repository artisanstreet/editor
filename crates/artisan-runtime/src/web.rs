use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::channel::oneshot;
pub use futures::future::AbortHandle;
use futures::future::{Abortable, Aborted, Either, select};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::Window;

use crate::DeadlineError;

#[derive(Debug)]
pub struct Runtime;

#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    #[error("the browser task was cancelled")]
    Cancelled(#[source] Aborted),
    #[error("the browser task stopped before returning its result")]
    Stopped(#[source] oneshot::Canceled),
}

#[derive(Debug)]
pub struct Task<T> {
    result: oneshot::Receiver<Result<T, TaskError>>,
    abort: AbortHandle,
    finished: Arc<AtomicBool>,
}

impl<T> Task<T> {
    pub fn abort(&self) {
        self.abort.abort();
    }

    #[must_use]
    pub fn abort_handle(&self) -> AbortHandle {
        self.abort.clone()
    }
}

impl<T> Future for Task<T> {
    type Output = Result<T, TaskError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.result).poll(cx).map(|result| {
            result
                .map_err(TaskError::Stopped)
                .and_then(std::convert::identity)
        })
    }
}

#[derive(Debug)]
pub struct AbortOnDropHandle<T>(Task<T>);

impl<T> AbortOnDropHandle<T> {
    pub fn new(task: Task<T>) -> Self {
        Self(task)
    }

    pub fn abort(&self) {
        self.0.abort();
    }

    pub fn is_finished(&self) -> bool {
        self.0.finished.load(Ordering::Acquire)
    }
}

impl<T> Drop for AbortOnDropHandle<T> {
    fn drop(&mut self) {
        self.abort();
    }
}

impl<T> Future for AbortOnDropHandle<T> {
    type Output = Result<T, TaskError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

pub fn runtime() -> &'static Runtime {
    &Runtime
}

#[expect(
    clippy::unused_self,
    reason = "the browser runtime mirrors the desktop runtime's handle"
)]
impl Runtime {
    pub fn spawn_blocking<T: 'static>(&self, work: impl FnOnce() -> T + 'static) -> Task<T> {
        self.spawn(async move { work() })
    }

    pub fn spawn<T: 'static>(&self, future: impl Future<Output = T> + 'static) -> Task<T> {
        let (send, result) = oneshot::channel();
        let (abort, registration) = AbortHandle::new_pair();
        let finished = Arc::new(AtomicBool::new(false));
        let task_finished = Arc::clone(&finished);
        wasm_bindgen_futures::spawn_local(async move {
            let result = Abortable::new(future, registration)
                .await
                .map_err(TaskError::Cancelled);
            task_finished.store(true, Ordering::Release);
            if let Err(detached) = send.send(result) {
                drop(detached);
            }
        });
        Task {
            result,
            abort,
            finished,
        }
    }
}

pub fn spawn<T: 'static>(future: impl Future<Output = T> + 'static) -> Task<T> {
    runtime().spawn(future)
}

pub fn spawn_blocking<T: 'static>(work: impl FnOnce() -> T + 'static) -> Task<T> {
    runtime().spawn_blocking(work)
}

struct Timer {
    window: Window,
    id: i32,
    _callback: Closure<dyn FnMut()>,
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.window.clear_timeout_with_handle(self.id);
    }
}

#[expect(
    clippy::future_not_send,
    reason = "browser timers live on the page's single thread"
)]
pub async fn sleep(duration: Duration) -> Result<(), DeadlineError> {
    let window = web_sys::window().ok_or(DeadlineError::NoWindow { duration })?;
    let (send, receive) = oneshot::channel();
    let mut send = Some(send);
    let callback: Closure<dyn FnMut()> = Closure::new(move || {
        if let Some(send) = send.take()
            && send.send(()).is_err()
        {
            unreachable!("invariant: the live browser deadline has a receiver");
        }
    });
    let millis = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
    let id = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            millis,
        )
        .map_err(|refusal| DeadlineError::Schedule {
            duration,
            reason: format!("{refusal:?}"),
        })?;
    let _timer = Timer {
        window,
        id,
        _callback: callback,
    };
    receive
        .await
        .map_err(|source| DeadlineError::Closed { duration, source })
}

#[expect(
    clippy::future_not_send,
    reason = "browser timers live on the page's single thread"
)]
pub async fn timeout<T>(
    duration: Duration,
    future: impl Future<Output = T>,
) -> Result<T, DeadlineError> {
    match select(std::pin::pin!(future), std::pin::pin!(sleep(duration))).await {
        Either::Left((result, _)) => Ok(result),
        Either::Right((result, _)) => result.and(Err(DeadlineError::Elapsed { duration })),
    }
}
