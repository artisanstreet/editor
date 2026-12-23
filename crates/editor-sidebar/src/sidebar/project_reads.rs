use artisan_api::{ProjectId, Timestamp};
use editor_core::host::ReadStanding;
use editor_core::{Core, HostId};
use std::collections::BTreeSet;
use web_time::Instant;

#[derive(Clone, Copy)]
struct Retry {
    due: Instant,
    at: Timestamp,
}

impl Retry {
    fn on(core: &Core, due: Instant) -> Self {
        let wait = due.saturating_duration_since(core.clock().now());
        let millis = i64::try_from(wait.as_nanos().div_ceil(1_000_000))
            .expect("invariant: a failed read is retried within seconds");
        Self {
            due,
            at: core.clock().timestamp().saturating_add(millis),
        }
    }
}

#[derive(Default)]
pub(super) struct ProjectReads {
    unanswered: BTreeSet<(HostId, ProjectId)>,
    retry: Option<Retry>,
}

impl ProjectReads {
    pub(super) fn show(&mut self, core: &mut Core, shown: BTreeSet<(HostId, ProjectId)>) -> bool {
        for (id, project) in &shown {
            if let Some(host) = core.host_mut(id) {
                host.load_project_icon(project);
            }
        }
        self.unanswered = shown;
        self.follow(core)
    }

    pub(super) fn follow(&mut self, core: &mut Core) -> bool {
        let now = core.clock().now();
        let mut due: Option<Instant> = None;
        self.unanswered.retain(|(id, project)| {
            let Some(host) = core.host_mut(id).filter(|host| host.is_live()) else {
                return false;
            };
            if host.repository_standing(project).wants_read(now) {
                host.load_repository(project, false);
            }
            if host.project_icon_standing(project).wants_read(now) {
                host.load_project_icon(project);
            }
            let standings = [
                host.repository_standing(project),
                host.project_icon_standing(project),
            ];
            due = standings
                .into_iter()
                .filter_map(|standing| standing.retries_after(now))
                .chain(due)
                .min();
            !standings.into_iter().all(ReadStanding::answered)
        });
        let moved = due.is_some() && due != self.retry.map(|retry| retry.due);
        self.retry = due.map(|due| Retry::on(core, due));
        moved
    }

    pub(super) fn next_retry(&self) -> Option<Timestamp> {
        self.retry.map(|retry| retry.at)
    }
}
