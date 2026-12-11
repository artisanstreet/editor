use std::time::Duration;
use web_time::Instant;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Stopwatch(Instant);

impl Stopwatch {
    pub(crate) fn start() -> Self {
        Self(Instant::now())
    }

    pub(crate) fn measured(self) -> Duration {
        self.0.elapsed()
    }
}
