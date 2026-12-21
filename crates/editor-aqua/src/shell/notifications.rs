use crate::core::{HostId, HostSwitch};
use aqua::prelude::Notification;
use artisan_api::daemon::{
    Profile,
    board::{Announcement, Board},
};
use artisan_api::{ProjectId, Run, RunStatus, Seq, Thread, ThreadId};
use std::collections::{HashMap, HashSet};

pub trait NotificationHost {
    fn id(&self) -> &HostId;
    fn is_live(&self) -> bool;
    fn threads(&self) -> &HashMap<ThreadId, Thread>;
    fn run(&self, thread: &ThreadId) -> Option<&Run>;
    fn is_working(&self, thread: &ThreadId) -> bool;
    fn is_waiting(&self, thread: &ThreadId) -> bool;
    fn is_deleted(&self, thread: &ThreadId) -> bool;
    fn switch(&self, switch: HostSwitch) -> bool;
    fn daemon(&self) -> Option<(&Profile, &Board)> {
        None
    }
    fn label(&self, project: &ProjectId) -> String {
        project.to_string()
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Mark {
    working: bool,
    waiting: bool,
}

#[derive(Default)]
pub struct Notifications {
    marks: HashMap<HostId, Option<HashMap<ThreadId, Mark>>>,
    posted: HashMap<HostId, HashSet<ThreadId>>,
    cursors: HashMap<HostId, Seq>,
}

impl std::fmt::Debug for Notifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifications").finish_non_exhaustive()
    }
}

impl Notifications {
    pub fn reset(&mut self, host: &impl NotificationHost) {
        let baseline = host.is_live().then(|| {
            host.threads()
                .keys()
                .filter_map(|id| {
                    let mark = mark(host, id);
                    (mark.working || mark.waiting).then(|| (id.clone(), mark))
                })
                .collect()
        });
        self.marks.insert(host.id().clone(), baseline);
        if let Some((_, board)) = host.daemon() {
            self.cursors.insert(host.id().clone(), board.cursor);
        } else {
            self.cursors.remove(host.id());
        }
    }

    pub fn sync_connection(
        &mut self,
        host: &impl NotificationHost,
        watching: Option<&ThreadId>,
        enabled: bool,
    ) -> Vec<Notification> {
        if !host.is_live() || !matches!(self.marks.get(host.id()), Some(Some(_))) {
            self.reset(host);
            return Vec::new();
        }
        let Some((profile, board)) = host.daemon() else {
            self.cursors.remove(host.id());
            return Vec::new();
        };
        let cursor = self
            .cursors
            .entry(host.id().clone())
            .or_insert(board.cursor);
        let previous = std::mem::replace(cursor, board.cursor);
        if !enabled || board.cursor <= previous {
            return Vec::new();
        }
        board
            .recent
            .values()
            .filter_map(|entry| {
                let thread = &entry.source.thread;
                if entry.source.seq <= previous
                    || watching == Some(thread)
                    || host.is_deleted(thread)
                    || host
                        .threads()
                        .get(thread)
                        .is_some_and(|info| info.archived || info.read_seq >= entry.source.seq)
                    || profile.quiet(&entry.project, entry.at)
                {
                    return None;
                }
                let body = match entry.source.item.announcement()? {
                    Announcement::Reminder => "You have a reminder.",
                    Announcement::Incident if profile.notifications(&entry.project) => {
                        "There’s a new project update."
                    }
                    Announcement::Incident => return None,
                };
                Some(self.post(host, thread, host.label(&entry.project), body.to_owned()))
            })
            .collect()
    }

    fn post(
        &mut self,
        host: &impl NotificationHost,
        thread: &ThreadId,
        title: String,
        body: String,
    ) -> Notification {
        self.posted
            .entry(host.id().clone())
            .or_default()
            .insert(thread.clone());
        Notification {
            tag: tag(host.id(), thread),
            title,
            body,
            actions: Vec::new(),
        }
    }

    pub(crate) fn retain_hosts(&mut self, live: &[HostId]) -> Vec<String> {
        self.marks.retain(|id, _| live.contains(id));
        self.cursors.retain(|id, _| live.contains(id));
        let mut gone = Vec::new();
        self.posted.retain(|host, threads| {
            let keep = live.contains(host);
            if !keep {
                gone.extend(threads.iter().map(|thread| tag(host, thread)));
            }
            keep
        });
        gone
    }

    fn withdraw(&mut self, host: &impl NotificationHost) -> Vec<String> {
        let mut settled = Vec::new();
        if let Some(threads) = self.posted.get_mut(host.id()) {
            threads.retain(|thread| {
                let wanted = wanted(host, thread);
                if !wanted {
                    settled.push(tag(host.id(), thread));
                }
                wanted
            });
        }
        settled
    }

    fn withdraw_thread(&mut self, host: &impl NotificationHost, thread: &ThreadId) -> Vec<String> {
        let posted = self
            .posted
            .get_mut(host.id())
            .is_some_and(|threads| !wanted(host, thread) && threads.remove(thread));
        if posted {
            vec![tag(host.id(), thread)]
        } else {
            Vec::new()
        }
    }

    fn observe(
        &mut self,
        host: &impl NotificationHost,
        thread: &ThreadId,
        watching: Option<&ThreadId>,
    ) -> Option<Notification> {
        if !host.is_live() {
            self.marks.insert(host.id().clone(), None);
            return None;
        }
        let now = mark(host, thread);
        let marks = self
            .marks
            .entry(host.id().clone())
            .or_insert_with(|| Some(HashMap::new()))
            .as_mut()?;
        let previous = if now.working || now.waiting {
            marks.insert(thread.clone(), now)
        } else {
            marks.remove(thread)
        }
        .unwrap_or_default();
        if watching == Some(thread) {
            return None;
        }
        let info = host.threads().get(thread)?;
        if info.parent_thread_id.is_some() {
            return None;
        }
        let daemon = if info.is_daemon() {
            let (profile, _) = host.daemon()?;
            if !now.waiting
                && (!profile.notifications(&info.project_id)
                    || profile.quiet(&info.project_id, info.activity_at))
            {
                return None;
            }
            Some(profile)
        } else {
            None
        };
        let engine = daemon.map_or_else(
            || info.config.engine.display_name(),
            |profile| profile.name.as_str(),
        );
        let body = if now.waiting && !previous.waiting {
            format!("{engine} asked you a question.")
        } else if previous.working && !now.working && !info.background_work {
            match host.run(thread).map(Run::status) {
                Some(RunStatus::Done) => "Finished.".to_owned(),
                Some(RunStatus::Failed) if info.parked_until.is_some() => return None,
                Some(RunStatus::Failed) => format!("{engine} ran into an error."),
                Some(RunStatus::Interrupted) if host.switch(HostSwitch::ContinueAfterRestart) => {
                    return None;
                }
                Some(RunStatus::Interrupted) => "Stopped because Forge shut down.".to_owned(),
                Some(RunStatus::Refused) => format!("{engine} declined to continue."),
                _ => return None,
            }
        } else {
            return None;
        };
        let title = if daemon.is_some() {
            host.label(&info.project_id)
        } else {
            info.title.clone().unwrap_or_else(|| "A thread".into())
        };
        Some(self.post(host, thread, title, body))
    }
}

fn wanted(host: &impl NotificationHost, thread: &ThreadId) -> bool {
    host.is_waiting(thread)
        || !host.is_deleted(thread)
            && host
                .threads()
                .get(thread)
                .is_none_or(|info| !info.archived && info.is_unread())
}

fn mark(host: &impl NotificationHost, thread: &ThreadId) -> Mark {
    Mark {
        working: if thread.is_daemon() {
            host.run(thread).is_some_and(|run| run.status().is_live())
        } else {
            host.is_working(thread)
        },
        waiting: host.is_waiting(thread),
    }
}

pub fn tag(host: &HostId, thread: &ThreadId) -> String {
    format!("{host}|{}", thread.0)
}

pub(crate) fn parse_tag(tag: &str) -> Option<(HostId, ThreadId)> {
    let (host, thread) = tag.split_once('|')?;
    Some((HostId(host.to_owned()), ThreadId(thread.to_owned())))
}

#[derive(Debug)]
pub struct NotificationChanges {
    pub withdraw: Vec<String>,
    pub show: Option<Notification>,
}

impl Notifications {
    pub fn thread_changed(
        &mut self,
        host: &impl NotificationHost,
        thread: &ThreadId,
        watching: Option<&ThreadId>,
        enabled: bool,
    ) -> NotificationChanges {
        let withdraw = self.withdraw_thread(host, thread);
        let notification = self.observe(host, thread, watching);
        NotificationChanges {
            withdraw,
            show: notification.filter(|_| enabled),
        }
    }

    pub fn host_reset(&mut self, host: &impl NotificationHost) -> Vec<String> {
        self.reset(host);
        self.withdraw(host)
    }
}

impl NotificationHost for crate::core::HostData {
    fn daemon(&self) -> Option<(&Profile, &Board)> {
        self.switch(HostSwitch::Daemon)
            .then(|| (self.settings.daemon_profile(), self.settings.daemon_board()))
    }

    fn label(&self, project: &ProjectId) -> String {
        super::daemon::label(self, project)
    }
    fn id(&self) -> &HostId {
        &self.id
    }
    fn is_live(&self) -> bool {
        self.is_live()
    }
    fn threads(&self) -> &HashMap<ThreadId, Thread> {
        &self.threads
    }
    fn run(&self, thread: &ThreadId) -> Option<&Run> {
        self.runs.get(thread)
    }
    fn is_working(&self, thread: &ThreadId) -> bool {
        self.is_working(thread)
    }
    fn is_waiting(&self, thread: &ThreadId) -> bool {
        self.is_waiting(thread)
    }
    fn is_deleted(&self, thread: &ThreadId) -> bool {
        matches!(
            self.thread_unavailable(thread),
            Some(crate::core::ThreadUnavailable::Deleted)
        )
    }
    fn switch(&self, switch: HostSwitch) -> bool {
        self.switch(switch)
    }
}
