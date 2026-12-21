use artisan_api::daemon::board::{Board, Condition, Incident, Watch};
use artisan_api::daemon::{HOUR, Profile};
use artisan_api::{ItemId, ProjectId, Timestamp};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Remind(ItemId, Watch),
    Respond(Incident),
    Poll(ProjectId),
    Summary,
    Remember(ProjectId),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Next {
    pub at: Timestamp,
    pub action: Action,
}

fn after_quiet(profile: &Profile, project: &ProjectId, at: Timestamp) -> Timestamp {
    if !profile.quiet(project, at) {
        return at;
    }
    let next = at.div_euclid(HOUR).saturating_add(1).saturating_mul(HOUR);
    (0..24)
        .map(|hour| next.saturating_add(hour * HOUR))
        .find(|&time| !profile.quiet(project, time))
        .expect("invariant: each quiet period ends within a day")
}

pub(super) fn next(board: &Board, profile: &Profile, now: Timestamp, busy: bool) -> Option<Next> {
    let mut selected: Option<Next> = None;
    let mut consider = |project: &ProjectId, at: Timestamp, action: Action| {
        let at = after_quiet(profile, project, at.max(now));
        if selected.as_ref().is_none_or(|chosen| chosen.at > at) {
            selected = Some(Next { at, action });
        }
    };
    for (id, watch) in &board.watches {
        if let Condition::Reminder { at } = watch.condition {
            consider(
                &watch.project,
                at,
                Action::Remind(id.clone(), watch.clone()),
            );
        }
    }
    if !profile.paused && !busy {
        for incident in &board.pending {
            consider(
                &incident.project,
                incident.due,
                Action::Respond(incident.clone()),
            );
        }
        for (project, &at) in &board.poll_due {
            consider(project, at, Action::Poll(project.clone()));
        }
        if let Some(at) = board.summary_due {
            let allowed = board
                .briefing
                .as_ref()
                .filter(|_| !board.requested)
                .map_or(at, |last| last.written.saturating_add(HOUR).max(at));
            consider(&ProjectId::scratch(), allowed, Action::Summary);
        }
        for (project, &at) in &board.memory_due {
            consider(project, at, Action::Remember(project.clone()));
        }
    }
    selected
}

pub(super) async fn wait(now: Timestamp, at: Option<Timestamp>) {
    match at {
        Some(at) => {
            let millis = at.saturating_sub(now).max(0).unsigned_abs();
            tokio::time::sleep(std::time::Duration::from_millis(millis)).await;
        }
        None => std::future::pending().await,
    }
}
