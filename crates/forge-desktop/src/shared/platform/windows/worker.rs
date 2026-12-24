use super::desktop;
use std::{
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    time::Duration,
};
use tokio::sync::oneshot;

pub(super) trait Resident: 'static {
    fn rest(&self) -> Option<Duration> {
        None
    }

    fn tick(&mut self) {}
}

type Task<S> = Box<dyn FnOnce(&mut S) + Send>;

pub(super) struct Worker<S>(Sender<Task<S>>);

impl<S> std::fmt::Debug for Worker<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Worker")
    }
}

impl<S: Resident> Worker<S> {
    pub(super) fn start(
        name: &str,
        make: impl FnOnce() -> S + Send + 'static,
    ) -> Result<Self, std::io::Error> {
        let (sender, tasks) = channel::<Task<S>>();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                desktop::measure_in_pixels();
                let mut resident = make();
                loop {
                    let task = match resident.rest() {
                        Some(rest) => tasks.recv_timeout(rest),
                        None => tasks.recv().map_err(RecvTimeoutError::from),
                    };
                    match task {
                        Ok(task) => task(&mut resident),
                        Err(RecvTimeoutError::Timeout) => resident.tick(),
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })?;
        Ok(Self(sender))
    }

    pub(super) async fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut S) -> T + Send + 'static,
    ) -> T {
        let (reply, answer) = oneshot::channel();
        let task: Task<S> = Box::new(move |resident| {
            if reply.send(work(resident)).is_err() {
                tracing::debug!("nobody waits for a finished desktop task");
            }
        });
        assert!(
            self.0.send(task).is_ok(),
            "invariant: a desktop thread outlives its owner"
        );
        answer
            .await
            .expect("invariant: a desktop thread answers every task")
    }
}
