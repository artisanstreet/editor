use super::{HostData, HostEvent};
use artisan_api::{Project, Thread};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSnapshot {
    projects: Vec<Project>,
    threads: Vec<Thread>,
}

impl HostData {
    pub(super) fn publish_snapshot(&self) {
        let snapshot = ThreadSnapshot {
            projects: self.projects.values().cloned().collect(),
            threads: self.threads.values().cloned().collect(),
        };
        self.pending_events
            .push(HostEvent::Snapshot(Arc::new(snapshot)));
    }

    pub(crate) fn restore_snapshot(&mut self, snapshot: ThreadSnapshot) {
        if !self.threads.is_empty() || !self.projects.is_empty() {
            return;
        }
        if !snapshot.projects.is_empty() || !snapshot.threads.is_empty() {
            self.cached_snapshot = true;
        }
        self.projects = snapshot
            .projects
            .into_iter()
            .map(|project| (project.id.clone(), project))
            .collect();
        self.threads = snapshot
            .threads
            .into_iter()
            .map(|thread| (thread.id.clone(), thread))
            .collect();
    }
}
