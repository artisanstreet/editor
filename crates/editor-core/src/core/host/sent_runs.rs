use artisan_account::network::telemetry::TelemetryEvent;
use artisan_api::{Run, RunId, ThreadId};
use std::collections::{HashMap, HashSet};

struct Awaited {
    new_thread: bool,
    after: Option<RunId>,
}

#[derive(Default)]
pub(super) struct SentRuns {
    awaited: HashMap<ThreadId, Awaited>,
    followed: HashSet<RunId>,
    events: Vec<TelemetryEvent>,
}

impl SentRuns {
    pub(super) fn sent(&mut self, thread: ThreadId, new_thread: bool, current: Option<&Run>) {
        self.awaited.entry(thread).or_insert_with(|| Awaited {
            new_thread,
            after: current.map(|run| run.id.clone()),
        });
    }

    pub(super) fn saw(&mut self, run: &Run) {
        let started = self
            .awaited
            .get(&run.thread_id)
            .filter(|awaited| awaited.after.as_ref() != Some(&run.id))
            .map(|awaited| awaited.new_thread);
        if let Some(new_thread) = started {
            self.awaited.remove(&run.thread_id);
            self.followed.insert(run.id.clone());
            self.events
                .push(TelemetryEvent::run_started(run, new_thread));
        }
        if self.followed.contains(&run.id)
            && let Some(finished) = TelemetryEvent::run_finished(run)
        {
            self.followed.remove(&run.id);
            self.events.push(finished);
        }
    }

    pub(super) fn forget(&mut self, thread: &ThreadId) {
        self.awaited.remove(thread);
    }
}

impl super::HostData {
    pub(in crate::core) fn take_telemetry(&mut self) -> Vec<TelemetryEvent> {
        std::mem::take(&mut self.sent_runs.events)
    }
}
