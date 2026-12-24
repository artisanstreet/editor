use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, Weak};

type Work = Pin<Box<dyn Future<Output = ()>>>;
type Job = Box<dyn FnOnce() -> Work + Send>;
type Queue = tokio::sync::mpsc::UnboundedSender<Job>;

#[derive(Clone, Debug, thiserror::Error)]
pub enum WorkerError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("start the Markdown worker")]
    Start(#[source] Arc<std::io::Error>),
    #[error("the Markdown worker stopped")]
    Stopped,
}

#[derive(Clone, Debug, Default)]
pub struct MarkdownEngine(Arc<OnceLock<Result<Queue, WorkerError>>>);

impl MarkdownEngine {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn run<F>(&self, job: impl FnOnce() -> F + Send + 'static) -> Result<(), WorkerError>
    where
        F: Future<Output = ()> + 'static,
    {
        self.0
            .get_or_init(start)
            .as_ref()
            .map_err(WorkerError::clone)?
            .send(Box::new(move || Box::pin(job())))
            .map_err(|_unsent| WorkerError::Stopped)
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn settle(&self) {
        let (done, finished) = std::sync::mpsc::channel();
        self.run(move || {
            done.send(())
                .expect("invariant: the test waits for the worker");
            std::future::ready(())
        })
        .expect("invariant: the worker runs");
        finished
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("invariant: the worker finishes its jobs");
    }
}

#[cfg(target_arch = "wasm32")]
#[expect(
    clippy::unnecessary_wraps,
    reason = "only a native worker can fail to start"
)]
fn start() -> Result<Queue, WorkerError> {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<Job>();
    drop(editor_core::runtime::runtime().spawn(async move {
        while let Some(job) = receiver.recv().await {
            job().await;
            editor_core::runtime::defer(std::time::Duration::ZERO).await;
        }
    }));
    Ok(sender)
}

#[cfg(not(target_arch = "wasm32"))]
fn start() -> Result<Queue, WorkerError> {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<Job>();
    std::thread::Builder::new()
        .name("artisan-markdown".to_owned())
        .spawn(move || {
            while let Some(job) = receiver.blocking_recv() {
                finish(job());
            }
        })
        .map_err(|error| WorkerError::Start(Arc::new(error)))?;
    Ok(sender)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn finish<T>(work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    match work
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => {
            unreachable!("invariant: Markdown work never waits on its own thread")
        }
    }
}

pub(super) struct Turn {
    #[cfg(target_arch = "wasm32")]
    started: web_time::Instant,
}

impl Turn {
    pub(super) fn begin() -> Self {
        Self {
            #[cfg(target_arch = "wasm32")]
            started: web_time::Instant::now(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) async fn pause(&mut self) {
        const SLICE: std::time::Duration = std::time::Duration::from_millis(4);
        if self.started.elapsed() >= SLICE {
            editor_core::runtime::defer(std::time::Duration::ZERO).await;
            self.started = web_time::Instant::now();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "only the browser's single thread has to hand its turn back"
    )]
    pub(super) fn pause(&mut self) -> std::future::Ready<()> {
        std::future::ready(())
    }
}

#[derive(Clone)]
pub(super) struct Wake(aqua::mailbox::Sender<()>);

impl Wake {
    pub(super) const fn new(sender: aqua::mailbox::Sender<()>) -> Self {
        Self(sender)
    }

    fn notify(&self) {
        use aqua::mailbox::SendError;
        match self.0.send(()) {
            Ok(()) | Err(SendError::Full(()) | SendError::Closed(())) => {}
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Services<'a> {
    pub(super) engine: &'a MarkdownEngine,
    pub(super) wake: &'a Wake,
}

pub(super) struct Late<T>(Arc<OnceLock<T>>);

impl<T> Clone for Late<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Default for Late<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Late<T> {
    pub(super) fn get(&self) -> Option<&T> {
        self.0.get()
    }

    pub(super) fn promise(&self, wake: &Wake) -> Promise<T> {
        Promise {
            slot: Arc::downgrade(&self.0),
            wake: wake.clone(),
        }
    }
}

pub(super) struct Promise<T> {
    slot: Weak<OnceLock<T>>,
    wake: Wake,
}

impl<T> Promise<T> {
    pub(super) fn wanted(&self) -> bool {
        self.slot.strong_count() > 0
    }

    pub(super) fn known(&self) -> Option<T>
    where
        T: Clone,
    {
        self.slot.upgrade()?.get().cloned()
    }

    pub(super) fn keep(self, value: T) {
        if let Some(slot) = self.slot.upgrade() {
            assert!(
                slot.set(value).is_ok(),
                "invariant: a late result settles once"
            );
            self.wake.notify();
        }
    }
}
