use super::schedule::{self, Action};
use super::{RouteError, briefing, stimuli};
use crate::Hub;
use artisan_api::daemon::board::{Activity, Board, Condition, Entry, Source};
use artisan_api::daemon::{BOARD, ENABLED, HOUR, PROFILE, Profile, Role};
use artisan_api::{
    CreateThread, EngineConfig, EngineId, Envelope, Event, ItemKind, ProjectId, Seq, Timestamp,
    ToolKind,
};
use forge_store::daemon::{
    Activation, ActivationError, ChangesError, Conversation, Observation, ReadBoardError,
    ReminderError, UpdateBoardError,
};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

#[derive(Debug, thiserror::Error)]
enum ServiceError {
    #[error(transparent)]
    Activation(#[from] ActivationError),
    #[error(transparent)]
    Profile(#[from] RouteError),
    #[error(transparent)]
    Read(#[from] ReadBoardError),
    #[error(transparent)]
    Update(#[from] UpdateBoardError),
    #[error(transparent)]
    Changes(#[from] ChangesError),
    #[error(transparent)]
    Conversations(#[from] forge_store::daemon::ConversationsError),
    #[error(transparent)]
    ObservationThreads(#[from] forge_store::daemon::ObservationThreadsError),
    #[error(transparent)]
    Create(#[from] forge_store::CreateThreadError),
    #[error(transparent)]
    Scratch(#[from] crate::EnsureScratchProjectError),
    #[error(transparent)]
    Resolve(#[from] forge_store::ResolveTextError),
    #[error(transparent)]
    Observe(#[from] stimuli::ObserveError),
}

#[derive(Debug, thiserror::Error)]
enum ActionError {
    #[error(transparent)]
    Reminder(#[from] ReminderError),
    #[error(transparent)]
    Update(#[from] UpdateBoardError),
    #[error(transparent)]
    Briefing(#[from] briefing::BriefingError),
    #[error(transparent)]
    Respond(#[from] stimuli::RespondError),
    #[error(transparent)]
    Poll(#[from] stimuli::PollError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Wake {
    Skip,
    Schedule,
    Observe,
    Reload,
}

fn wake(event: &Event, active: bool) -> Wake {
    if matches!(event, Event::Reset)
        || matches!(event, Event::Setting { key, .. } if key == ENABLED)
    {
        return Wake::Reload;
    }
    if !active {
        return Wake::Skip;
    }
    if matches!(event, Event::Project { .. })
        || matches!(event, Event::ThreadRemoved { thread_id } if thread_id.is_daemon())
        || matches!(event, Event::Setting { key, .. } if key == PROFILE)
    {
        return Wake::Reload;
    }
    if matches!(event, Event::Setting { key, .. } if key == BOARD) {
        return Wake::Schedule;
    }
    if let Event::Item { item } = event
        && item.status.is_terminal()
        && (item.thread_id.is_daemon() && matches!(item.kind, ItemKind::AssistantMessage { .. })
            || matches!(
                item.kind,
                ItemKind::Tool {
                    tool: ToolKind::Shell { .. },
                    ..
                }
            ))
    {
        return Wake::Observe;
    }
    if matches!(event, Event::ItemState { status, .. } if status.is_terminal()) {
        return Wake::Observe;
    }
    Wake::Skip
}

fn notification(envelope: &Envelope, active: Option<&Active>) -> Wake {
    let pending = wake(&envelope.event, active.is_some());
    if pending == Wake::Schedule
        && let (Some(active), Some(seq)) = (active, envelope.seq)
        && seq <= active.scheduled_through
    {
        return Wake::Skip;
    }
    pending
}

fn queued(feed: &forge_store::Subscription, active: Option<&Active>, mut pending: Wake) -> Wake {
    for _ in 0..128 {
        match feed.try_recv() {
            Ok(envelope) => pending = pending.max(notification(&envelope, active)),
            Err(TryRecvError::Lagged(skipped)) => {
                tracing::debug!(skipped, "rescan Daemon changes");
                return Wake::Reload;
            }
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    pending
}

struct Active {
    since: Seq,
    profile: Profile,
    observed: Seq,
    scheduled_through: Seq,
}

fn subscribe(hub: &Hub, observing: bool) -> forge_store::Subscription {
    hub.store()
        .subscribe_only(move |event| wake(event, observing) != Wake::Skip)
}

impl Hub {
    pub(crate) fn start_daemon(&self) {
        let feed = subscribe(self, false);
        let hub = self.clone();
        self.inner.tasks.spawn(async move { run(hub, feed).await });
    }
}

type Job = std::pin::Pin<Box<dyn Future<Output = Result<(), UpdateBoardError>> + Send>>;

async fn finish(job: &mut Option<Job>) {
    let Some(running) = job.as_mut() else {
        return std::future::pending().await;
    };
    if let Err(error) = running.await {
        tracing::error!("reschedule Daemon work: {}", diagnostics::chain(&error));
    }
    *job = None;
}

async fn run(hub: Hub, mut feed: forge_store::Subscription) {
    let mut job = None;
    let mut active = None;
    let mut observing = false;
    let mut due = None;
    let mut pending = Wake::Reload;
    while !hub.inner.shutdown.is_cancelled() {
        pending = queued(&feed, active.as_ref(), pending);
        if pending != Wake::Skip {
            let alternate = (pending == Wake::Reload).then(|| subscribe(&hub, !observing));
            due = match process(&hub, &mut active, pending, &mut job).await {
                Ok(next) => next,
                Err(error) => {
                    tracing::error!("update Daemon: {}", diagnostics::chain(&error));
                    active = None;
                    Some(hub.store().now().saturating_add(30_000))
                }
            };
            if let Some(next) = alternate
                && observing != active.is_some()
            {
                observing = active.is_some();
                feed = next;
            }
        }
        pending = tokio::select! {
            biased;
            () = hub.inner.shutdown.cancelled() => break,
            () = finish(&mut job) => Wake::Schedule,
            () = hub.inner.daemon.notified() => Wake::Reload,
            () = schedule::wait(hub.store().now(), due) => if active.is_some() { Wake::Schedule } else { Wake::Reload },
            message = feed.recv() => match message {
                Ok(envelope) => notification(&envelope, active.as_ref()),
                Err(RecvError::Lagged(skipped)) => {
                    tracing::debug!(skipped, "rescan Daemon changes");
                    Wake::Reload
                }
                Err(RecvError::Closed) => break,
            }
        };
    }
    if job.is_some() {
        finish(&mut job).await;
    }
}

async fn process(
    hub: &Hub,
    state: &mut Option<Active>,
    pending: Wake,
    job: &mut Option<Job>,
) -> Result<Option<Timestamp>, ServiceError> {
    if hub
        .generation()
        .is_some_and(|generation| !generation.accepting())
    {
        *state = None;
        return Ok(None);
    }
    let through = hub.store().head();
    if pending == Wake::Reload {
        let Some(Activation { since, profile }) = hub.store().daemon_activation(None).await? else {
            *state = None;
            return Ok(None);
        };
        let observed = initialize(hub, since, &profile).await?;
        *state = Some(Active {
            since,
            profile,
            observed,
            scheduled_through: since,
        });
    }
    let Some(active) = state else {
        return Ok(None);
    };
    if matches!(pending, Wake::Reload | Wake::Observe) {
        while active.observed < through {
            let page = hub.store().daemon_changes(active.observed, through).await?;
            let Some(last) = page.items.last() else {
                active.observed = through;
                break;
            };
            let cursor = last.item.seq;
            if pending == Wake::Observe && active.profile != hub.daemon_profile().await? {
                hub.inner.daemon.notify_one();
                return Ok(None);
            }
            observe(hub, active, page.items, cursor).await?;
            active.observed = page.reached;
            if hub.inner.shutdown.is_cancelled() {
                return Ok(None);
            }
        }
    }
    active.scheduled_through = hub.store().head();
    let board = hub.store().daemon_board().await?;
    let now = hub.store().now();
    let Some(next) = schedule::next(&board, &active.profile, now, job.is_some()) else {
        return Ok(None);
    };
    if next.at > now {
        return Ok(Some(next.at));
    }
    if hub
        .store()
        .daemon_activation(Some(active.since))
        .await?
        .is_none_or(|current| current.profile != active.profile)
    {
        return Ok(None);
    }
    if matches!(next.action, Action::Remind(..)) {
        handle(hub, &board, &active.profile, next.action).await?;
    } else {
        let profile = active.profile.clone();
        let hub = hub.clone();
        *job = Some(Box::pin(async move {
            handle(&hub, &board, &profile, next.action).await
        }));
    }
    Ok(Some(now))
}

async fn handle(
    hub: &Hub,
    board: &Board,
    profile: &Profile,
    action: Action,
) -> Result<(), UpdateBoardError> {
    if let Err(error) = perform(hub, board, profile, &action).await {
        if matches!(
            error,
            ActionError::Briefing(briefing::BriefingError::Inference(
                super::inference::InferenceError::Superseded { .. }
            )) | ActionError::Respond(stimuli::RespondError::Classify(
                super::inference::InferenceError::Superseded { .. }
            ))
        ) {
            hub.inner.daemon.notify_one();
            return Ok(());
        }
        tracing::warn!("background work postponed: {}", diagnostics::chain(&error));
        postpone(hub, action, hub.store().now(), &error).await?;
    }
    Ok(())
}

async fn initialize(hub: &Hub, since: Seq, profile: &Profile) -> Result<Seq, ServiceError> {
    hub.ensure_scratch_project().await?;
    let store = hub.store();
    let conversations = store.daemon_conversations().await?;
    if conversations
        .iter()
        .any(|(_, conversation)| matches!(conversation, Conversation::Missing { .. }))
    {
        let config = hub
            .default_config()
            .await?
            .unwrap_or_else(|| EngineConfig::new(EngineId::Claude));
        for (project, conversation) in &conversations {
            let Conversation::Missing { name } = conversation else {
                continue;
            };
            let id = project.conversation();
            store
                .create_thread(CreateThread {
                    id,
                    project_id: project.clone(),
                    config: config.clone(),
                    title: Some(if project.is_scratch() {
                        profile.name.clone()
                    } else {
                        name.clone()
                    }),
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .await?;
        }
    }
    Ok(store
        .update_daemon(move |board| {
            if board.activation != since {
                board.pending.clear();
                board.activation = since;
                board.cursor = since;
            }
            let projects: std::collections::HashSet<_> =
                conversations.iter().map(|(id, _)| id).collect();
            for (project, conversation) in &conversations {
                if let Conversation::Existing {
                    last_message: Some(at),
                } = conversation
                {
                    board.observe_message(project, *at);
                }
            }
            board.retain_projects(|id| projects.contains(id));
            board.cursor
        })
        .await?)
}

async fn observe(
    hub: &Hub,
    active: &Active,
    mut items: Vec<Observation>,
    cursor: Seq,
) -> Result<(), ServiceError> {
    if items
        .iter()
        .all(|change| stimuli::unrelated_shell(&change.item))
    {
        items.clear();
    }
    let mut entries = Vec::new();
    let mut events = Vec::new();
    let threads = hub.store().observation_threads(&items).await?;
    let mut batch = stimuli::Batch::default();
    for Observation { item, input_cutoff } in items {
        let Some(thread) = threads.get(&item.thread_id) else {
            continue;
        };
        if thread.archived {
            continue;
        }
        if let ItemKind::AssistantMessage { text, .. } = &item.kind
            && thread.is_daemon()
        {
            let text = hub.store().daemon_summary(text).await?;
            if !text.is_empty() && text != "On it." {
                entries.push((
                    input_cutoff,
                    Entry {
                        project: thread.project_id.clone(),
                        source: Source {
                            thread: item.thread_id,
                            item: item.id,
                            seq: item.seq,
                        },
                        text,
                        at: item.updated_at,
                    },
                ));
            }
        } else if let Some(event) = batch.observe(hub, thread, &item, &active.profile).await? {
            events.push(event);
        }
    }
    let now = hub.store().now();
    let since = active.since;
    hub.store()
        .update_daemon(move |board| {
            if board.activation == since && board.cursor < cursor {
                for (input_cutoff, entry) in entries {
                    if input_cutoff > board.reset_after(&entry.project) {
                        board.update(entry, now);
                    }
                }
                for event in events {
                    event.apply(board, now);
                }
                board.cursor = cursor;
            }
        })
        .await?;
    Ok(())
}

async fn perform(
    hub: &Hub,
    board: &Board,
    profile: &Profile,
    action: &Action,
) -> Result<(), ActionError> {
    match action {
        Action::Remind(id, watch) => hub.store().deliver_daemon_reminder(id, watch).await?,
        Action::Summary => briefing::rewrite(hub, board).await?,
        Action::Remember(project) => briefing::remember(hub, project, board).await?,
        Action::Poll(project) => stimuli::poll(hub, profile, board, project).await?,
        Action::Respond(incident) => stimuli::respond(hub, profile, board, incident).await?,
    }
    Ok(())
}

async fn postpone(
    hub: &Hub,
    todo: Action,
    now: Timestamp,
    error: &ActionError,
) -> Result<(), UpdateBoardError> {
    let when = now.saturating_add(HOUR);
    let detail = match error {
        ActionError::Poll(_) => "Couldn’t check GitHub. Check gh and repository access.",
        ActionError::Briefing(_) => {
            "Saved the latest messages. The background update will retry later."
        }
        ActionError::Respond(_) => {
            "Couldn’t process a project update. Check available models and limits."
        }
        ActionError::Reminder(_) | ActionError::Update(_) => {
            "Couldn’t deliver the update. Will retry later."
        }
    }
    .to_owned();
    hub.store()
        .update_daemon(move |board| {
            let (project, role) = match todo {
                Action::Remind(id, watch) => {
                    if let Some(stored) = board.watches.get_mut(&id)
                        && *stored == watch
                    {
                        stored.condition = Condition::Reminder { at: when };
                    }
                    (watch.project, Role::Stimuli)
                }
                Action::Summary => {
                    board.summary_due = Some(when);
                    board.requested = false;
                    (ProjectId::scratch(), Role::Summary)
                }
                Action::Remember(project) => {
                    if let Some(due) = board.memory_due.get_mut(&project) {
                        *due = when;
                    }
                    (project, Role::Memory)
                }
                Action::Poll(project) => {
                    if let Some(due) = board.poll_due.get_mut(&project) {
                        *due = when;
                    }
                    (project, Role::Stimuli)
                }
                Action::Respond(incident) => {
                    if let Some(event) = board
                        .pending
                        .iter_mut()
                        .find(|pending| pending.id == incident.id)
                    {
                        event.due = when;
                    }
                    (incident.project, Role::Stimuli)
                }
            };
            let detail = artisan_api::daemon::board::Detail::Note(detail);
            if !board.activity.front().is_some_and(|event| {
                event.detail == detail && event.project == project && event.role == role
            }) {
                board.record(Activity {
                    at: now,
                    role,
                    project,
                    detail,
                    thread: None,
                });
            }
        })
        .await
}

#[cfg(test)]
#[path = "../../tests/daemon/service/wake.rs"]
mod tests;
