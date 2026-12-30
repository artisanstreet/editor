#[cfg(test)]
#[path = "../tests/opencode/agents.rs"]
mod agent_tests;
#[cfg(test)]
#[path = "../tests/opencode/cancellation.rs"]
mod cancellation_tests;
mod decoder;
mod goal;
#[cfg(test)]
#[path = "../tests/opencode/goal.rs"]
mod goal_tests;

#[cfg(test)]
#[path = "../tests/opencode/background.rs"]
mod background_tests;
#[cfg(test)]
#[path = "../tests/opencode/endings.rs"]
mod ending_tests;
#[cfg(test)]
#[path = "../tests/opencode/forms.rs"]
mod form_tests;
#[cfg(test)]
#[path = "../tests/opencode/output.rs"]
mod output_tests;
mod resident;
#[cfg(test)]
#[path = "../tests/opencode/resident.rs"]
mod resident_tests;
mod side;
#[cfg(test)]
#[path = "../tests/opencode/takeover.rs"]
mod takeover_tests;
#[cfg(test)]
#[path = "../tests/opencode/unit.rs"]
mod tests;

pub use decoder::DecodeError;
pub use goal::{ClearGoalError, GoalError};
pub use side::SideQueryError;

use crate::process::{self, EngineProcess, ReadError, SpawnError, StderrWritten};
use crate::{EngineEvent, Harness, Input, Outcome, RunIo, Turn, UserInput};
use artisan_api::{EngineConfig, ItemId, Permissions, ThreadId};
use base64::Engine as _;
use decoder::{Answered, Decoder, Method};
use futures::StreamExt as _;
use futures::future::BoxFuture;
use resident::{Change, Claim, Opening, Tenancy};
use serde_json::{Value, json};
use sse_core::{SseDecoder, SseEvent, SseStream};
use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;

const READY_TIMEOUT: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const SETTLE_GRACE: Duration = Duration::from_secs(5);
const SERVER_PREFIX: &str = "server-";
const MAX_EVENT_BYTES: NonZeroUsize = NonZeroUsize::new(process::MAX_LINE_BYTES).unwrap();

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("no OS randomness for the OpenCode password")]
    Password(#[source] getrandom::Error),
    #[error("encode Forge's OpenCode agents")]
    EncodeAgents(#[source] serde_json::Error),
    #[error("create the folder for this OpenCode server's agents in {}", path.display())]
    AgentsFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write Forge's OpenCode agents to {}", path.display())]
    WriteAgents {
        path: PathBuf,
        #[source]
        source: artisan_paths::private::PrivateFileError,
    },
    #[error("write Forge's OpenCode shell plugin to {}", path.display())]
    WritePlugin {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("start OpenCode")]
    Spawn(#[source] SpawnError),
    #[error("OpenCode did not start within {} s", READY_TIMEOUT.as_secs())]
    ReadyTimedOut,
    #[error("read OpenCode's startup output")]
    ReadyRead(#[source] ReadError),
    #[error("OpenCode exited before it was ready")]
    ExitedEarly,
    #[error("build the OpenCode HTTP client")]
    Client(#[source] reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("encode the body for OpenCode {path}")]
    Encode {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("call OpenCode {path}")]
    Send {
        path: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("read OpenCode's reply to {path}")]
    Read {
        path: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("OpenCode {path} answered {status}: {body}")]
    Status {
        path: String,
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("OpenCode {path} answered with invalid JSON")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SubscribeError {
    #[error("subscribe to OpenCode events")]
    Send(#[source] reqwest::Error),
    #[error("OpenCode refused the event stream: {status}")]
    Refused { status: reqwest::StatusCode },
    #[error("OpenCode's event stream sent nothing in {}s", REQUEST_TIMEOUT.as_secs())]
    Silent,
    #[error("OpenCode's event stream closed at once")]
    Closed,
}

#[derive(Debug, thiserror::Error)]
pub enum InputError {
    #[error("read image {}", path.display())]
    Image {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("send the prompt")]
    Prompt(#[source] ApiError),
    #[error("OpenCode admitted the prompt without a message id")]
    NoMessageId,
    #[error("run /goal")]
    Goal(#[source] GoalError),
    #[error("run /compact")]
    Compact(#[source] ApiError),
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("start the OpenCode server")]
    Server(#[source] ServerError),
    #[error("open OpenCode's event stream")]
    Subscribe(#[source] SubscribeError),
    #[error("switch OpenCode session {session} to agent {agent}")]
    Agent {
        session: String,
        agent: &'static str,
        #[source]
        source: Box<ApiError>,
    },
    #[error("switch OpenCode session {session} to model {model}")]
    Model {
        session: String,
        model: Value,
        #[source]
        source: Box<ApiError>,
    },
    #[error("create an OpenCode session")]
    Create(#[source] Box<ApiError>),
    #[error("OpenCode created a session without an id")]
    NoSessionId,
    #[error("interrupt OpenCode session {session}")]
    Interrupt {
        session: String,
        #[source]
        source: Box<ApiError>,
    },
    #[error("send message {item} to OpenCode session {session}")]
    Input {
        session: String,
        item: ItemId,
        #[source]
        source: Box<InputError>,
    },
    #[error("clear the goal of OpenCode session {session}")]
    ClearGoal {
        session: String,
        #[source]
        source: Box<GoalError>,
    },
    #[error("answer OpenCode request {path} for item {key}")]
    Answer {
        key: String,
        path: String,
        #[source]
        source: Box<ApiError>,
    },
    #[error("decode an OpenCode event")]
    Decode(#[source] DecodeError),
    #[error("OpenCode's event stream closed mid-run")]
    StreamClosed,
    #[error("OpenCode exited mid-run")]
    Exited,
    #[error("read OpenCode's output")]
    Stdout(#[source] ReadError),
}

#[derive(Debug, thiserror::Error)]
pub enum SetTitleError {
    #[error("thread {thread} has no OpenCode session")]
    NoSession { thread: ThreadId },
    #[error("start the OpenCode server")]
    Server(#[source] ServerError),
    #[error("rename OpenCode session {session}")]
    Rename {
        session: String,
        #[source]
        source: ApiError,
    },
}

#[derive(Debug)]
pub struct OpenCodeHarness;

impl Harness for OpenCodeHarness {
    fn clear_goal(&self, turn: Turn) -> BoxFuture<'static, Result<(), crate::ClearGoalError>> {
        let thread = turn.thread_id.clone();
        Box::pin(async move {
            goal::clear_goal(turn)
                .await
                .map_err(|source| crate::ClearGoalError::OpenCode {
                    thread,
                    source: Box::new(source),
                })
        })
    }

    fn side_query(
        &self,
        turn: Turn,
        cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'static, Result<crate::SideReply, crate::SideQueryError>> {
        let thread = turn.thread_id.clone();
        Box::pin(async move {
            side::side_query(turn, cancel)
                .await
                .map_err(|source| crate::SideQueryError::OpenCode {
                    thread,
                    source: Box::new(source),
                })
        })
    }

    fn set_title(
        &self,
        turn: Turn,
        title: String,
    ) -> BoxFuture<'static, Result<(), crate::SetTitleError>> {
        let thread = turn.thread_id.clone();
        Box::pin(async move {
            set_title(turn, title)
                .await
                .map_err(|source| crate::SetTitleError::OpenCode {
                    thread,
                    source: Box::new(source),
                })
        })
    }

    fn compact(
        &self,
        turn: Turn,
        cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'static, Result<crate::SideReply, crate::SideQueryError>> {
        let thread = turn.thread_id.clone();
        Box::pin(async move {
            side::compact(turn, cancel)
                .await
                .map_err(|source| crate::SideQueryError::OpenCode {
                    thread,
                    source: Box::new(source),
                })
        })
    }

    fn run(&self, turn: Turn, mut io: RunIo) -> BoxFuture<'static, Outcome> {
        Box::pin(async move { run_outcome(&turn, &mut io, Opening::Prompt, SETTLE_GRACE).await })
    }

    fn resume(&self, turn: Turn, mut io: RunIo) -> BoxFuture<'static, Outcome> {
        Box::pin(async move { run_outcome(&turn, &mut io, Opening::Woken, SETTLE_GRACE).await })
    }

    fn release(&self, thread: &ThreadId, lodging: crate::Lodging) {
        resident::release(thread, lodging);
    }

    fn lodges(&self, thread: &ThreadId, lodging: crate::Lodging) -> bool {
        resident::lodges(thread, lodging)
    }
}

enum Driven {
    Ended(Outcome),
    Parked {
        held: Box<resident::Held>,
        lodging: crate::Lodging,
    },
}

async fn run_outcome(turn: &Turn, io: &mut RunIo, opening: Opening, grace: Duration) -> Outcome {
    let (result, stderr) = run(turn, io, opening, grace).await;
    match result {
        Ok(outcome) => outcome,
        Err(failure) => {
            {
                let error: &dyn std::error::Error = &failure;
                tracing::warn!(thread = %turn.thread_id, error, "OpenCode run failed");
            }
            Outcome::failed(format!("{}; {stderr}", diagnostics::chain(&failure)))
        }
    }
}

async fn set_title(turn: Turn, title: String) -> Result<(), SetTitleError> {
    let session = turn
        .session_id
        .clone()
        .ok_or_else(|| SetTitleError::NoSession {
            thread: turn.thread_id.clone(),
        })?;
    let (mut server, password, _agents) = prepare(&turn).await.map_err(SetTitleError::Server)?;
    let result = async {
        let api = connect(&mut server, password)
            .await
            .map_err(SetTitleError::Server)?;
        let path = format!("/api/session/{session}");
        let body = serde_json::to_vec(&json!({ "title": title })).map_err(|source| {
            SetTitleError::Rename {
                session: session.clone(),
                source: ApiError::Encode {
                    path: path.clone(),
                    source,
                },
            }
        })?;
        let request = api
            .client
            .patch(format!("{}{path}", api.base))
            .timeout(REQUEST_TIMEOUT)
            .header("content-type", "application/json")
            .body(body);
        api.send(request, &path)
            .await
            .map(drop)
            .map_err(|source| SetTitleError::Rename {
                session: session.clone(),
                source,
            })
    }
    .await;
    server.kill().await;
    server.finish().await;
    result
}

async fn prepare(turn: &Turn) -> Result<(EngineProcess, String, AgentsDir), ServerError> {
    let password = password()?;
    let agents = write_agents(
        &turn.home,
        &turn.launch.readable,
        turn.launch.subagent_limit,
    )?;
    let server = spawn(turn, &password, agents.path()).await?;
    Ok((server, password, agents))
}

async fn connect(server: &mut EngineProcess, password: String) -> Result<Api, ServerError> {
    let base = tokio::time::timeout(READY_TIMEOUT, ready(server))
        .await
        .map_err(|_elapsed| ServerError::ReadyTimedOut)??;
    Api::new(base, password)
}

enum Adoption {
    Held(Box<resident::Held>),
    Lost { session: String },
    Absent,
}

async fn adopt(turn: &Turn, io: &RunIo, opening: Opening) -> Adoption {
    let mut held = match resident::claim(&turn.thread_id).await {
        Claim::Held(held) => held,
        Claim::Lost(mut held) => {
            emit_all(io, std::mem::take(&mut held.heard)).await;
            return Adoption::Lost {
                session: held.live.session,
            };
        }
        Claim::Absent => return Adoption::Absent,
    };
    let mut changes = held.tenancy.changes(turn);
    if turn
        .session_id
        .as_deref()
        .is_some_and(|id| id != held.live.session)
    {
        changes.push(Change::Session);
    }
    let kept = resident::outlasts(&changes, opening, resident::heard(&held.live.decoder));
    if !changes.is_empty() {
        tracing::info!(thread = %turn.thread_id, ?changes, kept, "the launch settings changed while OpenCode was parked");
    }
    if !kept {
        held.live.server.note(&format!(
            "the thread's launch settings changed ({changes:?}); the parked OpenCode session ends"
        ));
        held.live.server.kill().await;
        held.live.server.finish().await;
        emit_all(io, std::mem::take(&mut held.heard)).await;
        emit_all(io, held.live.decoder.finish()).await;
        return Adoption::Absent;
    }
    emit_all(io, std::mem::take(&mut held.heard)).await;
    follow_settings(&mut held, turn).await;
    Adoption::Held(held)
}

async fn follow_settings(held: &mut resident::Held, turn: &Turn) {
    let resident::Live { api, session, .. } = &held.live;
    let applied = &held.tenancy.applied;
    let wanted = &turn.config;
    let followed = async {
        if applied.permissions != wanted.permissions {
            choose_agent(api, session, wanted.permissions).await?;
        }
        if (&applied.model, &applied.variant) != (&wanted.model, &wanted.variant) {
            choose_model(api, session, wanted).await?;
        }
        Ok::<_, RunError>(())
    }
    .await;
    match followed {
        Ok(()) => held.tenancy.applied = wanted.clone(),
        Err(failure) => {
            let error: &dyn std::error::Error = &failure;
            tracing::warn!(thread = %turn.thread_id, error, "OpenCode did not take the changed settings");
        }
    }
}

fn recovering(turn: &Turn, session: String) -> Turn {
    let mut turn = turn.clone();
    turn.session_id = Some(session);
    resident::RECOVERY_PROMPT.clone_into(&mut turn.input.text);
    turn.input.images.clear();
    turn
}

async fn run(
    turn: &Turn,
    io: &mut RunIo,
    opening: Opening,
    grace: Duration,
) -> (Result<Outcome, RunError>, StderrWritten) {
    match (adopt(turn, io, opening).await, opening) {
        (Adoption::Held(held), Opening::Prompt) => {
            let resident::Held { live, tenancy, .. } = *held;
            converse(turn, io, Entry::Prompted, live, tenancy, grace).await
        }
        (Adoption::Held(held), Opening::Woken) => {
            let resident::Held { live, tenancy, .. } = *held;
            let session = live.session.clone();
            let ended = converse(turn, io, Entry::Woken, live, tenancy, grace).await;
            if matches!(ended.0, Err(RunError::Exited | RunError::StreamClosed)) {
                tracing::warn!(thread = %turn.thread_id, "OpenCode exited as a run took it over; resuming it in a new process");
                begin(&recovering(turn, session), io, grace).await
            } else {
                ended
            }
        }
        (Adoption::Lost { session }, Opening::Woken) => {
            tracing::warn!(thread = %turn.thread_id, "the parked OpenCode session ended on its own; resuming it in a new process");
            begin(&recovering(turn, session), io, grace).await
        }
        (Adoption::Absent, Opening::Woken) => {
            tracing::info!(thread = %turn.thread_id, "no parked OpenCode session waits for this run");
            (Ok(Outcome::Done), StderrWritten::default())
        }
        (Adoption::Lost { .. } | Adoption::Absent, Opening::Prompt) => begin(turn, io, grace).await,
    }
}

async fn begin(
    turn: &Turn,
    io: &mut RunIo,
    grace: Duration,
) -> (Result<Outcome, RunError>, StderrWritten) {
    let (mut server, password, agents) = match prepare(turn).await {
        Ok(prepared) => prepared,
        Err(source) => return (Err(RunError::Server(source)), StderrWritten::default()),
    };
    let cancel = io.cancel.clone();
    let connected = async {
        let api = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(None),
            api = connect(&mut server, password) => api.map_err(RunError::Server)?,
        };
        let events = subscribe(&api).await.map_err(RunError::Subscribe)?;
        let session = open_session(turn, &api).await?;
        Ok(Some((api, events, session)))
    }
    .await;
    match connected {
        Ok(Some((api, events, session))) => {
            let decoder = Decoder::new(Some(session.clone()));
            let live = resident::Live {
                server,
                api,
                events,
                _agents: agents,
                session,
                decoder,
            };
            converse(turn, io, Entry::Fresh, live, Tenancy::of(turn), grace).await
        }
        Ok(None) => {
            server.kill().await;
            server.finish().await;
            (Ok(Outcome::Cancelled), server.stderr())
        }
        Err(error) => {
            server.kill().await;
            server.finish().await;
            (Err(error), server.stderr())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Fresh,
    Prompted,
    Woken,
}

async fn converse(
    turn: &Turn,
    io: &mut RunIo,
    entry: Entry,
    live: resident::Live,
    tenancy: Tenancy,
    grace: Duration,
) -> (Result<Outcome, RunError>, StderrWritten) {
    match drive(turn, io, entry, live, tenancy).await {
        Ok(Driven::Parked { held, lodging }) => {
            resident::park(turn.thread_id.clone(), lodging, *held, grace, &io.residency);
            (Ok(Outcome::Done), StderrWritten::default())
        }
        Ok(Driven::Ended(outcome)) => (Ok(outcome), StderrWritten::default()),
        Err(failure) => (Err(failure.error), failure.stderr),
    }
}

fn agent_config(env: &mut Vec<(String, String)>, dir: &Path, inherited_file: bool) {
    let (key, path) = if inherited_file || env.iter().any(|(name, _)| name == "OPENCODE_CONFIG") {
        ("OPENCODE_CONFIG_DIR", dir.to_path_buf())
    } else {
        ("OPENCODE_CONFIG", dir.join("opencode.json"))
    };
    env.push((key.to_owned(), path.to_string_lossy().into_owned()));
}

async fn spawn(
    turn: &Turn,
    password: &str,
    config_dir: &Path,
) -> Result<EngineProcess, ServerError> {
    let mut launch = turn.clone();
    let mut env = turn.launch.env.clone();
    agent_config(
        &mut env,
        config_dir,
        std::env::var_os("OPENCODE_CONFIG").is_some(),
    );
    env.extend(
        [
            ("OPENCODE_SERVER_PASSWORD", password),
            ("OPENCODE_ENABLE_QUESTION_TOOL", "1"),
            ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
            ("OPENCODE_CLIENT", "artisan-editor"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    );
    launch.launch.env = env;
    let args = ["serve", "--hostname", "127.0.0.1", "--port", "0"].map(str::to_owned);
    process::spawn(&launch, &args)
        .await
        .map_err(ServerError::Spawn)
}

async fn ready(server: &mut EngineProcess) -> Result<String, ServerError> {
    while let Some(line) = server.next_line().await.map_err(ServerError::ReadyRead)? {
        if let Some((_, url)) = line.split_once("listening on ") {
            return Ok(url.trim().trim_end_matches('/').to_owned());
        }
        tracing::debug!(target: "engine_stdout", bytes = line.len(), "OpenCode wrote to stdout");
    }
    Err(ServerError::ExitedEarly)
}

enum Exchanged {
    Ended(Outcome),
    Parked(crate::Lodging),
}

struct DriveFailure {
    error: RunError,
    stderr: StderrWritten,
}

async fn drive(
    turn: &Turn,
    io: &mut RunIo,
    entry: Entry,
    mut live: resident::Live,
    mut tenancy: Tenancy,
) -> Result<Driven, Box<DriveFailure>> {
    io.emit(EngineEvent::Session {
        id: live.session.clone(),
    })
    .await;
    let cancel = io.cancel.clone();
    let exchanged = tokio::select! {
        biased;
        () = cancel.cancelled() => interrupt(io, &mut live).await,
        result = exchange(turn, io, entry, &mut live, &mut tenancy.applied) => result,
    };
    match exchanged {
        Ok(Exchanged::Parked(lodging)) => Ok(Driven::Parked {
            lodging,
            held: Box::new(resident::Held {
                live,
                tenancy,
                heard: Vec::new(),
            }),
        }),
        Ok(Exchanged::Ended(outcome)) => {
            live.server.kill().await;
            live.server.finish().await;
            Ok(Driven::Ended(outcome))
        }
        Err(error) => {
            live.server.kill().await;
            live.server.finish().await;
            Err(Box::new(DriveFailure {
                error,
                stderr: live.server.stderr(),
            }))
        }
    }
}

async fn interrupt(io: &RunIo, live: &mut resident::Live) -> Result<Exchanged, RunError> {
    let session = &live.session;
    live.api
        .post(&format!("/api/session/{session}/interrupt"), None)
        .await
        .map_err(|source| RunError::Interrupt {
            session: session.clone(),
            source: Box::new(source),
        })?;
    emit_all(io, live.decoder.cancel()).await;
    Ok(Exchanged::Ended(Outcome::Cancelled))
}

async fn exchange(
    turn: &Turn,
    io: &mut RunIo,
    entry: Entry,
    held: &mut resident::Live,
    applied: &mut EngineConfig,
) -> Result<Exchanged, RunError> {
    let resident::Live {
        server,
        api,
        events,
        session,
        decoder,
        ..
    } = held;
    let session = &*session;
    if entry == Entry::Fresh {
        if let Some(commands) = commands(api).await {
            io.emit(EngineEvent::Commands(commands)).await;
        }
        if let Err(failure) = goal::refresh(api, session, decoder, io, false).await {
            let error: &dyn std::error::Error = &failure;
            tracing::debug!(session, error, "OpenCode goal unavailable");
        }
    }
    if entry != Entry::Woken {
        send_input(api, session, &turn.input, decoder, io).await?;
    }
    loop {
        if let Some(follow_up) = decoder.take_after_compaction() {
            let failed = |source| RunError::Input {
                session: session.clone(),
                item: follow_up.id.clone(),
                source: Box::new(source),
            };
            let message = send_prompt(api, session, &follow_up)
                .await
                .map_err(failed)?;
            emit_all(io, decoder.prompt_sent(&message, None)).await;
        }
        if decoder.idle() || decoder.should_park() {
            match io.inbox.try_recv() {
                Ok(input) => {
                    handle_input(api, session, decoder, io, input, applied).await?;
                    continue;
                }
                Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected) => {
                    return Ok(settle(io, decoder).await);
                }
            }
        }
        tokio::select! {
            biased;
            Some(input) = io.inbox.recv() => handle_input(api, session, decoder, io, input, applied).await?,
            event = events.recv() => match event {
                Some(data) => emit_all(io, decoder.feed(&data).map_err(RunError::Decode)?).await,
                None => return Err(RunError::StreamClosed),
            },
            line = server.next_line() => match line {
                Ok(Some(line)) => tracing::debug!(target: "engine_stdout", bytes = line.len(), "OpenCode wrote to stdout"),
                Ok(None) => return Err(RunError::Exited),
                Err(source) => return Err(RunError::Stdout(source)),
            },
        }
    }
}

async fn settle(io: &RunIo, decoder: &mut Decoder) -> Exchanged {
    if decoder.idle() {
        return Exchanged::Ended(decoder.error.take().map_or(Outcome::Done, |failure| {
            Outcome::Failed(failure.into_failure())
        }));
    }
    if let Some(clear) = decoder.clear_background_wait() {
        io.emit(clear).await;
    }
    decoder.start_next_run();
    let lodging = crate::Lodging::next();
    io.emit(EngineEvent::Parked {
        live: decoder.live_keys(),
        lodging,
    })
    .await;
    Exchanged::Parked(lodging)
}

async fn choose_agent(api: &Api, session: &str, permissions: Permissions) -> Result<(), RunError> {
    let agent = agent_name(permissions);
    api.post(
        &format!("/api/session/{session}/agent"),
        Some(&json!({ "agent": agent })),
    )
    .await
    .map(drop)
    .map_err(|source| RunError::Agent {
        session: session.to_owned(),
        agent,
        source: Box::new(source),
    })
}

async fn choose_model(api: &Api, session: &str, config: &EngineConfig) -> Result<(), RunError> {
    let Some(model) = model_ref(config.model.as_deref(), config.variant.as_deref()) else {
        return Ok(());
    };
    api.post(
        &format!("/api/session/{session}/model"),
        Some(&json!({ "model": model })),
    )
    .await
    .map(drop)
    .map_err(|source| RunError::Model {
        session: session.to_owned(),
        model,
        source: Box::new(source),
    })
}

async fn open_session(turn: &Turn, api: &Api) -> Result<String, RunError> {
    Ok(if let Some(session) = &turn.session_id {
        choose_agent(api, session, turn.config.permissions).await?;
        choose_model(api, session, &turn.config).await?;
        session.clone()
    } else {
        let mut body = json!({
            "agent": agent_name(turn.config.permissions),
            "location": { "directory": turn.cwd.to_string_lossy() },
        });
        if let Some(model) = model_ref(turn.config.model.as_deref(), turn.config.variant.as_deref())
        {
            body["model"] = model;
        }
        if let Some(title) = &turn.launch.session_title {
            body["title"] = json!(title);
        }
        let created = api
            .post("/api/session", Some(&body))
            .await
            .map_err(|source| RunError::Create(Box::new(source)))?;
        created["data"]["id"]
            .as_str()
            .ok_or(RunError::NoSessionId)?
            .to_owned()
    })
}

async fn handle_input(
    api: &Api,
    session: &str,
    decoder: &mut Decoder,
    io: &RunIo,
    input: Input,
    applied: &mut EngineConfig,
) -> Result<(), RunError> {
    match input {
        Input::Steer(input) => {
            send_input(api, session, &input, decoder, io).await?;
        }
        Input::InterruptSteer(input) => {
            if decoder.turn_open()
                && let Err(source) = api
                    .post(&format!("/api/session/{session}/interrupt"), None)
                    .await
            {
                let error: &dyn std::error::Error = &source;
                tracing::warn!(
                    session,
                    error,
                    "couldn't interrupt OpenCode before steering"
                );
            }
            send_input(api, session, &input, decoder, io).await?;
        }
        Input::ClearGoal => {
            goal::command(api, session, "clear", &[])
                .await
                .map_err(|source| RunError::ClearGoal {
                    session: session.to_owned(),
                    source: Box::new(GoalError::Command(source)),
                })?;
            emit_all(io, decoder.goal_changed(session, None)).await;
        }
        Input::SetPermissions(permissions) => {
            choose_agent(api, session, permissions).await?;
            applied.permissions = permissions;
        }
        Input::Answer { key, answer } => match decoder.answer(&key, &answer) {
            Answered::Reply { reply, events } => {
                let request = match reply.method {
                    Method::Post => api.post(&reply.path, reply.body.as_ref()).await,
                    Method::Delete => api.delete(&reply.path).await,
                };
                request.map_err(|source| RunError::Answer {
                    key: key.clone(),
                    path: reply.path.clone(),
                    source: Box::new(source),
                })?;
                emit_all(io, events).await;
            }
            Answered::Invalid(events) => emit_all(io, events).await,
            Answered::Unexpected => {
                tracing::warn!(session, key, "no pending OpenCode request for this answer");
            }
        },
    }
    Ok(())
}

async fn send_input(
    api: &Api,
    session: &str,
    input: &UserInput,
    decoder: &mut Decoder,
    io: &RunIo,
) -> Result<(), RunError> {
    let failed = |source| RunError::Input {
        session: session.to_owned(),
        item: input.id.clone(),
        source: Box::new(source),
    };
    if let Some(rest) = crate::commands::compact_argument(&input.text) {
        emit_all(io, decoder.start_compaction(session)).await;
        if let Err(source) = api
            .post(&format!("/api/session/{session}/compact"), Some(&json!({})))
            .await
        {
            emit_all(io, decoder.fail_compaction(session)).await;
            return Err(failed(InputError::Compact(source)));
        }
        io.emit(EngineEvent::InputAccepted {
            id: input.id.clone(),
        })
        .await;
        if !rest.is_empty() || !input.images.is_empty() {
            decoder.queue_after_compaction(UserInput {
                id: input.id.clone(),
                text: rest.to_owned(),
                images: input.images.clone(),
            });
        }
        return Ok(());
    }
    if let Some(text) = goal::argument(&input.text) {
        let files = input_files(input).await.map_err(failed)?;
        goal::command(api, session, text, &files)
            .await
            .map_err(|source| failed(InputError::Goal(GoalError::Command(source))))?;
        goal::refresh(api, session, decoder, io, true)
            .await
            .map_err(|source| failed(InputError::Goal(source)))?;
        io.emit(EngineEvent::InputAccepted {
            id: input.id.clone(),
        })
        .await;
        return Ok(());
    }
    let message = send_prompt(api, session, input).await.map_err(failed)?;
    emit_all(io, decoder.prompt_sent(&message, Some(input.id.clone()))).await;
    Ok(())
}

async fn input_files(input: &UserInput) -> Result<Vec<Value>, InputError> {
    let mut files = Vec::new();
    for path in &input.images {
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|source| InputError::Image {
                path: path.clone(),
                source,
            })?;
        let mime = match path.extension().and_then(|extension| extension.to_str()) {
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            _ => "image/webp",
        };
        files.push(json!({
            "uri": format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)),
            "name": path.file_name().map(|name| name.to_string_lossy().into_owned()),
        }));
    }
    Ok(files)
}

async fn send_prompt(api: &Api, session: &str, input: &UserInput) -> Result<String, InputError> {
    let files = input_files(input).await?;
    let body = json!({ "text": input.text, "files": files, "delivery": "steer" });
    let admitted = api
        .post(&format!("/api/session/{session}/prompt"), Some(&body))
        .await
        .map_err(InputError::Prompt)?;
    let message = admitted["data"]["id"]
        .as_str()
        .ok_or(InputError::NoMessageId)?;
    Ok(message.to_owned())
}

async fn emit_all(io: &RunIo, events: Vec<EngineEvent>) {
    for event in events {
        io.emit(event).await;
    }
}

fn model_ref(model: Option<&str>, variant: Option<&str>) -> Option<Value> {
    let (provider, id) = model?.split_once('/')?;
    let mut model = json!({ "providerID": provider, "id": id });
    if let Some(variant) = variant.filter(|variant| !variant.is_empty()) {
        model["variant"] = json!(variant);
    }
    Some(model)
}

const fn agent_name(permissions: Permissions) -> &'static str {
    match permissions {
        Permissions::Auto => "artisan-auto",
        Permissions::Full => "artisan-full",
    }
}

fn folder_pattern(dir: &Path) -> String {
    format!("{}/*", dir.to_string_lossy().replace('\\', "/"))
}

fn permission(permissions: Permissions, readable: &[PathBuf]) -> Value {
    match permissions {
        Permissions::Auto => {
            let mut external = serde_json::Map::from_iter([("*".to_owned(), json!("deny"))]);
            for dir in readable {
                external.insert(folder_pattern(dir), json!("allow"));
            }
            json!({ "*": "allow", "bash": "ask", "external_directory": external })
        }
        Permissions::Full => {
            json!({ "*": "allow", "external_directory": "allow", "doom_loop": "allow" })
        }
    }
}

static OWN_SERVERS: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());

fn own_servers() -> std::sync::MutexGuard<'static, BTreeSet<PathBuf>> {
    OWN_SERVERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug)]
struct AgentsDir(tempfile::TempDir);

impl AgentsDir {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for AgentsDir {
    fn drop(&mut self) {
        own_servers().remove(self.0.path());
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SweepServersError {
    #[error("list the OpenCode server folders in {}", path.display())]
    List {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn servers_folder(home: &Path) -> PathBuf {
    crate::home::forge_records(home).join("opencode")
}

pub fn sweep_leftover_servers(data_dir: &Path) -> Result<usize, SweepServersError> {
    sweep_servers(&crate::install::Layout::new(data_dir).home(artisan_api::EngineId::OpenCode))
}

fn sweep_servers(home: &Path) -> Result<usize, SweepServersError> {
    let parent = servers_folder(home);
    let own = own_servers();
    let listed = match std::fs::read_dir(&parent) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        listed => listed
            .and_then(|entries| {
                entries
                    .map(|entry| entry.map(|entry| entry.path()))
                    .collect::<std::io::Result<Vec<_>>>()
            })
            .map_err(|source| SweepServersError::List {
                path: parent.clone(),
                source,
            })?,
    };
    let leftovers: Vec<PathBuf> = listed
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(SERVER_PREFIX))
                && !own.contains(path)
        })
        .collect();
    let removed = leftovers
        .iter()
        .filter(|path| match remove_leftover(path) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "remove the leftover OpenCode server folder");
                false
            }
        })
        .count();
    Ok(removed)
}

fn remove_leftover(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.file_type().is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

const SHELL_ENVIRONMENT: &str = "shell-environment";
const SHELL_ENVIRONMENT_SOURCE: &str = include_str!("opencode/shell_environment.ts");

fn write_agents(
    home: &Path,
    readable: &[PathBuf],
    limit: artisan_api::SubagentLimit,
) -> Result<AgentsDir, ServerError> {
    let parent = servers_folder(home);
    let dir = {
        let mut own = own_servers();
        let dir = std::fs::create_dir_all(&parent)
            .and_then(|()| {
                tempfile::Builder::new()
                    .prefix(SERVER_PREFIX)
                    .tempdir_in(&parent)
            })
            .map_err(|source| ServerError::AgentsFolder {
                path: parent.clone(),
                source,
            })?;
        own.insert(dir.path().to_path_buf());
        AgentsDir(dir)
    };
    let agents: serde_json::Map<String, Value> = [Permissions::Auto, Permissions::Full]
        .into_iter()
        .map(|permissions| {
            let mut agent = json!({
                "mode": "primary",
                "hidden": true,
                "description": "Artisan's execution policy.",
                "permission": permission(permissions, readable),
            });
            if let Some(limit) = limit {
                agent["permission"]["task"] = json!("deny");
                agent["permission"]["subagent"] = json!("deny");
                agent["prompt"] = json!(crate::harness::delegation_instructions(limit));
            }
            (agent_name(permissions).to_owned(), agent)
        })
        .collect();
    let mut agents = agents;
    agents.insert(
        "artisan-summary".to_owned(),
        json!({
            "mode": "primary", "hidden": true,
            "description": "Summarize historical conversation without taking actions.",
            "permission": { "*": "deny" },
        }),
    );
    let plugin = dir.path().join(SHELL_ENVIRONMENT);
    std::fs::create_dir(&plugin)
        .and_then(|()| std::fs::write(plugin.join("index.ts"), SHELL_ENVIRONMENT_SOURCE))
        .map_err(|source| ServerError::WritePlugin {
            path: plugin.clone(),
            source,
        })?;
    let config = json!({
        "$schema": "https://opencode.ai/config.json",
        "agent": agents,
        "plugins": [{
            "package": format!("./{SHELL_ENVIRONMENT}"),
            "options": crate::engines::user_directories(),
        }],
    });
    let bytes = serde_json::to_vec_pretty(&config).map_err(ServerError::EncodeAgents)?;
    let path = dir.path().join("opencode.json");
    artisan_paths::private::write_file(&path, &bytes)
        .map_err(|source| ServerError::WriteAgents { path, source })?;
    Ok(dir)
}

fn password() -> Result<String, ServerError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(ServerError::Password)?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

struct Api {
    client: reqwest::Client,
    base: String,
    password: String,
}

async fn commands(api: &Api) -> Option<Vec<artisan_api::SlashCommand>> {
    let mut listed = None;
    for path in ["/api/command", "/command"] {
        match api.get(path).await {
            Ok(value) => {
                listed = Some(value);
                break;
            }
            Err(failure) => {
                let error: &dyn std::error::Error = &failure;
                tracing::debug!(path, error, "OpenCode didn't list its commands");
            }
        }
    }
    let listed = listed?;
    let rows = listed.as_array().or_else(|| listed["data"].as_array())?;
    Some(
        rows.iter()
            .filter_map(|command| {
                Some(artisan_api::SlashCommand {
                    name: command["name"].as_str()?.to_owned(),
                    description: command["description"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    hint: None,
                })
            })
            .collect(),
    )
}

impl Api {
    fn new(base: String, password: String) -> Result<Self, ServerError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(ServerError::Client)?;
        Ok(Self {
            client,
            base,
            password,
        })
    }

    async fn get(&self, path: &str) -> Result<Value, ApiError> {
        let request = self
            .client
            .get(format!("{}{path}", self.base))
            .timeout(REQUEST_TIMEOUT);
        self.send(request, path).await
    }

    async fn delete(&self, path: &str) -> Result<Value, ApiError> {
        let request = self
            .client
            .delete(format!("{}{path}", self.base))
            .timeout(REQUEST_TIMEOUT);
        self.send(request, path).await
    }

    async fn post(&self, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
        let mut request = self
            .client
            .post(format!("{}{path}", self.base))
            .timeout(REQUEST_TIMEOUT);
        if let Some(body) = body {
            request = request.header("content-type", "application/json").body(
                serde_json::to_vec(body).map_err(|source| ApiError::Encode {
                    path: path.to_owned(),
                    source,
                })?,
            );
        }
        self.send(request, path).await
    }

    async fn send(&self, request: reqwest::RequestBuilder, path: &str) -> Result<Value, ApiError> {
        let response = request
            .basic_auth("opencode", Some(&self.password))
            .send()
            .await
            .map_err(|source| ApiError::Send {
                path: path.to_owned(),
                source,
            })?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|source| ApiError::Read {
            path: path.to_owned(),
            source,
        })?;
        if !status.is_success() {
            let text = String::from_utf8_lossy(&bytes);
            return Err(ApiError::Status {
                path: path.to_owned(),
                status,
                body: text.chars().take(500).collect(),
            });
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|source| ApiError::Json {
            path: path.to_owned(),
            source,
        })
    }
}

async fn subscribe(api: &Api) -> Result<mpsc::Receiver<String>, SubscribeError> {
    let response = api
        .client
        .get(format!("{}/api/event", api.base))
        .header("accept", "text/event-stream")
        .basic_auth("opencode", Some(&api.password))
        .send()
        .await
        .map_err(SubscribeError::Send)?;
    if !response.status().is_success() {
        return Err(SubscribeError::Refused {
            status: response.status(),
        });
    }
    let (sender, mut receiver) = mpsc::channel(256);
    tokio::spawn(tracing::Instrument::in_current_span(read_events(
        response, sender,
    )));
    let first = tokio::time::timeout(REQUEST_TIMEOUT, receiver.recv())
        .await
        .map_err(|_elapsed| SubscribeError::Silent)?
        .ok_or(SubscribeError::Closed)?;
    tracing::debug!(target: "engine_events", bytes = first.len(), "OpenCode's event stream opened");
    Ok(receiver)
}

async fn read_events(response: reqwest::Response, sender: mpsc::Sender<String>) {
    let mut stream = SseStream::with_decoder(SseDecoder::with_limit(MAX_EVENT_BYTES));
    stream.attach(response.bytes_stream());
    loop {
        let event = tokio::select! {
            event = stream.next() => event,
            () = sender.closed() => return,
        };
        match event {
            Some(Ok(SseEvent::Message(message))) => {
                if sender.send(message.data).await.is_err() {
                    return;
                }
            }
            Some(Ok(SseEvent::Retry(_))) => {}
            Some(Err(error)) => {
                tracing::warn!("OpenCode event stream failed: {error}");
                return;
            }
            None => return,
        }
    }
}
