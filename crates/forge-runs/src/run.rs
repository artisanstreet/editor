use crate::Hub;
use crate::launch::LaunchSession;
use crate::turns::{AfterStop, Phase};
use artisan_api::{
    Answer, Decision, EngineConfig, EngineId, ItemId, ItemKind, LiveTarget, ModelSwitch,
    NamedModel, Permissions, Run, RunId, RunOutcome, RunState, RunStatus, Status, ThreadId,
    ToolKind, UpdateThread, Usage,
};
use forge_engines::{EngineEvent, Input, LiveKind, Outcome, RunIo, Turn, UserInput};
use forge_store::{LaunchInputs, LaunchInputsError, LaunchRun, NewItem};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum PrepareError {
    #[error("{} is not installed", engine.display_name())]
    NotInstalled { engine: EngineId },
    #[error("find the account thread {thread} runs on")]
    Account {
        thread: ThreadId,
        #[source]
        source: forge_engines::UnknownAccount,
    },
    #[error("{engine} is turned off. Turn it on in Settings to use it.")]
    EngineDisabled { engine: EngineId },
    #[error(transparent)]
    Gateway(Box<crate::gateway::GatewayError>),
    #[error("prepare the folder of thread {thread}")]
    Folder {
        thread: ThreadId,
        #[source]
        source: Box<crate::scratch::ThreadFolderError>,
    },
    #[error("create the image folder {} of thread {thread}", path.display())]
    ImageFolder {
        thread: ThreadId,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("prepare the image folder of thread {thread}")]
    ImageFolderTask {
        thread: ThreadId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("read what {engine} gets at launch")]
    Customisation {
        engine: EngineId,
        #[source]
        source: Box<crate::extensions::CustomisationError>,
    },
    #[error("prepare {engine}'s home")]
    HomeTask {
        engine: EngineId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error(transparent)]
    HomesLock(#[from] crate::extensions::HomesLockError),
    #[error("write {engine}'s home")]
    Materialize {
        engine: EngineId,
        #[source]
        source: Box<forge_engines::MaterializeError>,
    },
    #[error(transparent)]
    ReadSetting(#[from] forge_store::ReadSettingError),
    #[error("read the launch settings for {engine}")]
    LaunchSettings {
        engine: EngineId,
        #[source]
        source: forge_store::ReadSettingsError,
    },
    #[error("read the model customizations for {engine}")]
    Customizations {
        engine: EngineId,
        #[source]
        source: artisan_api::ModelCustomizationsError,
    },
}

#[derive(Debug)]
pub(crate) enum Inbound {
    Steer(crate::images::Message, artisan_api::Steer),
    Answer { key: String, answer: Answer },
    ClearGoal,
    SetPermissions(Permissions),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DriveError {
    #[error(transparent)]
    Route(#[from] crate::daemon::RouteError),
    #[error(transparent)]
    PendingTurn(#[from] forge_store::PendingTurnError),
    #[error("thread {thread} was removed before its run started")]
    ThreadGone { thread: ThreadId },
    #[error(transparent)]
    Launch(#[from] LaunchInputsError),
    #[error(transparent)]
    CancelledItems(#[from] forge_store::CancelledItemsError),
    #[error(transparent)]
    Begin(#[from] forge_store::BeginRunError),
    #[error(transparent)]
    DropWake(#[from] forge_store::TakeContinueError),
}

impl DriveError {
    pub(crate) const fn retry_later(&self) -> bool {
        match self {
            Self::PendingTurn(_)
            | Self::Launch(LaunchInputsError::Carried(_))
            | Self::Begin(_)
            | Self::DropWake(_) => true,
            Self::Route(_)
            | Self::ThreadGone { .. }
            | Self::Launch(LaunchInputsError::Previous(_) | LaunchInputsError::Child(_))
            | Self::CancelledItems(_) => false,
        }
    }
}

enum Ending {
    DiskFull(String),
    Finished(Outcome),
    Stopped(Cleanup),
}

enum Cleanup {
    Confirmed,
    Failed(String),
    Unconfirmed,
}

impl Ending {
    fn after_stop(outcome: &Outcome) -> Self {
        Self::Stopped(outcome.failure().map_or(Cleanup::Confirmed, |failure| {
            Cleanup::Failed(failure.message.clone())
        }))
    }

    fn stopped_by_user(self) -> Self {
        match self {
            Self::DiskFull(message) => Self::Stopped(Cleanup::Failed(message)),
            Self::Finished(Outcome::Failed(failure)) => {
                Self::Stopped(Cleanup::Failed(failure.message))
            }
            kept @ (Self::Finished(Outcome::Done | Outcome::Cancelled | Outcome::Refused)
            | Self::Stopped(_)) => kept,
        }
    }

    fn unconfirmed(self) -> Self {
        match self {
            Self::Stopped(Cleanup::Confirmed | Cleanup::Unconfirmed) => {
                Self::Stopped(Cleanup::Unconfirmed)
            }
            Self::Stopped(Cleanup::Failed(error)) => {
                Self::Stopped(Cleanup::Failed(format!("{error}\n\n{STOP_UNCONFIRMED}")))
            }
            Self::DiskFull(message) => Self::DiskFull(format!("{message}\n\n{STOP_UNCONFIRMED}")),
            Self::Finished(Outcome::Failed(mut failure)) => {
                failure.message = format!("{}\n\n{STOP_UNCONFIRMED}", failure.message);
                Self::Finished(Outcome::Failed(failure))
            }
            Self::Finished(Outcome::Done | Outcome::Cancelled | Outcome::Refused) => {
                Self::Finished(Outcome::failed(STOP_UNCONFIRMED))
            }
        }
    }

    fn failed_cleanup(self, error: String) -> Self {
        match self {
            Self::Stopped(_) => Self::Stopped(Cleanup::Failed(error)),
            Self::DiskFull(message) => Self::DiskFull(format!("{message}\n\n{error}")),
            Self::Finished(_) => Self::Finished(Outcome::failed(error)),
        }
    }

    fn into_error(self) -> Option<String> {
        match self {
            Self::DiskFull(message) | Self::Stopped(Cleanup::Failed(message)) => Some(message),
            Self::Finished(Outcome::Failed(failure)) => Some(failure.message),
            Self::Stopped(Cleanup::Unconfirmed) => Some(STOP_UNCONFIRMED.to_owned()),
            Self::Stopped(Cleanup::Confirmed)
            | Self::Finished(Outcome::Done | Outcome::Cancelled | Outcome::Refused) => None,
        }
    }

    fn run_outcome(&self, stopped_by: Option<StoppedBy>, run: &RunId) -> RunOutcome {
        match (self, stopped_by) {
            (Self::DiskFull(_), _) => RunOutcome::Failed,
            (Self::Stopped(_), Some(StoppedBy::User)) => RunOutcome::Cancelled,
            (Self::Stopped(_), Some(StoppedBy::Shutdown)) => RunOutcome::Interrupted,
            (Self::Stopped(_), None) => {
                unreachable!("invariant: run {run} stopped without a Stop or a shutdown")
            }
            (Self::Finished(outcome), _) => match outcome.run_outcome() {
                RunOutcome::Cancelled if stopped_by == Some(StoppedBy::Shutdown) => {
                    RunOutcome::Interrupted
                }
                ended @ (RunOutcome::Done
                | RunOutcome::Cancelled
                | RunOutcome::Failed
                | RunOutcome::Interrupted
                | RunOutcome::Refused) => ended,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StoppedBy {
    User,
    Shutdown,
}

const STOP_UNCONFIRMED: &str = "The engine did not confirm it stopped within 45 seconds; underlying work may still be running.";

#[derive(Debug, thiserror::Error)]
enum ExecuteError {
    #[error(transparent)]
    Context(#[from] crate::daemon::ContextError),
    #[error("hand the history of thread {thread} to the new session")]
    Handoff {
        thread: ThreadId,
        #[source]
        source: Box<crate::handoff::ContextError>,
    },
    #[error(transparent)]
    Input(#[from] crate::InputError),
    #[error(transparent)]
    Prepare(#[from] PrepareError),
}

#[derive(Debug, thiserror::Error)]
enum ApplyError {
    #[error(transparent)]
    SaveRun(#[from] forge_store::UpsertRunError),
    #[error(transparent)]
    Title(#[from] forge_store::UpdateThreadError),
    #[error(transparent)]
    SaveItem(#[from] forge_store::UpsertItemError),
    #[error(transparent)]
    Status(#[from] forge_store::SetItemStatusError),
    #[error(transparent)]
    Accept(#[from] forge_store::AcceptInputsError),
    #[error(transparent)]
    Address(#[from] forge_store::AgentByAddressError),
    #[error(transparent)]
    Targets(#[from] forge_store::AgentTargetsError),
    #[error(transparent)]
    ReadThread(#[from] forge_store::ReadThreadError),
    #[error(transparent)]
    ReadItem(#[from] forge_store::ReadItemError),
    #[error(transparent)]
    CheckNotice(#[from] forge_store::NeedsRootNoticeError),
    #[error(transparent)]
    AgentLabels(#[from] forge_store::AgentLabelsError),
    #[error(transparent)]
    ByNative(#[from] forge_store::ItemByNativeError),
    #[error(transparent)]
    Reopen(#[from] forge_store::ReopenAgentError),
    #[error(transparent)]
    StoreImage(forge_store::PutImageFileError),
}

#[derive(Debug, thiserror::Error)]
enum UnkeepableImage {
    #[error("Forge couldn't read the image at {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the image at {path} is not a regular file")]
    NotRegular { path: PathBuf },
    #[error("Forge couldn't keep the image at {path}")]
    Refused {
        path: PathBuf,
        #[source]
        source: forge_store::PutImageFileError,
    },
}

enum ImageFailure {
    Unkeepable(UnkeepableImage),
    Store(forge_store::PutImageFileError),
}

fn carried_usage(carried: Option<&Run>, config: &EngineConfig) -> Usage {
    Usage {
        cache_ttl_seconds: carried
            .filter(|run| run.model == config.model)
            .and_then(|run| run.usage.cache_ttl_seconds),
        context_used: carried.and_then(|run| run.usage.context_used),
        context_window: carried
            .filter(|run| run.model == config.model)
            .and_then(|run| run.usage.context_window),
        ..Usage::default()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Attention {
    ThreadOnly,
    #[default]
    CheckAgent,
}

impl Attention {
    pub(crate) async fn changed(self, hub: &Hub, thread: &ThreadId) {
        match self {
            Self::ThreadOnly => hub.agent_thread_moved(thread),
            Self::CheckAgent => hub.agent_attention(thread).await,
        }
    }
}

pub(crate) enum Drove {
    Nothing,
    Concluded(RunStatus, Attention),
}

#[expect(
    clippy::too_many_lines,
    reason = "one run in order: route, claim, execute, conclude"
)]
pub(crate) async fn drive(
    hub: &Hub,
    thread_id: &ThreadId,
    run_id: RunId,
    inbox: mpsc::Receiver<Inbound>,
    cancel: CancellationToken,
    stop: crate::turns::StopSignal,
) -> Result<Drove, DriveError> {
    let store = hub.store();
    let (mut thread, pending, cutoff, continuation) = match store.pending_turn(thread_id).await? {
        forge_store::PendingTurn::Idle => return Ok(Drove::Nothing),
        forge_store::PendingTurn::ThreadGone => {
            return Err(DriveError::ThreadGone {
                thread: thread_id.clone(),
            });
        }
        forge_store::PendingTurn::Messages { thread, inputs } => {
            (thread, inputs.items, inputs.cutoff, None)
        }
        forge_store::PendingTurn::Continue { thread, reason } => {
            (thread, Vec::new(), 0, Some(reason))
        }
    };
    let route = match hub.conversation_route(&thread, &run_id, &pending).await {
        Ok(route) => route,
        Err(error) => {
            let run = unstarted(&thread, run_id, cutoff, continuation, store.now());
            return Box::pin(fail_unstarted(hub, run, &pending, &error.into())).await;
        }
    };
    if let Some(selected) = &route {
        thread.config = selected.selection.config.clone();
    }
    let engine = thread.config.engine;
    if continuation == Some(artisan_api::Continuation::Background)
        && !hub.holds_parked_session(thread_id, engine)
    {
        tracing::info!(thread = %thread_id, %engine, "the session that asked for a run is gone; nothing to pick up");
        store.take_continue(thread_id.clone()).await?;
        return Ok(Drove::Nothing);
    }
    if let Some(live) = hub.lock().get_mut(thread_id) {
        live.engine = Some(engine);
    }
    let prepare = || unstarted(&thread, run_id.clone(), cutoff, continuation, store.now());
    let LaunchInputs { carried, history } = match store
        .launch_inputs(thread_id, thread.parent_thread_id.as_ref())
        .await
    {
        Ok(inputs) => inputs,
        Err(error @ LaunchInputsError::Carried(_)) => return Err(error.into()),
        Err(error) => {
            return Box::pin(fail_unstarted(hub, prepare(), &pending, &error.into())).await;
        }
    };
    let unstarted = prepare();
    let Started {
        mut run,
        previous,
        carry_on,
        launch,
        first_run,
    } = match Box::pin(start(
        hub,
        &thread,
        unstarted.clone(),
        history,
        route.as_ref(),
    ))
    .await
    {
        Ok(Some(started)) => started,
        Ok(None) => return Ok(Drove::Nothing),
        Err(error) => return Box::pin(fail_unstarted(hub, unstarted, &pending, &error)).await,
    };
    let attention = if thread.spawned_by.is_some() {
        Attention::CheckAgent
    } else {
        Attention::ThreadOnly
    };
    attention.changed(hub, thread_id).await;

    let mut items = Work::new(hub, &thread, first_run, &pending, attention);
    items.carry(carried);
    if let Some(route) = &route {
        items.recovery = crate::daemon::Recovery::begin(route, &thread, &pending);
    } else if thread.spawned_by.is_none() {
        hub.inner
            .side
            .open_suggestion(thread_id, &run_id, engine, &hub.inner.shutdown);
        items.weighed = Some(crate::side::Work::default());
    }
    let adapter_cancel = cancel.child_token();
    items.binary = hub.engines().lease(engine);
    let ending = match Box::pin(execute(
        hub,
        &thread,
        &mut run,
        Delivery {
            route: route.as_ref(),
            pending: &pending,
            carry_on,
            previous,
            launch,
        },
        Control {
            inbox,
            cancel: adapter_cancel.clone(),
            stop,
        },
        &mut items,
    ))
    .await
    {
        Ok(ending) => ending,
        Err(error) => Ending::Finished(Outcome::failed(diagnostics::chain(&error))),
    };
    adapter_cancel.cancel();
    if let Some(weighed) = &items.weighed {
        hub.inner.side.weigh(thread_id, weighed);
    }
    let attempted = pending.iter().map(|item| item.id.clone()).collect();
    let status = conclude(hub, &mut run, &items, ending, attempted).await;
    Ok(Drove::Concluded(status, attention))
}

fn unstarted(
    thread: &artisan_api::Thread,
    id: RunId,
    input_cutoff: u64,
    continuation: Option<artisan_api::Continuation>,
    started_at: artisan_api::Timestamp,
) -> Run {
    Run {
        config: Some(thread.config.clone()),
        id,
        thread_id: thread.id.clone(),
        engine: thread.config.engine,
        model: thread.config.model.clone(),
        state: RunState::Running,
        usage: Usage::default(),
        session_id: None,
        seq: 0,
        input_cutoff,
        started_at,
        continuation,
        seat: artisan_api::Seat::Primary,
    }
}

struct Started {
    run: Run,
    previous: Option<Run>,
    carry_on: Option<String>,
    launch: LaunchSession,
    first_run: bool,
}

async fn start(
    hub: &Hub,
    thread: &artisan_api::Thread,
    mut run: Run,
    history: Option<LaunchRun>,
    route: Option<&crate::daemon::Route>,
) -> Result<Option<Started>, DriveError> {
    let store = hub.store();
    let (previous, inherited) = match history {
        Some(LaunchRun::Previous(run)) => (Some(run), None),
        Some(LaunchRun::Parent(run)) => (None, Some(run)),
        None => (None, None),
    };
    let first_run = previous.is_none();
    let woken = run.continuation == Some(artisan_api::Continuation::Background);
    run.seat = match route {
        _ if woken => crate::seat::kept(hub.engines(), thread, previous.as_ref()),
        Some(route) => route.selection.seat.clone(),
        None => {
            let occupancy = if hub.holds_parked_session(&thread.id, run.engine) {
                crate::seat::Occupancy::Parked
            } else {
                crate::seat::Occupancy::Vacant
            };
            crate::seat::choose(
                hub.engines(),
                thread,
                previous.as_ref().or(inherited.as_ref()),
                occupancy,
                store.now(),
            )
        }
    };
    let compatible = previous.as_ref().filter(|previous| {
        woken
            || route.is_none_or(|route| {
                crate::daemon::reusable(previous, &run, route.reset, store.now())
            })
    });
    let launch = LaunchSession::current(run.engine, compatible);
    let carried = launch.resume().and(previous.as_ref());
    run.usage = carried_usage(carried, &thread.config);
    run.session_id = launch.resume().map(|session| session.as_str().to_owned());
    let account = hub.engines().seat_account(run.engine, &run.seat);
    let Some(run) = store.claim_run(run, account).await? else {
        return Ok(None);
    };
    let carry_on = match run.continuation {
        Some(artisan_api::Continuation::Background) | None => None,
        Some(continuation) => {
            Some(continue_prompt(hub, continuation, previous.as_ref(), &run.seat).await?)
        }
    };
    Ok(Some(Started {
        run,
        previous,
        carry_on,
        launch,
        first_run,
    }))
}

async fn fail_unstarted(
    hub: &Hub,
    run: Run,
    pending: &[artisan_api::Item],
    error: &DriveError,
) -> Result<Drove, DriveError> {
    tracing::error!(thread = %run.thread_id, run = %run.id, "the run could not start: {}", diagnostics::chain(error));
    let Some(mut run) = hub.store().claim_run(run, None).await? else {
        return Ok(Drove::Nothing);
    };
    let attempted = pending.iter().map(|item| item.id.clone()).collect();
    Ok(Drove::Concluded(
        conclude(
            hub,
            &mut run,
            &Work::default(),
            Ending::Finished(Outcome::failed(diagnostics::chain(error))),
            attempted,
        )
        .await,
        Attention::CheckAgent,
    ))
}

async fn conclude(
    hub: &Hub,
    run: &mut Run,
    items: &Work,
    mut ending: Ending,
    attempted: Vec<ItemId>,
) -> RunStatus {
    let park = match &ending {
        Ending::Finished(outcome @ Outcome::Failed(_)) => {
            match (&items.recovery, outcome.retry()) {
                (crate::daemon::Recovery::Ordinary, _) => {
                    crate::park::plan(hub, run, outcome).await
                }
                (recovery, Some(retry)) => match recovery.retry(hub, run, retry).await {
                    Ok(park) => park,
                    Err(error) => {
                        tracing::warn!(thread=%run.thread_id,run=%run.id,"route a fallback: {}",diagnostics::chain(&error));
                        None
                    }
                },
                (
                    crate::daemon::Recovery::Committed | crate::daemon::Recovery::Eligible { .. },
                    None,
                ) => None,
            }
        }
        Ending::Finished(Outcome::Done | Outcome::Cancelled | Outcome::Refused)
        | Ending::DiskFull(_)
        | Ending::Stopped(_) => None,
    };
    let _admission = hub.inner.admission.lock().await;
    let phase = hub.lock().phase(&run.thread_id, &run.id);
    if let Phase::Stopping {
        through: cancel_cutoff,
        then: AfterStop::Settle,
    } = phase
        && let Err(error) = hub
            .store()
            .cancel_pending_inputs(run.thread_id.clone(), cancel_cutoff)
            .await
    {
        run.input_cutoff = run.input_cutoff.max(cancel_cutoff);
        ending = ending.failed_cleanup(format!(
            "persist cancellation: {}",
            diagnostics::chain(&error)
        ));
    }
    let stopped_by = match (phase, hub.inner.shutdown.is_cancelled()) {
        (Phase::Stopping { .. }, _) => Some(StoppedBy::User),
        (Phase::Working, true) => Some(StoppedBy::Shutdown),
        (Phase::Working, false) => None,
    };
    if stopped_by == Some(StoppedBy::User) {
        ending = ending.stopped_by_user();
    }
    let ended = ending.run_outcome(stopped_by, &run.id);
    let park = park.filter(|_| matches!(ending, Ending::Finished(Outcome::Failed(_))));
    let settled = finish(hub, run, items, ending, ended, attempted, park).await;
    hub.lock().end(
        &run.thread_id,
        &run.id,
        settled,
        tokio::time::Instant::now(),
    );
    ended.status()
}

struct Control {
    inbox: mpsc::Receiver<Inbound>,
    cancel: CancellationToken,
    stop: crate::turns::StopSignal,
}

struct Delivery<'a> {
    route: Option<&'a crate::daemon::Route>,
    pending: &'a [artisan_api::Item],
    carry_on: Option<String>,
    previous: Option<Run>,
    launch: LaunchSession,
}

async fn continue_prompt(
    hub: &Hub,
    continuation: artisan_api::Continuation,
    previous: Option<&Run>,
    seat: &artisan_api::Seat,
) -> Result<String, forge_store::CancelledItemsError> {
    let moved = previous.is_some_and(|previous| previous.seat != *seat);
    let mut text = match continuation {
        artisan_api::Continuation::Requested => "Continue from where you left off.".to_owned(),
        artisan_api::Continuation::Restart => "Artisan restarted and interrupted this turn. \
            Continue from where you left off; check the current state before repeating \
            anything that may already have finished."
            .to_owned(),

        artisan_api::Continuation::Overloaded => "The provider was overloaded and this turn \
            failed. It is available again: continue from where you left off; check the \
            current state before repeating anything that may already have finished."
            .to_owned(),
        artisan_api::Continuation::UsageLimit if moved => "The usage limit stopped this turn, \
            so it continues on another account. Continue from where you left off; check the \
            current state before repeating anything that may already have finished."
            .to_owned(),
        artisan_api::Continuation::UsageLimit => "The usage limit stopped this turn and has \
            now reset. Continue from where you left off; check the current state before \
            repeating anything that may already have finished."
            .to_owned(),
        artisan_api::Continuation::Background => {
            unreachable!("invariant: a session that woke on its own already has its prompt")
        }
    };
    let Some(previous) = previous else {
        return Ok(text);
    };
    let mut ended = Vec::new();
    for kind in hub.store().cancelled_work_kinds(&previous.id).await? {
        let summary = |shown: Option<&str>| {
            shown
                .map(|text| {
                    text.lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(120)
                        .collect::<String>()
                })
                .filter(|text| !text.trim().is_empty())
        };
        match &kind {
            ItemKind::Agent {
                engine: None,
                description,
                name,
                ..
            } => {
                let task = summary(description.inline())
                    .or_else(|| name.clone())
                    .unwrap_or_else(|| "a task".to_owned());
                ended.push(format!("- subagent: {task}"));
            }
            ItemKind::Tool {
                tool:
                    ToolKind::Shell {
                        command,
                        background: true,
                        ..
                    },
                ..
            } => {
                let command = summary(command.shown()).unwrap_or_else(|| "a command".to_owned());
                ended.push(format!("- background shell: {command}"));
            }
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Tool { .. }
            | ItemKind::Agent { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => {}
        }
    }
    if !ended.is_empty() {
        text.push_str(
            "\n\nThe stop ended this background work; its results will not arrive. \
             Start again what is still needed:\n",
        );
        text.push_str(&ended.join("\n"));
    }
    Ok(text)
}

async fn settle_handoff<T, E: std::error::Error>(
    thread: &ThreadId,
    deadline: Duration,
    handing_off: &mut std::pin::Pin<&mut impl Future<Output = Result<T, E>>>,
) -> Cleanup {
    match tokio::time::timeout(deadline, handing_off).await {
        Ok(Ok(_)) => Cleanup::Confirmed,
        Ok(Err(error)) => {
            tracing::debug!(%thread, "the stopped handoff ended with: {}", diagnostics::chain(&error));
            Cleanup::Confirmed
        }
        Err(_elapsed) => {
            tracing::warn!(%thread, seconds = deadline.as_secs(), "the stopped handoff did not settle in time");
            Cleanup::Unconfirmed
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one linear turn: prepare, start, pump events, settle"
)]
async fn execute(
    hub: &Hub,
    thread: &artisan_api::Thread,
    run: &mut Run,
    Delivery {
        route,
        pending,
        carry_on,
        previous,
        launch,
    }: Delivery<'_>,
    Control {
        mut inbox,
        cancel,
        stop,
    }: Control,
    items: &mut Work,
) -> Result<Ending, ExecuteError> {
    let engine = run.engine;
    let key = engine.enabled_setting();
    let enabled = hub.store().setting(key).await.map_err(PrepareError::from)?;
    if !artisan_api::switch_decl(key).switch(enabled.as_ref()).on() {
        return Err(PrepareError::EngineDisabled { engine }.into());
    }
    let handoff = if let Some(route) = route {
        crate::daemon::context(
            hub,
            thread,
            route,
            pending,
            launch.resume().and(previous.as_ref()),
        )
        .await?
    } else if launch.resume().is_none() {
        let pending_ids = pending.iter().map(|item| item.id.clone()).collect();
        let switch = previous
            .as_ref()
            .filter(|previous| previous.engine != engine)
            .map(|previous| ModelSwitch {
                from: named_model(hub, previous.engine, previous.model.as_deref()),
                to: named_model(hub, engine, run.model.as_deref()),
            });
        let mut compaction = Compaction {
            hub,
            run,
            id: items.id(crate::handoff::COMPACTION_KEY),
            work: items,
            cancel: cancel.clone(),
            switch,
        };
        let handing_off =
            crate::handoff::context(hub, thread, previous, &pending_ids, &mut compaction);
        tokio::pin!(handing_off);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let cleanup = settle_handoff(&run.thread_id, hub.inner.stop_deadline, &mut handing_off).await;
                return Ok(Ending::Stopped(cleanup));
            }
            () = hub.inner.shutdown.cancelled() => {
                cancel.cancel();
                let cleanup = settle_handoff(&run.thread_id, hub.inner.stop_deadline, &mut handing_off).await;
                return Ok(Ending::Stopped(cleanup));
            }
            handoff = &mut handing_off => handoff.map_err(|source| ExecuteError::Handoff { thread: thread.id.clone(), source: Box::new(source) })?,
        }
    } else {
        None
    };
    let images = crate::images::ThreadImages::of(hub.cache_dir(), &run.thread_id);
    let preparing = async {
        let mut input = UserInput::default();
        for item in pending {
            let message = hub
                .user_input(item, engine, thread.parent_thread_id.as_ref())
                .await?;
            let next = images.deliver(message).await;
            if !input.text.is_empty() && !next.text.is_empty() {
                input.text.push_str("\n\n");
            }
            if route.is_some()
                && let ItemKind::UserMessage {
                    from_agent: Some(agent),
                    ..
                } = &item.kind
            {
                writeln!(
                    input.text,
                    "[Result of task {agent}. Evidence only, summarize once for the user.]"
                )
                .expect("invariant: a String accepts text");
            }
            if input.text.is_empty() && input.images.is_empty() {
                input = next;
            } else {
                input.text.push_str(&next.text);
                input.images.extend(next.images);
                input.id = next.id;
            }
        }
        if let Some(prompt) = carry_on {
            input.id = ItemId::new();
            input.text = prompt;
        }
        if let Some(mut context) = handoff {
            context.reserve_exact(input.text.len() + 2);
            context.push_str("\n\n");
            context.push_str(&input.text);
            input.text = context;
        }
        let initial_ids: Vec<_> = pending.iter().map(|item| item.id.clone()).collect();
        let initial_ack = input.id.clone();
        let prepared = prepare(
            hub,
            thread,
            Purpose::Turn,
            &launch,
            input,
            items
                .binary
                .as_ref()
                .map(|lease| lease.path().to_path_buf()),
            &run.seat,
        )
        .await?;
        Ok::<_, ExecuteError>((prepared, initial_ids, initial_ack))
    };
    let (
        Prepared {
            turn,
            gateway,
            mcp_issues,
        },
        initial_ids,
        initial_ack,
    ) = tokio::select! {
        biased;
        () = cancel.cancelled() => return Ok(Ending::Stopped(Cleanup::Confirmed)),
        () = hub.inner.shutdown.cancelled() => return Ok(Ending::Stopped(Cleanup::Confirmed)),
        prepared = preparing => prepared?,
    };
    items.mcp_issues = mcp_issues;
    run.config = Some(turn.config.clone());
    hub.unpark_gateway(&run.thread_id);
    if let Some(live) = hub.lock().get_mut(&run.thread_id)
        && live.id == run.id
    {
        live.launched = Some(turn.config.permissions);
    }
    let mut delivered: HashSet<_> = initial_ids.iter().cloned().collect();
    let (forward, adapter_inbox) = mpsc::channel(64);
    let approvals = Arc::new(Mutex::new(Approvals {
        full: thread.config.permissions == Permissions::Full,
        waiting: HashSet::new(),
    }));
    let auto_answers = forward.clone();
    let (events, mut reports) = mpsc::channel(256);
    let harness = (hub.inner.harness_for)(engine);
    let mut disk = crate::disk::Watch::new(
        hub.inner.disk.clone(),
        vec![turn.cwd.clone(), hub.data_dir().to_path_buf()],
    );
    let io = RunIo {
        inbox: adapter_inbox,
        events,
        cancel: cancel.clone(),
        residency: hub.inner.residency.clone(),
    };
    let adapter_outcome = tracing::Instrument::instrument(
        match run.continuation {
            Some(artisan_api::Continuation::Background) => harness.resume(turn, io),
            Some(
                artisan_api::Continuation::Requested
                | artisan_api::Continuation::Restart
                | artisan_api::Continuation::Overloaded
                | artisan_api::Continuation::UsageLimit,
            )
            | None => harness.run(turn, io),
        },
        tracing::warn_span!("run", thread = %run.thread_id, run = %run.id, %engine),
    );
    tokio::pin!(adapter_outcome);

    items.initial = Some((initial_ack, initial_ids));
    let mut forwarding_done = false;
    let mut adapter_finished = false;
    let outcome = {
        let forwarding = async {
            while let Some(inbound) = inbox.recv().await {
                let input = match inbound {
                    Inbound::Steer(message, steer) => {
                        if delivered.contains(message.id()) {
                            continue;
                        }
                        delivered.insert(message.id().clone());
                        let input = images.deliver(message).await;
                        match steer {
                            artisan_api::Steer::Queue => Input::Steer(input),
                            artisan_api::Steer::Interrupt => Input::InterruptSteer(input),
                        }
                    }
                    Inbound::Answer { key, answer } => Input::Answer { key, answer },
                    Inbound::ClearGoal => Input::ClearGoal,
                    Inbound::SetPermissions(permissions) => Input::SetPermissions(permissions),
                };
                let waiting = match &input {
                    Input::SetPermissions(permissions) => {
                        approvals_lock(&approvals).set(*permissions)
                    }
                    Input::Steer(_)
                    | Input::InterruptSteer(_)
                    | Input::Answer { .. }
                    | Input::ClearGoal => Vec::new(),
                };
                if forward.send(input).await.is_err() {
                    break;
                }
                for key in waiting {
                    if forward.send(allow_once(key)).await.is_err() {
                        break;
                    }
                }
            }
        };
        tokio::pin!(forwarding);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break Ending::Stopped(Cleanup::Confirmed),
                () = hub.inner.shutdown.cancelled() => { cancel.cancel(); break Ending::Stopped(Cleanup::Confirmed); },
                Some(event) = reports.recv() => {
                    if let Some(key) = approvals_lock(&approvals).observe(&event)
                        && auto_answers.try_send(allow_once(key.clone())).is_err()
                    {
                        tracing::warn!(thread = %run.thread_id, run = %run.id, key, "couldn't approve under Full access; it waits for the user");
                        approvals_lock(&approvals).waiting.insert(key);
                    }
                    let downgraded = hands_to_weaker_model(&event);
                    if let Err(error) = apply(hub, run, items, event).await {
                        cancel.cancel();
                        break Ending::Finished(Outcome::failed(format!("persist engine event: {}", diagnostics::chain(&error))));
                    }
                    if downgraded {
                        items.halted = true;
                        break Ending::Finished(Outcome::Refused);
                    }
                },
                () = &mut forwarding, if !forwarding_done => { forwarding_done = true; },
                outcome = &mut adapter_outcome => {
                    adapter_finished = true;
                    break if cancel.is_cancelled() {
                        Ending::after_stop(&outcome)
                    } else {
                        Ending::Finished(outcome)
                    };
                }
                () = disk.due() => {
                    if let Some(stopped) = guard_disk(hub, run, items, &mut disk).await {
                        break stopped;
                    }
                }
            }
        }
    };
    inbox.close();
    cancel.cancel();
    let mut ending = outcome;
    let mut announced = !adapter_finished && stop.is_requested();
    if announced {
        announce_stop(hub, run, items, pending, &stop).await;
    }
    if !adapter_finished {
        let deadline = tokio::time::sleep(hub.inner.stop_deadline);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = stop.requested(), if !announced => {
                    announce_stop(hub, run, items, pending, &stop).await;
                    announced = true;
                }
                stopped = &mut adapter_outcome => {
                    if let Some(failure) = stopped.failure() {
                        ending = match ending {
                            Ending::Stopped(Cleanup::Confirmed) => Ending::Stopped(Cleanup::Failed(failure.message.clone())),
                            Ending::Finished(outcome) if outcome.failure().is_none() => Ending::Finished(stopped),
                            kept @ (Ending::DiskFull(_) | Ending::Stopped(_) | Ending::Finished(_)) => kept,
                        };
                    }
                    break;
                }
                Some(event) = reports.recv() => {
                    if let Err(error) = apply(hub, run, items, event).await {
                        ending = ending.failed_cleanup(format!(
                            "persist engine event during cancellation: {}",
                            diagnostics::chain(&error)
                        ));
                    }
                }
                () = &mut deadline => {
                    ending = ending.unconfirmed();
                    break;
                }
            }
        }
    }
    for _ in 0..256 {
        let Ok(event) = reports.try_recv() else { break };
        if let Err(error) = apply(hub, run, items, event).await {
            ending = ending.failed_cleanup(format!(
                "persist engine event: {}",
                diagnostics::chain(&error)
            ));
            break;
        }
    }
    if let Some(lodging) = items.lodging {
        hub.park_gateway(&run.thread_id, lodging, gateway);
    }
    if let Some(config) = &mut run.config {
        config.permissions = if approvals_lock(&approvals).full {
            Permissions::Full
        } else {
            Permissions::Auto
        };
    }
    Ok(ending)
}

fn hands_to_weaker_model(event: &EngineEvent) -> bool {
    matches!(
        event,
        EngineEvent::Item {
            parent: None,
            kind: ItemKind::Notice {
                kind: artisan_api::NoticeKind::Reroute {
                    model,
                    from: Some(from),
                    ..
                },
                ..
            },
            ..
        } if forge_engines::is_downgrade(from, model)
    )
}

fn adds_to_the_transcript(event: &EngineEvent, items: &Work) -> bool {
    match event {
        EngineEvent::Item { key, .. } | EngineEvent::Image { key, .. } => {
            !items.by_key.contains_key(key)
        }
        EngineEvent::Live { .. } | EngineEvent::McpServers(..) => true,
        EngineEvent::Session { .. }
        | EngineEvent::SessionGone
        | EngineEvent::Model { .. }
        | EngineEvent::Title { .. }
        | EngineEvent::Status { .. }
        | EngineEvent::Usage(..)
        | EngineEvent::Commands(..)
        | EngineEvent::InputAccepted { .. }
        | EngineEvent::Parked { .. } => false,
    }
}

struct Approvals {
    full: bool,
    waiting: HashSet<String>,
}

impl Approvals {
    fn set(&mut self, permissions: Permissions) -> Vec<String> {
        self.full = permissions == Permissions::Full;
        if self.full {
            self.waiting.drain().collect()
        } else {
            Vec::new()
        }
    }

    fn observe(&mut self, event: &EngineEvent) -> Option<String> {
        let (key, asks) = match event {
            EngineEvent::Item {
                key, status, kind, ..
            } => (
                key,
                *status == Status::AwaitingUser
                    && matches!(kind, ItemKind::Tool { approval: Some(approval), .. }
                        if approval.decision.is_none()
                            && approval.options.contains(&Decision::AllowOnce)),
            ),
            EngineEvent::Status { key, status } if *status != Status::AwaitingUser => (key, false),
            EngineEvent::Status { .. }
            | EngineEvent::Session { .. }
            | EngineEvent::SessionGone
            | EngineEvent::Model { .. }
            | EngineEvent::Title { .. }
            | EngineEvent::Image { .. }
            | EngineEvent::Live { .. }
            | EngineEvent::Usage(..)
            | EngineEvent::Commands(..)
            | EngineEvent::McpServers(..)
            | EngineEvent::InputAccepted { .. }
            | EngineEvent::Parked { .. } => return None,
        };
        if !asks {
            self.waiting.remove(key);
            return None;
        }
        if self.full {
            self.waiting.remove(key);
            return Some(key.clone());
        }
        self.waiting.insert(key.clone());
        None
    }
}

fn approvals_lock(approvals: &Mutex<Approvals>) -> std::sync::MutexGuard<'_, Approvals> {
    approvals
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const fn allow_once(key: String) -> Input {
    Input::Answer {
        key,
        answer: Answer::Approval {
            decision: Decision::AllowOnce,
        },
    }
}

async fn guard_disk(
    hub: &Hub,
    run: &Run,
    items: &Work,
    disk: &mut crate::disk::Watch,
) -> Option<Ending> {
    use crate::disk::Finding;
    for finding in disk.check().await {
        match finding {
            Finding::Full { path, free } => {
                return Some(Ending::DiskFull(crate::disk::stopped(&path, free)));
            }
            Finding::Recovered(disk, reading) => hub.cleanups().recovered(&disk, reading),
            Finding::Low(shortage) => {
                if !items.awaiting_user() && request_cleanup(hub, run, &shortage) {
                    show_disk_low(hub, run, shortage.free).await;
                }
            }
        }
    }
    None
}

fn request_cleanup(hub: &Hub, run: &Run, shortage: &crate::disk::Shortage) -> bool {
    let older_forge_is_responsible = hub
        .generation()
        .is_some_and(|generation| !generation.foreign_threads().is_empty());
    if older_forge_is_responsible {
        return false;
    }
    let mut cleanups = hub.cleanups();
    let turns = hub.lock();
    let is_live = |asked: &RunId| turns.iter().any(|(_, live)| live.id == *asked);
    if !cleanups.needs_agent(shortage, is_live) {
        return false;
    }
    let Some(live) = turns.get(&run.thread_id) else {
        unreachable!(
            "invariant: run {} of thread {} is live while it watches the disk",
            run.id, run.thread_id
        )
    };
    let message = ItemId::new();
    let steer = Inbound::Steer(
        crate::images::Message::text_only(
            message.clone(),
            crate::disk::steer(shortage, turns.iter().count()),
        ),
        artisan_api::Steer::Queue,
    );
    if let Err(error) = live.inbox.try_send(steer) {
        tracing::debug!(thread = %run.thread_id, run = %run.id, "ask the agent to free disk space: {error}");
        return false;
    }
    cleanups.sent(shortage, run.id.clone(), message);
    true
}

async fn show_disk_low(hub: &Hub, run: &Run, free_bytes: u64) {
    let notice = new_item(
        ItemId::new(),
        &run.thread_id,
        Some(&run.id),
        None,
        None,
        Status::Done,
        ItemKind::Notice {
            kind: artisan_api::NoticeKind::DiskLow { free_bytes },
            text: String::new().into(),
        },
    );
    if let Err(error) = hub.store().upsert_item(notice).await {
        tracing::warn!(
            thread = %run.thread_id,
            run = %run.id,
            "store the disk-low notice: {}",
            diagnostics::chain(&error)
        );
    }
}

async fn show_mcp_issues(
    hub: &Hub,
    run: &Run,
    servers: Vec<artisan_api::McpServerIssue>,
) -> Result<(), ApplyError> {
    let store = hub.store();
    if servers.is_empty() {
        return Ok(());
    }
    let id = crate::mcp_issues::notice_id(&run.thread_id, &servers);
    if !store.needs_root_notice(&run.thread_id, &id).await? {
        return Ok(());
    }
    let mut kind = ItemKind::Notice {
        kind: artisan_api::NoticeKind::McpServers { servers },
        text: String::new().into(),
    };
    crate::fit::item(&mut kind);
    store
        .upsert_item(new_item(
            id,
            &run.thread_id,
            Some(&run.id),
            None,
            None,
            Status::Done,
            kind,
        ))
        .await?;
    Ok(())
}

pub(crate) enum Purpose {
    Turn,
    Auxiliary,
}

impl Purpose {
    fn options(self, thread: &artisan_api::Thread) -> (crate::images::FolderMode, bool) {
        match self {
            Self::Turn => (
                crate::images::FolderMode::Create,
                thread.parent_thread_id.is_none(),
            ),
            Self::Auxiliary => (crate::images::FolderMode::Existing, false),
        }
    }
}

pub(crate) struct Prepared {
    pub(crate) turn: Turn,
    pub(crate) gateway: crate::gateway::GatewayPass,
    pub(crate) mcp_issues: Option<Vec<artisan_api::McpServerIssue>>,
}

async fn image_folder(
    hub: &Hub,
    thread: &ThreadId,
    mode: crate::images::FolderMode,
) -> Result<Option<PathBuf>, PrepareError> {
    use crate::images::{FolderError, RootError};
    let checked = crate::images::grantable_folder(hub.cache_dir(), thread, mode)
        .await
        .map_err(|source| PrepareError::ImageFolderTask {
            thread: thread.clone(),
            source,
        })?;
    match checked {
        Ok(images) => Ok(images),
        Err(
            error @ (FolderError::NotAFolder { .. }
            | FolderError::Root(RootError::NotAFolder { .. })),
        ) => {
            tracing::warn!(
                %thread,
                error = diagnostics::chain(&error),
                "the engine runs without its image folder"
            );
            Ok(None)
        }
        Err(
            FolderError::Create { path, source, .. }
            | FolderError::Root(RootError::Check { path, source }),
        ) => Err(PrepareError::ImageFolder {
            thread: thread.clone(),
            path,
            source,
        }),
    }
}

async fn working_folder(
    hub: &Hub,
    thread: &artisan_api::Thread,
    text: &str,
) -> Result<PathBuf, PrepareError> {
    let mut folder_thread = std::borrow::Cow::Borrowed(thread);
    if thread.project_id.is_scratch() && thread.title.is_none() {
        folder_thread.to_mut().title = text.lines().next().map(str::to_owned);
    }
    hub.thread_folder(&folder_thread)
        .await
        .map_err(|source| PrepareError::Folder {
            thread: thread.id.clone(),
            source: Box::new(source),
        })
}

async fn materialize(
    hub: &Hub,
    thread: &ThreadId,
    engine: EngineId,
    mut customisation: forge_engines::Customisation,
    report_issues: bool,
) -> Result<
    (
        forge_engines::Launch,
        Option<Vec<artisan_api::McpServerIssue>>,
    ),
    PrepareError,
> {
    let checks = hub
        .mcp()
        .reachability()
        .join_first_checks(&customisation.mcp_servers, thread)
        .await;
    let owner = hub.clone();
    let checked_for = thread.clone();
    let runtime = tokio::runtime::Handle::current();
    let (launch, configured) = tokio::task::spawn_blocking(move || {
        let _homes = owner.extensions().homes_lock()?;
        customisation.disabled_skills = runtime
            .block_on(owner.extensions().disabled_skills())
            .map_err(|source| PrepareError::Customisation {
                engine,
                source: Box::new(crate::extensions::CustomisationError::Skills(source)),
            })?;
        let reachability = owner.mcp().reachability();
        let configured = report_issues.then(|| {
            customisation
                .mcp_servers
                .iter()
                .map(|server| server.name.clone())
                .collect()
        });
        let launch = owner
            .engines()
            .materialize(engine, customisation, |servers| {
                reachability.answering(servers, &checks, &checked_for)
            })
            .map_err(|source| PrepareError::Materialize {
                engine,
                source: Box::new(source),
            })?;
        Ok::<_, PrepareError>((launch, configured))
    })
    .await
    .map_err(|source| PrepareError::HomeTask { engine, source })??;
    let issues = if let Some(configured) = configured {
        let answering = launch
            .mcp_servers
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        Some(hub.mcp().issues(configured, answering).await)
    } else {
        None
    };
    Ok((launch, issues))
}

async fn apply_launch_settings(
    store: &forge_store::Store,
    engine: EngineId,
    launch: Option<&mut forge_engines::Launch>,
    model: Option<&artisan_api::Model>,
) -> Result<Vec<artisan_api::ModelCustomization>, PrepareError> {
    let behaviours = engine.behaviours();
    let rules = artisan_api::MODEL_CUSTOMIZATIONS_KEY;
    let value = match launch {
        Some(launch) if !behaviours.is_empty() => {
            let limit = artisan_api::SUBAGENT_LIMIT_KEY;
            let keys: Vec<_> = behaviours
                .iter()
                .map(|behaviour| behaviour.declaration().key)
                .chain([limit])
                .chain(model.map(|_| rules))
                .collect();
            let mut settings = store
                .settings(&keys)
                .await
                .map_err(|source| PrepareError::LaunchSettings { engine, source })?;
            launch.subagent_limit = settings
                .remove(limit)
                .map(serde_json::from_value::<artisan_api::SubagentLimit>)
                .transpose()
                .map_err(|source| PrepareError::LaunchSettings {
                    engine,
                    source: forge_store::ReadSettingsError::Decode {
                        key: limit.to_owned(),
                        source,
                    },
                })?
                .flatten();
            for &behaviour in behaviours {
                let setting = behaviour.declaration();
                let enabled = setting.switch(settings.get(setting.key)).on();
                launch.apply_behaviour(behaviour, enabled, forge_engines::user_directories);
            }

            settings.remove(rules)
        }
        Some(launch) if model.is_some() => {
            let (limit, value) = store
                .setting_pair([artisan_api::SUBAGENT_LIMIT_KEY, rules])
                .await
                .map_err(|source| PrepareError::LaunchSettings { engine, source })?;
            launch.subagent_limit = limit.flatten();
            value
        }
        isolated_or_plain => {
            if let Some(launch) = isolated_or_plain {
                launch.subagent_limit = store.subagent_limit().await?;
            }
            if model.is_some() {
                store.setting(rules).await?
            } else {
                None
            }
        }
    };
    match value {
        Some(value) => artisan_api::model_customizations(&value)
            .map_err(|source| PrepareError::Customizations { engine, source }),
        None => Ok(Vec::new()),
    }
}

pub(crate) async fn prepare(
    hub: &Hub,
    thread: &artisan_api::Thread,
    purpose: Purpose,
    session: &LaunchSession,
    input: UserInput,
    binary: Option<PathBuf>,
    seat: &artisan_api::Seat,
) -> Result<Prepared, PrepareError> {
    let engine = thread.config.engine;
    let engines = hub.engines();
    let binary = binary.ok_or(PrepareError::NotInstalled { engine })?;
    let home = engines
        .seat_home(engine, seat)
        .map_err(|source| PrepareError::Account {
            thread: thread.id.clone(),
            source,
        })?;
    let cwd = working_folder(hub, thread, &input.text).await?;
    let (folder, report_issues) = purpose.options(thread);
    let isolated = thread.is_automatic_repair();
    let (mut launch, mcp_issues, gateway) = if isolated {
        (
            forge_engines::Launch {
                env: forge_engines::Engines::launch_env(engine, &binary, &home),
                ..forge_engines::Launch::default()
            },
            report_issues.then(Vec::new),
            crate::gateway::GatewayPass::isolated(hub.clone()),
        )
    } else {
        let customisation =
            hub.customisation(engine)
                .await
                .map_err(|source| PrepareError::Customisation {
                    engine,
                    source: Box::new(source),
                })?;
        let (mut launch, mcp_issues) =
            materialize(hub, &thread.id, engine, customisation, report_issues).await?;
        launch.env.splice(
            0..0,
            forge_engines::Engines::launch_env(engine, &binary, &home),
        );
        let gateway = hub
            .gateway_pass(&thread.id)
            .map_err(|source| PrepareError::Gateway(Box::new(source)))?;
        for (name, url) in gateway.servers() {
            forge_engines::with_gateway_mcp(engine, &mut launch, name, url);
        }
        (launch, mcp_issues, gateway)
    };
    let listing = thread
        .config
        .model
        .as_ref()
        .map(|_| engines.cached_listing(engine));
    let model = thread
        .config
        .model
        .as_ref()
        .zip(listing.as_ref())
        .and_then(|(id, listing)| listing.models.iter().find(|model| &model.id == id));
    let customizations = apply_launch_settings(
        hub.store(),
        engine,
        (!isolated).then_some(&mut launch),
        model,
    )
    .await?;
    if !isolated {
        launch
            .readable
            .extend(image_folder(hub, &thread.id, folder).await?);
    }
    launch.session_title = thread.daemon_role().map(|_| {
        thread
            .title
            .clone()
            .unwrap_or_else(|| "Artisan Daemon".to_owned())
    });
    let mut config = thread.config.clone();
    config.options.remove("transport");
    if let Some(model) = model {
        let resolution = model.resolve_config(&config, &customizations);
        for change in &resolution.changes {
            tracing::warn!(model = %model.id, requested = %change.requested, reason = %change.reason, "model configuration resolved");
        }
        config = resolution.effective;
    }
    Ok(Prepared {
        turn: Turn {
            thread_id: thread.id.clone(),
            engine,
            binary,
            home,
            cwd,
            config,
            session_id: session.resume().map(|session| session.as_str().to_owned()),
            input,
            launch,
            trace_dir: Some(hub.trace_dir()),
        },
        gateway,
        mcp_issues,
    })
}

const RECENT_KEYS: usize = 1024;

struct Recent<V> {
    entries: HashMap<String, V>,
    order: VecDeque<String>,
    forgot: bool,
}

impl<V> Default for Recent<V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            forgot: false,
        }
    }
}

impl<V> Recent<V> {
    fn insert(&mut self, key: String, value: V) {
        if self.entries.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > RECENT_KEYS
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
            self.forgot = true;
        }
    }

    fn take(&mut self, key: &str) -> Option<V> {
        let value = self.entries.remove(key)?;
        self.order.retain(|kept| kept != key);
        Some(value)
    }

    fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}

#[derive(Default)]
struct Work {
    attention: Attention,
    recovery: crate::daemon::Recovery,
    binary: Option<forge_engines::BinaryLease>,
    by_key: HashMap<String, Tracked>,
    carried: HashMap<String, RunId>,
    kept: HashSet<String>,
    lodging: Option<forge_engines::Lodging>,
    settled: Recent<Tracked>,
    initial: Option<(ItemId, Vec<ItemId>)>,
    weighed: Option<crate::side::Work>,
    hidden: Recent<()>,
    errored: bool,
    halted: bool,
    early_title: Option<Box<(artisan_api::Thread, Vec<artisan_api::TextContent>)>>,
    mcp_issues: Option<Vec<artisan_api::McpServerIssue>>,
}

impl Work {
    fn awaiting_user(&self) -> bool {
        self.by_key
            .values()
            .any(|tracked| tracked.status() == Some(Status::AwaitingUser))
    }

    fn new(
        hub: &Hub,
        thread: &artisan_api::Thread,
        first: bool,
        messages: &[artisan_api::Item],
        attention: Attention,
    ) -> Self {
        let early_title = if first && !thread.is_daemon() && thread.spawned_by.is_none() {
            hub.inner.side.untitled(&thread.id);
            forge_engines::capabilities(thread.config.engine)
                .early_title_on_session
                .then(|| {
                    let mut texts = Vec::with_capacity(messages.len());
                    for message in messages {
                        if let ItemKind::UserMessage { text, .. } = &message.kind {
                            texts.push(text.clone());
                        }
                    }
                    Box::new((thread.clone(), texts))
                })
        } else {
            None
        };
        Self {
            attention,
            early_title,
            ..Self::default()
        }
    }
}

fn spawns_agent(kind: &ItemKind) -> bool {
    matches!(kind, ItemKind::Tool { tool: ToolKind::Mcp { server, tool, .. }, .. }
        if server == "artisan" && tool == "agent_spawn")
}

async fn artisan_title(
    store: &forge_store::Store,
    input: &str,
) -> Result<Option<String>, ApplyError> {
    let Ok(serde_json::Value::Object(input)) = serde_json::from_str(input) else {
        return Ok(None);
    };
    if let Some(thread) = input.get("thread").and_then(serde_json::Value::as_str) {
        return Ok(store.thread(&ThreadId::from(thread)).await?.map(|thread| {
            thread
                .title
                .unwrap_or_else(|| "an untitled thread".to_owned())
        }));
    }
    let agents: Vec<ItemId> = match (input.get("agent"), input.get("agents")) {
        (Some(serde_json::Value::String(agent)), _) => vec![ItemId::from(agent.as_str())],
        (_, Some(serde_json::Value::Array(agents))) => agents
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(ItemId::from)
            .collect(),
        _ => return Ok(None),
    };
    match agents.as_slice() {
        [] => return Ok(None),
        [agent] => return Ok(store.item(agent).await?.and_then(|item| item.agent_label())),
        [_, _, ..] => {}
    }
    let labels = store.agent_labels(&agents).await?;
    let names: Vec<_> = agents
        .iter()
        .filter_map(|id| labels.get(id).map(String::as_str))
        .collect();
    Ok((!names.is_empty()).then(|| names.join(", ")))
}

enum Tracked {
    Named {
        id: ItemId,
    },
    Stored {
        id: ItemId,
        parent: Option<ItemId>,
        status: Status,
    },
}

impl Tracked {
    const fn id(&self) -> &ItemId {
        match self {
            Self::Named { id } | Self::Stored { id, .. } => id,
        }
    }

    const fn status(&self) -> Option<Status> {
        match self {
            Self::Named { .. } => None,
            Self::Stored { status, .. } => Some(*status),
        }
    }

    fn stored_parent(&self) -> Option<&ItemId> {
        match self {
            Self::Named { .. } => None,
            Self::Stored { parent, .. } => parent.as_ref(),
        }
    }

    fn store(&mut self, parent: Option<ItemId>, status: Status) {
        let id = self.id().clone();
        *self = Self::Stored { id, parent, status };
    }

    fn open(&self) -> Option<&ItemId> {
        match self {
            Self::Stored { id, status, .. } if !status.is_terminal() => Some(id),
            Self::Named { .. } | Self::Stored { .. } => None,
        }
    }
}

pub(crate) struct Compaction<'a> {
    pub(crate) hub: &'a Hub,
    pub(crate) run: &'a Run,
    pub(crate) id: ItemId,
    work: &'a mut Work,
    cancel: CancellationToken,
    pub(crate) switch: Option<ModelSwitch>,
}

fn named_model(hub: &Hub, engine: EngineId, model: Option<&str>) -> NamedModel {
    let listing = hub.engines().cached_listing(engine);
    let name = model.or(listing.default.as_deref()).map_or_else(
        || engine.display_name().to_owned(),
        |id| {
            listing
                .models
                .iter()
                .find(|model| model.id == id)
                .map_or_else(|| id.to_owned(), |model| model.name.clone())
        },
    );
    NamedModel { engine, name }
}

impl Compaction<'_> {
    pub(crate) fn cancel(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub(crate) fn stored(&mut self, status: Status) {
        if let Some(tracked) = self.work.by_key.get_mut(crate::handoff::COMPACTION_KEY) {
            tracked.store(None, status);
        }
    }
}

impl Work {
    fn settle(&mut self, key: &str) {
        if key == crate::handoff::COMPACTION_KEY {
            return;
        }
        if let Some(tracked) = self.by_key.remove(key) {
            self.settled.insert(key.to_owned(), tracked);
        }
    }

    fn carry(&mut self, carried: Vec<forge_store::Carried>) {
        for carried in carried {
            self.by_key.insert(
                carried.native.clone(),
                Tracked::Stored {
                    id: carried.id,
                    parent: carried.parent,
                    status: carried.status,
                },
            );
            self.carried.insert(carried.native, carried.run);
        }
    }

    fn run_of<'a>(&'a self, key: &str, run: &'a RunId) -> &'a RunId {
        self.carried.get(key).unwrap_or(run)
    }

    fn id(&mut self, key: &str) -> ItemId {
        self.by_key
            .entry(key.to_owned())
            .or_insert_with(|| Tracked::Named { id: ItemId::new() })
            .id()
            .clone()
    }
}

async fn identify(
    store: &forge_store::Store,
    run: &Run,
    items: &mut Work,
    key: &str,
) -> Result<ItemId, ApplyError> {
    if let Some(tracked) = items.by_key.get(key) {
        return Ok(tracked.id().clone());
    }
    if let Some(tracked) = items.settled.take(key) {
        let id = tracked.id().clone();
        items.by_key.insert(key.to_owned(), tracked);
        return Ok(id);
    }
    if items.settled.forgot
        && let Some(found) = store
            .item_by_native(&run.thread_id, Some(&run.id), key)
            .await?
    {
        items.by_key.insert(
            key.to_owned(),
            Tracked::Stored {
                id: found.id.clone(),
                parent: found.parent_id,
                status: found.status,
            },
        );
        return Ok(found.id);
    }
    Ok(items.id(key))
}

async fn known_item(
    store: &forge_store::Store,
    run: &Run,
    items: &mut Work,
    key: &str,
) -> Result<Option<ItemId>, ApplyError> {
    if let Some(tracked) = items.by_key.get(key) {
        return Ok(Some(tracked.id().clone()));
    }
    let Some(found) = store.item_by_native(&run.thread_id, None, key).await? else {
        return Ok(None);
    };
    let item = store
        .reopen_agent(&found.id, &run.id)
        .await?
        .unwrap_or(found);
    items.by_key.insert(
        key.to_owned(),
        Tracked::Stored {
            id: item.id.clone(),
            parent: item.parent_id.clone(),
            status: item.status,
        },
    );
    Ok(Some(item.id))
}

async fn stored_parent(
    store: &forge_store::Store,
    run: &Run,
    items: &mut Work,
    key: &str,
) -> Result<Option<ItemId>, ApplyError> {
    match items.by_key.get(key) {
        Some(Tracked::Stored { id, .. }) => Ok(Some(id.clone())),
        Some(Tracked::Named { .. }) => Ok(None),
        None => known_item(store, run, items, key).await,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per engine event; splitting would scatter the dispatch"
)]
async fn apply(
    hub: &Hub,
    run: &mut Run,
    items: &mut Work,
    event: EngineEvent,
) -> Result<(), ApplyError> {
    let store = hub.store();
    let thread_id = run.thread_id.clone();
    if items.halted && adds_to_the_transcript(&event, items) {
        return Ok(());
    }
    match event {
        EngineEvent::Session { id } => {
            if run.session_id.as_deref() != Some(&id) {
                run.session_id = Some(id);
                *run = store.upsert_run(run.clone()).await?;
            }
            if let Some(title) = items.early_title.take() {
                let (thread, messages) = *title;
                hub.start_title(thread, messages);
            }
            if !forge_engines::capabilities(run.engine).reports_mcp_servers
                && let Some(issues) = &items.mcp_issues
            {
                show_mcp_issues(hub, run, issues.clone()).await?;
            }
        }
        EngineEvent::SessionGone => {
            if run.session_id.is_some() {
                run.session_id = None;
                *run = store.upsert_run(run.clone()).await?;
            }
        }
        EngineEvent::Model { id } => {
            if run.model.as_deref() != Some(&id) {
                run.model = Some(id);
                *run = store.upsert_run(run.clone()).await?;
            }
        }
        EngineEvent::Title { title } => {
            if thread_id.is_daemon() {
                return Ok(());
            }
            let mut title = title.trim().to_owned();
            crate::fit::thread_title(&mut title);
            if !title.is_empty() {
                hub.inner.side.titled(&thread_id);
            }
            if !title.is_empty() && hub.enabled(crate::SUMMARY_TITLES_KEY).await {
                store
                    .update_thread(
                        &thread_id,
                        UpdateThread {
                            title: Some(title),
                            ..UpdateThread::default()
                        },
                    )
                    .await?;
            }
        }
        EngineEvent::Item {
            key,
            parent,
            status,
            kind,
        } => apply_item(hub, run, items, key, parent, status, kind).await?,
        EngineEvent::Image {
            key,
            parent,
            path,
            caption,
        } => {
            let (status, kind) = match store_image(hub, &path).await {
                Ok(blob) => (
                    Status::Done,
                    ItemKind::Image {
                        blob,
                        caption: caption.map(Into::into),
                        source: artisan_api::ImageSource::Reply,
                    },
                ),
                Err(ImageFailure::Unkeepable(unkeepable)) => {
                    let reason = diagnostics::chain(&unkeepable);
                    tracing::warn!(thread = %run.thread_id, run = %run.id, key, "the engine's image can't be shown: {reason}");
                    (
                        Status::Done,
                        ItemKind::Notice {
                            kind: artisan_api::NoticeKind::ImageUnavailable,
                            text: reason.into(),
                        },
                    )
                }
                Err(ImageFailure::Store(error)) => return Err(ApplyError::StoreImage(error)),
            };
            apply_item(hub, run, items, key, parent, status, kind).await?;
        }
        EngineEvent::Status { key, status } => {
            if items.hidden.contains(&key) {
                return Ok(());
            }
            let id = identify(store, run, items, &key).await?;
            let tracked = items.by_key.get_mut(&key).unwrap_or_else(|| {
                unreachable!(
                    "invariant: item {id} of run {} is tracked once named",
                    run.id
                )
            });
            if let Tracked::Stored {
                status: tracked_status,
                ..
            } = tracked
                && let Some(item) = store.set_item_status(id, status).await?
            {
                let asked = (*tracked_status == Status::AwaitingUser)
                    != (item.status == Status::AwaitingUser);
                *tracked_status = item.status;
                if asked {
                    items.attention.changed(hub, &thread_id).await;
                }
                if item.status.is_terminal() && !item.is_agent {
                    items.settle(&key);
                }
            }
        }
        EngineEvent::Live {
            target,
            text,
            append,
        } => {
            if let LiveKind::Text { key } | LiveKind::Shell { key } | LiveKind::Progress { key } =
                &target
                && !items.by_key.contains_key(key)
                && !hub.live_has_room(&thread_id)
            {
                return Ok(());
            }
            let target = match target {
                LiveKind::Text { key } => LiveTarget::Text {
                    item_id: identify(store, run, items, &key).await?,
                },
                LiveKind::Reasoning | LiveKind::Narration => LiveTarget::Reasoning {
                    run_id: run.id.clone(),
                },
                LiveKind::Shell { key } => LiveTarget::Shell {
                    item_id: identify(store, run, items, &key).await?,
                },
                LiveKind::Progress { key } => LiveTarget::Progress {
                    item_id: identify(store, run, items, &key).await?,
                },
                LiveKind::Status => LiveTarget::Status {
                    run_id: run.id.clone(),
                },
            };
            hub.publish_live(&thread_id, target, text, append);
        }
        EngineEvent::McpServers(reported) => {
            if let Some(configured) = &items.mcp_issues {
                let issues = crate::mcp_issues::merged(reported, configured);
                show_mcp_issues(hub, run, issues).await?;
            }
        }
        EngineEvent::Commands(commands) => hub.engines().set_commands(run.engine, commands),
        EngineEvent::Usage(usage) => {
            let next = Usage {
                cache_ttl_seconds: usage.cache_ttl_seconds.or(run.usage.cache_ttl_seconds),
                context_used: usage.context_used.or(run.usage.context_used),
                context_window: usage.context_window.or(run.usage.context_window),
                ..usage
            };
            if next != run.usage {
                run.usage = next;
                *run = store.upsert_run(run.clone()).await?;
            }
        }
        EngineEvent::Parked { live, lodging } => {
            items.kept.extend(live);
            items.lodging = Some(lodging);
        }
        EngineEvent::InputAccepted { id } => {
            hub.cleanups().read(&id);
            let (ids, delivered) = items.initial.take_if(|(ack, _)| *ack == id).map_or_else(
                || (vec![id], forge_store::Delivered::Steer),
                |(_, ids)| (ids, forge_store::Delivered::Initial),
            );
            store
                .accept_inputs(thread_id, run.id.clone(), ids, delivered)
                .await?;
        }
    }
    Ok(())
}

async fn store_image(
    hub: &Hub,
    path: &std::path::Path,
) -> Result<artisan_api::BlobHash, ImageFailure> {
    let read = |source| {
        ImageFailure::Unkeepable(UnkeepableImage::Read {
            path: path.to_owned(),
            source,
        })
    };
    if !tokio::fs::metadata(path).await.map_err(read)?.is_file() {
        return Err(ImageFailure::Unkeepable(UnkeepableImage::NotRegular {
            path: path.to_owned(),
        }));
    }
    let file = tokio::fs::File::open(path)
        .await
        .map_err(read)?
        .into_std()
        .await;
    match hub
        .store()
        .put_image_file(path, file, forge_store::ImageTarget::Generated)
        .await
    {
        Ok(blob) => Ok(blob.hash),
        Err(error) => {
            let image_fault = match &*error.cause {
                forge_store::BlobFailure::Rejected(_)
                | forge_store::BlobFailure::TooManyPixels { .. }
                | forge_store::BlobFailure::Undecodable { .. }
                | forge_store::BlobFailure::Image(_)
                | forge_store::BlobFailure::WebPEncode { .. } => true,
                forge_store::BlobFailure::WebPEncoder
                | forge_store::BlobFailure::Io { .. }
                | forge_store::BlobFailure::KeptImages(_)
                | forge_store::BlobFailure::Storage(_) => false,
            };
            Err(if image_fault {
                ImageFailure::Unkeepable(UnkeepableImage::Refused {
                    path: path.to_owned(),
                    source: error,
                })
            } else {
                ImageFailure::Store(error)
            })
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one item's normalization, agent naming and storage stay together"
)]
async fn apply_item(
    hub: &Hub,
    run: &Run,
    items: &mut Work,
    key: String,
    parent: Option<String>,
    status: Status,
    mut kind: ItemKind,
) -> Result<(), ApplyError> {
    items.recovery.observe(&kind);
    crate::fit::item(&mut kind);
    let store = hub.store();
    let thread_id = run.thread_id.clone();
    if let ItemKind::Error { kind, .. } = &kind {
        items.errored = true;
        if *kind == artisan_api::ErrorKind::SignedOut {
            let engines = hub.engines().clone();
            let engine = run.engine;
            tokio::spawn(async move { engines.refresh(engine).await });
        }
    }
    if items.hidden.contains(&key) || spawns_agent(&kind) {
        items.hidden.insert(key, ());
        return Ok(());
    }
    if let ItemKind::Tool {
        tool:
            ToolKind::AgentMessage {
                recipient,
                target: target @ None,
                ..
            },
        ..
    } = &mut kind
    {
        *target = store.agent_by_address(&thread_id, recipient).await?;
    }
    if let ItemKind::Tool {
        tool: ToolKind::Agents {
            addresses, targets, ..
        },
        ..
    } = &mut kind
        && targets.is_empty()
    {
        if let [address] = addresses.as_slice() {
            targets.extend(store.agent_by_address(&thread_id, address).await?);
        } else {
            *targets = store.agent_targets(&thread_id, addresses).await?;
        }
    }
    if let ItemKind::Tool {
        tool: ToolKind::Mcp { server, input, .. },
        title: title @ None,
        ..
    } = &mut kind
        && server == forge_engines::ARTISAN_MCP
        && let Some(input) = input.as_ref().and_then(artisan_api::ToolBody::shown)
    {
        *title = artisan_title(store, input).await?;
    }
    let parent_id = match parent {
        Some(parent) => stored_parent(store, run, items, &parent).await?,
        None => None,
    };
    let id = if matches!(kind, ItemKind::Agent { .. }) {
        match known_item(store, run, items, &key).await? {
            Some(id) => id,
            None => items.id(&key),
        }
    } else {
        identify(store, run, items, &key).await?
    };
    if matches!(kind, ItemKind::Agent { .. })
        && status == Status::Running
        && items
            .by_key
            .get(&key)
            .and_then(Tracked::status)
            .is_some_and(Status::is_terminal)
        && let Some(item) = store.reopen_agent(&id, &run.id).await?
        && let Some(Tracked::Stored {
            status: tracked_status,
            ..
        }) = items.by_key.get_mut(&key)
    {
        *tracked_status = item.status;
    }
    let owner = items.run_of(&key, &run.id).clone();
    let tracked = items.by_key.get_mut(&key).unwrap_or_else(|| {
        unreachable!(
            "invariant: item {id} of run {} is tracked once named",
            run.id
        )
    });
    let before = tracked.status();
    let parent_id = parent_id.or_else(|| tracked.stored_parent().cloned());
    if before.is_none() && parent_id.is_none() {
        hub.clear_live(
            &thread_id,
            LiveTarget::Reasoning {
                run_id: run.id.clone(),
            },
        );
    }
    let finished_text = status.is_terminal() && matches!(kind, ItemKind::AssistantMessage { .. });
    let shown = if finished_text && let ItemKind::AssistantMessage { text, .. } = &kind {
        match text {
            artisan_api::TextContent::Inline(markdown) => {
                crate::resources::written_sources(markdown)
            }
            artisan_api::TextContent::Stored(content) => unreachable!(
                "invariant: the engine sends item {id} of run {} inline, not as {content:?}",
                run.id
            ),
        }
    } else {
        Vec::new()
    };
    let shell_done = status.is_terminal() && matches!(kind, ItemKind::Tool { .. });
    if let Some(weighed) = &mut items.weighed
        && status.is_terminal()
        && !before.is_some_and(Status::is_terminal)
    {
        weighed.finished(&kind, status);
    }
    hub.snapshot_resources(&thread_id, &id, shown).await;
    let saved = store
        .record_engine_item(new_item(
            id.clone(),
            &thread_id,
            Some(&owner),
            parent_id.clone(),
            Some(key.clone()),
            status,
            kind,
        ))
        .await?;
    let asked = (before == Some(Status::AwaitingUser)) != (saved.status == Status::AwaitingUser);
    tracked.store(parent_id, saved.status);
    if saved.status.is_terminal() && !saved.is_agent {
        items.settle(&key);
    }
    if asked {
        items.attention.changed(hub, &thread_id).await;
    }
    if finished_text {
        hub.forget_live(
            &thread_id,
            &LiveTarget::Text {
                item_id: id.clone(),
            },
        );
    }
    if shell_done {
        hub.forget_live(
            &thread_id,
            &LiveTarget::Shell {
                item_id: id.clone(),
            },
        );
        hub.forget_live(&thread_id, &LiveTarget::Progress { item_id: id });
    }
    Ok(())
}

fn open_items(items: &Work) -> Vec<ItemId> {
    items
        .by_key
        .iter()
        .filter(|(key, _)| !items.kept.contains(*key))
        .filter_map(|(_, tracked)| tracked.open())
        .cloned()
        .collect()
}

async fn announce_stop(
    hub: &Hub,
    run: &mut Run,
    items: &Work,
    pending: &[artisan_api::Item],
    stop: &crate::turns::StopSignal,
) {
    let mut stopped = run.clone();
    stopped
        .finish(RunOutcome::Cancelled, None, hub.store().now())
        .expect("invariant: a run announces its stop while it is still running");
    let saved = Box::pin(hub.store().settle_run(forge_store::Settlement {
        run: stopped,
        open: open_items(items),
        attempted: pending.iter().map(|item| item.id.clone()).collect(),
        park: None,
        note: None,
        background_work: false,
    }))
    .await;
    match saved {
        Ok((stopped, _)) => {
            *run = stopped;
            stop.resolve(Ok(()));
        }
        Err(error) => {
            tracing::warn!(thread = %run.thread_id, run = %run.id, "save the stop before the engine confirms it; it is saved when the run ends: {}", diagnostics::chain(&error));
            stop.resolve(Err(Arc::new(error)));
        }
    }
}

async fn finish(
    hub: &Hub,
    run: &mut Run,
    items: &Work,
    ending: Ending,
    ended: RunOutcome,
    attempted: Vec<ItemId>,
    park: Option<forge_store::Park>,
) -> crate::turns::Ended {
    let open = open_items(items);
    let disk_full = matches!(ending, Ending::DiskFull(_));
    let error = ending.into_error();
    if let Some(error) = &error {
        tracing::warn!(thread = %run.thread_id, run = %run.id, outcome = ?ended, failure_bytes = error.len(), "the run ended with a failure, shown in the thread");
    }
    let note = match error.as_deref() {
        Some(error) if !items.errored || disk_full => Some(new_item(
            ItemId::new(),
            &run.thread_id,
            Some(&run.id),
            None,
            None,
            Status::Done,
            ItemKind::Error {
                kind: if disk_full {
                    artisan_api::ErrorKind::DiskFull
                } else {
                    artisan_api::ErrorKind::Execution
                },
                message: error.to_owned().into(),
                retryable: false,
            },
        )),
        Some(_) | None => None,
    };
    if let RunState::Finished {
        outcome,
        error: recorded,
        ..
    } = &mut run.state
        && *outcome == ended
    {
        *recorded = error;
    } else if let Err(announced) = run.finish(ended, error, hub.store().now()) {
        unreachable!("invariant: {announced}");
    }
    let settlement = forge_store::Settlement {
        run: run.clone(),
        open,
        attempted,
        park,
        note,
        background_work: items.lodging.is_some_and(|lodging| {
            (hub.inner.harness_for)(run.engine).lodges(&run.thread_id, lodging)
        }),
    };
    match hub.store().settle_run(settlement.clone()).await {
        Ok((_, parked)) => {
            if let Some(park) = park.filter(|_| parked) {
                tracing::info!(thread = %run.thread_id, run = %run.id, continuation = ?park.continuation,
                    due_at = park.due_at, "parked a failed turn");
            }
            crate::turns::Ended::Settled
        }
        Err(error) => {
            tracing::error!(thread = %run.thread_id, run = %run.id, "the run's end could not be saved; retrying until it is: {}", diagnostics::chain(&error));
            crate::turns::Ended::Unsaved {
                settlement: Box::new(settlement),
                error: Arc::new(error),
            }
        }
    }
}

fn new_item(
    id: ItemId,
    thread_id: &ThreadId,
    run_id: Option<&RunId>,
    parent_id: Option<ItemId>,
    native_id: Option<String>,
    status: Status,
    kind: ItemKind,
) -> NewItem {
    NewItem {
        id,
        thread_id: thread_id.clone(),
        run_id: run_id.cloned(),
        parent_id,
        native_id,
        status,
        kind,
    }
}

#[cfg(test)]
#[path = "../tests/run/launch.rs"]
mod launch_tests;

#[cfg(test)]
#[path = "../tests/run/ending.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/run/artisan_title.rs"]
mod artisan_title_tests;
