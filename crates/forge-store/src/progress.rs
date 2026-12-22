use rusqlite::Connection;
use std::sync::Arc;
use std::time::{Duration, Instant};

const OPERATIONS_PER_CHECK: i32 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Backup { version: usize },
    SetAside { found: usize },
    CopyAhead { version: usize },
    Migration { next: usize },
    RecallIndex,
}

impl Step {
    const fn upgrades(self) -> bool {
        match self {
            Self::Backup { .. } | Self::SetAside { .. } | Self::Migration { .. } => true,
            Self::CopyAhead { .. } | Self::RecallIndex => false,
        }
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backup { version } => {
                write!(f, "backing up schema {version} before Forge serves")
            }
            Self::SetAside { found } => write!(f, "setting schema {found} aside"),
            Self::CopyAhead { version } => {
                write!(f, "copying schema {version} while Forge runs")
            }
            Self::Migration { next } => {
                write!(f, "upgrading to schema {next} before Forge serves")
            }
            Self::RecallIndex => f.write_str("preparing the recall index before Forge serves"),
        }
    }
}

#[derive(Clone)]
pub struct Progress {
    every: Duration,
    heartbeat: Arc<dyn Fn() + Send + Sync>,
}

impl Progress {
    #[must_use]
    pub(crate) fn every(every: Duration) -> Self {
        Self {
            every,
            heartbeat: Arc::new(|| {}),
        }
    }

    #[must_use]
    pub fn with_heartbeat(self, heartbeat: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            heartbeat: Arc::new(heartbeat),
            ..self
        }
    }
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Progress")
            .field("every", &self.every)
            .finish_non_exhaustive()
    }
}

pub(crate) struct Pulse {
    step: Step,
    every: Duration,
    started: Instant,
    reported: Instant,
    heartbeat: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Pulse {
    pub(crate) fn start(step: Step, pace: &Progress) -> Self {
        let heartbeat = step.upgrades().then(|| Arc::clone(&pace.heartbeat));
        if let Some(heartbeat) = &heartbeat {
            heartbeat();
        }
        let started = Instant::now();
        Self {
            step,
            every: pace.every,
            started,
            reported: started,
            heartbeat,
        }
    }

    pub(crate) fn beat(&mut self) {
        if self.reported.elapsed() < self.every {
            return;
        }
        self.reported = Instant::now();
        tracing::info!(
            elapsed_s = self.started.elapsed().as_secs(),
            "still {}",
            self.step
        );
        if let Some(heartbeat) = &self.heartbeat {
            heartbeat();
        }
    }
}

pub(crate) fn watch(conn: &mut Connection, step: Step, pace: &Progress) -> rusqlite::Result<()> {
    let mut pulse = Pulse::start(step, pace);
    conn.progress_handler(
        OPERATIONS_PER_CHECK,
        Some(move || {
            pulse.beat();
            false
        }),
    )
}

pub(crate) fn unwatch(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.progress_handler(0, None::<fn() -> bool>)
}

#[cfg(test)]
#[path = "../tests/progress/unit.rs"]
mod tests;
