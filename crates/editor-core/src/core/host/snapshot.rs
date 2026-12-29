use super::{HostData, by_thread};
use artisan_api::{
    Envelope, Event, ItemId, PendingItem, Project, Run, Seq, Thread, ThreadCursor, ThreadId,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThreadSnapshot {
    cursor: Option<Seq>,
    projects: Vec<Project>,
    threads: Vec<Thread>,
    next: Option<ThreadCursor>,
    runs: Vec<Run>,
    waiting: Vec<PendingItem>,
    holders: Vec<PendingItem>,
}

impl ThreadSnapshot {
    pub(super) const fn cursor(&self) -> Option<Seq> {
        self.cursor
    }
}

pub(super) enum Checkpoint {
    Empty,
    Preview,
    Saved(Seq),
    Changed(Seq),
}

impl Checkpoint {
    pub(super) const fn loaded(&self) -> bool {
        !matches!(self, Self::Empty)
    }

    pub(super) const fn outdated(&mut self) {
        if let Self::Saved(seq) = *self {
            *self = Self::Changed(seq);
        }
    }

    const fn cursor(&self) -> Option<Seq> {
        match self {
            Self::Empty | Self::Preview => None,
            Self::Saved(seq) | Self::Changed(seq) => Some(*seq),
        }
    }

    pub(super) fn observe(&mut self, envelope: &Envelope) {
        if let (Some(current), Some(seq)) = (self.cursor(), envelope.seq)
            && matches!(
                envelope.event,
                Event::Thread { .. }
                    | Event::Project { .. }
                    | Event::ThreadRemoved { .. }
                    | Event::Run { .. }
                    | Event::ItemState { .. }
                    | Event::Item { .. }
            )
        {
            *self = Self::Changed(current.max(seq));
        }
    }
}

fn pending(groups: &HashMap<ThreadId, BTreeSet<ItemId>>) -> Vec<PendingItem> {
    groups
        .iter()
        .flat_map(|(thread, ids)| {
            ids.iter().map(|id| PendingItem {
                id: id.clone(),
                thread_id: thread.clone(),
            })
        })
        .collect()
}

impl HostData {
    #[must_use]
    pub const fn snapshot_head(&self) -> Option<Seq> {
        self.checkpoint.cursor()
    }

    pub(crate) fn take_unsaved_snapshot(&mut self) -> Option<ThreadSnapshot> {
        let Checkpoint::Changed(head) = self.checkpoint else {
            return None;
        };
        if self.admitted() != 0 {
            return None;
        }
        self.checkpoint = Checkpoint::Saved(head);
        let page = self.thread_page(false);
        Some(ThreadSnapshot {
            cursor: page.at_latest().then_some(head),
            projects: self.projects.values().cloned().collect(),
            threads: self
                .threads
                .keys()
                .filter(|id| !self.is_provisional(id))
                .filter_map(|id| self.confirmed_thread(id).cloned())
                .collect(),
            next: page.continuation(),
            runs: self
                .runs
                .values()
                .cloned()
                .map(|mut run| {
                    run.session_id = None;
                    run.config = None;
                    run
                })
                .collect(),
            waiting: pending(&self.waiting),
            holders: pending(&self.turn_holders),
        })
    }

    pub(super) fn restore_snapshot(&mut self, snapshot: ThreadSnapshot) {
        let ordered = snapshot
            .threads
            .iter()
            .all(|thread| thread.prompted_at.is_some());
        self.checkpoint = match snapshot.cursor {
            Some(seq) if ordered => Checkpoint::Saved(seq),
            Some(_) => Checkpoint::Preview,
            None if snapshot.projects.is_empty() && snapshot.threads.is_empty() => {
                Checkpoint::Empty
            }
            None => Checkpoint::Preview,
        };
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
        self.runs = snapshot
            .runs
            .into_iter()
            .map(|run| (run.thread_id.clone(), run))
            .collect();
        self.waiting = by_thread(snapshot.waiting);
        self.turn_holders = by_thread(snapshot.holders);
        if self.checkpoint.loaded() {
            self.reset_thread_pages(snapshot.next);
        }
    }
}
