mod cost;
mod decoder;
mod door;
mod mcp;
pub mod permissions;
mod resident;
mod side;
pub(crate) mod tools;
mod workflow;

pub(crate) use decoder::{ClaudeDecoder, DecodeError};
use door::{Awaiting, Door, Ending, Session};
use resident::{Claim, Opening, Tenancy};
pub use side::SideQueryError;

use crate::process::{self, EngineProcess, Exit, ReadError, SendError, StderrWritten};
use crate::{EngineEvent, Harness, Input, Outcome, RunIo, SideReply, Turn, UserInput};
use artisan_api::{EngineConfig, ItemId, Permissions, ThreadId};
use base64::Engine as _;
use futures::future::BoxFuture;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const INTERRUPT_GRACE: Duration = Duration::from_secs(5);
const EXIT_GRACE: Duration = Duration::from_secs(5);
const SETTLED_INPUT_GRACE: Duration = Duration::from_secs(30);
const SIDE_QUERY_LIMIT: Duration = Duration::from_secs(120);

pub(crate) trait InputGrace: Send + Sync + std::fmt::Debug {
    fn length(&self) -> Duration;
    fn countdown(&self) -> BoxFuture<'static, ()>;
}

#[derive(Debug)]
pub(crate) struct WallClock;

impl InputGrace for WallClock {
    fn length(&self) -> Duration {
        SETTLED_INPUT_GRACE
    }

    fn countdown(&self) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(SETTLED_INPUT_GRACE))
    }
}

fn retitle(turn: Turn, title: String) -> BoxFuture<'static, Result<(), crate::SetTitleError>> {
    let thread = turn.thread_id.clone();
    Box::pin(async move {
        set_title(&turn, &title).map_err(|source| crate::SetTitleError::Claude {
            thread,
            source: Box::new(source),
        })
    })
}

#[derive(Debug, Clone)]
pub struct ClaudeHarness {
    grace: std::sync::Arc<dyn InputGrace>,
}

impl ClaudeHarness {
    pub(crate) fn new(grace: std::sync::Arc<dyn InputGrace>) -> Self {
        Self { grace }
    }
}

impl Harness for ClaudeHarness {
    fn set_title(
        &self,
        turn: Turn,
        title: String,
    ) -> BoxFuture<'static, Result<(), crate::SetTitleError>> {
        retitle(turn, title)
    }

    fn compact(
        &self,
        turn: Turn,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<SideReply, crate::SideQueryError>> {
        let thread = turn.thread_id.clone();
        Box::pin(async move {
            side::compact(turn, cancel)
                .await
                .map_err(|source| crate::SideQueryError::Claude {
                    thread,
                    source: Box::new(source),
                })
        })
    }

    fn run(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
        Box::pin(run(
            turn,
            io,
            std::sync::Arc::clone(&self.grace),
            Opening::Prompt,
        ))
    }

    fn resume(&self, turn: Turn, io: RunIo) -> BoxFuture<'static, Outcome> {
        Box::pin(run(
            turn,
            io,
            std::sync::Arc::clone(&self.grace),
            Opening::Woken,
        ))
    }

    fn release(&self, thread: &ThreadId, lodging: crate::Lodging) {
        resident::release(thread, lodging);
    }

    fn lodges(&self, thread: &ThreadId, lodging: crate::Lodging) -> bool {
        resident::lodges(thread, lodging)
    }

    fn side_query(
        &self,
        turn: Turn,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<SideReply, crate::SideQueryError>> {
        let thread = turn.thread_id.clone();
        Box::pin(async move {
            side::side_query(turn, cancel)
                .await
                .map_err(|source| crate::SideQueryError::Claude {
                    thread,
                    source: Box::new(source),
                })
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SetTitleError {
    #[error("thread {thread} has no Claude session")]
    NoSession { thread: ThreadId },
    #[error("encode the title record of session {session}")]
    Encode {
        session: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("append the title to {}", path.display())]
    Append {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("read Claude output")]
    Read(#[source] ReadError),
    #[error("decode Claude output")]
    Decode(#[source] DecodeError),
}

#[derive(Debug, thiserror::Error)]
pub enum DeliverError {
    #[error("expand the command in message {item}")]
    Command {
        item: ItemId,
        #[source]
        source: crate::commands::MissingPrompt,
    },
    #[error("read image {} of message {item}", path.display())]
    Image {
        item: ItemId,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("send message {item}")]
    Send {
        item: ItemId,
        #[source]
        source: SendError,
    },
    #[error("interrupt the foreground tool for message {item}")]
    Interrupt {
        item: ItemId,
        #[source]
        source: SendError,
    },
}

fn set_title(turn: &Turn, title: &str) -> Result<(), SetTitleError> {
    let session = turn
        .session_id
        .as_deref()
        .ok_or_else(|| SetTitleError::NoSession {
            thread: turn.thread_id.clone(),
        })?;
    let path = transcript_path(turn, session);
    let mut record = serde_json::to_vec(&json!({
        "type": "ai-title", "aiTitle": title, "sessionId": session,
    }))
    .map_err(|source| SetTitleError::Encode {
        session: session.to_owned(),
        source,
    })?;
    record.push(b'\n');
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(&record))
        .map_err(|source| SetTitleError::Append { path, source })
}

fn apply_env(turn: &mut Turn) {
    let key = "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS";
    turn.launch.env.retain(|(existing, _)| existing != key);
    turn.launch
        .env
        .push((key.to_owned(), turn.launch.native_limit().to_string()));
    if let Some((key, value)) = context_window_env(&turn.config) {
        turn.launch.env.retain(|(existing, _)| existing != key);
        turn.launch.env.push((key.to_owned(), value));
    }
}

async fn run(
    turn: Turn,
    io: RunIo,
    grace: std::sync::Arc<dyn InputGrace>,
    opening: Opening,
) -> Outcome {
    run_claude_code(turn, io, grace, opening).await
}

enum Adoption {
    Held(Box<resident::Held>),
    Lost(Box<resident::Held>),
    Absent,
}

async fn adopt(turn: &Turn, io: &RunIo, opening: Opening) -> Adoption {
    let mut held = match resident::claim(&turn.thread_id).await {
        Claim::Held(held) => held,
        Claim::Lost(mut held) => {
            emit_heard(&mut held, io).await;
            return Adoption::Lost(held);
        }
        Claim::Absent => return Adoption::Absent,
    };
    let changes = held.tenancy.changes(turn);
    let kept = resident::outlasts(&changes, opening, resident::heard(&held.decoder));
    if !changes.is_empty() {
        tracing::info!(thread = %turn.thread_id, ?changes, kept, "the launch settings changed while Claude was parked");
    }
    if !kept {
        held.engine.note(&format!(
            "the thread's launch settings changed ({changes:?}); the parked session ends"
        ));
        held.engine.kill().await;
        let finished = held.decoder.finish();
        held.heard.extend(finished);
        emit_heard(&mut held, io).await;
        return Adoption::Absent;
    }
    emit_heard(&mut held, io).await;
    follow_settings(&mut held, turn).await;
    Adoption::Held(held)
}

async fn emit_heard(held: &mut resident::Held, io: &RunIo) {
    for event in std::mem::take(&mut held.heard) {
        io.emit(event).await;
    }
}

async fn follow_settings(held: &mut resident::Held, turn: &Turn) {
    for request in setting_requests(&held.tenancy.applied, &turn.config) {
        if let Err(failure) = held.engine.send(&request).await {
            let error: &dyn std::error::Error = &failure;
            tracing::warn!(thread = %turn.thread_id, error, "Claude did not take the changed settings");
            return;
        }
    }
    held.tenancy.applied = turn.config.clone();
}

fn permission_request(permissions: Permissions) -> Value {
    let mode = match permissions {
        Permissions::Auto => "auto",
        Permissions::Full => "bypassPermissions",
    };
    json!({
        "type": "control_request",
        "request_id": format!("artisan-mode-{mode}"),
        "request": { "subtype": "set_permission_mode", "mode": mode },
    })
}

fn setting_requests(applied: &EngineConfig, wanted: &EngineConfig) -> Vec<Value> {
    let permissions =
        (applied.permissions != wanted.permissions).then(|| permission_request(wanted.permissions));
    let model = (applied.model != wanted.model).then(|| {
        let mut request = json!({ "subtype": "set_model" });
        if let Some(model) = wanted.model.as_deref().filter(|model| !model.is_empty()) {
            request["model"] = json!(model);
        }
        json!({
            "type": "control_request",
            "request_id": "artisan-model",
            "request": request,
        })
    });
    let mut flags = serde_json::Map::new();
    if applied.effort != wanted.effort {
        let effort = wanted.effort.as_deref().filter(|effort| !effort.is_empty());
        flags.insert("effortLevel".to_owned(), json!(effort));
    }
    if applied.speed != wanted.speed {
        flags.insert("fastMode".to_owned(), json!(fast_mode(wanted)));
    }
    let flags = (!flags.is_empty()).then(|| {
        json!({
            "type": "control_request",
            "request_id": "artisan-settings",
            "request": { "subtype": "apply_flag_settings", "settings": flags },
        })
    });
    [permissions, model, flags].into_iter().flatten().collect()
}

fn fast_mode(config: &EngineConfig) -> Option<bool> {
    match config.speed.as_deref() {
        Some(crate::catalog::CLAUDE_FAST) => Some(true),
        Some(crate::catalog::STANDARD_SPEED) => Some(false),
        _ => None,
    }
}

fn recovery(turn: &Turn) -> UserInput {
    UserInput {
        id: turn.input.id.clone(),
        text: resident::RECOVERY_PROMPT.to_owned(),
        images: Vec::new(),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one run: adopt or spawn, deliver, drive, then park or reap"
)]
async fn run_claude_code(
    mut turn: Turn,
    mut io: RunIo,
    grace: std::sync::Arc<dyn InputGrace>,
    opening: Opening,
) -> Outcome {
    apply_env(&mut turn);
    let mut session = turn.session_id.clone();
    let mut next: VecDeque<(UserInput, bool)> = match opening {
        Opening::Prompt => VecDeque::from([(turn.input.clone(), false)]),
        Opening::Woken => VecDeque::new(),
    };
    let (mut adopted, mut decoder) = match (adopt(&turn, &io, opening).await, opening) {
        (Adoption::Held(held), _) => (Some(held), ClaudeDecoder::default()),
        (Adoption::Lost(held), _) => {
            tracing::warn!(thread = %turn.thread_id, "the parked Claude session ended on its own; resuming it in a new process");
            session = held.decoder.session().map(str::to_owned).or(session);
            if opening == Opening::Woken {
                next.push_back((recovery(&turn), false));
            }
            (None, held.decoder.succeeded())
        }
        (Adoption::Absent, Opening::Prompt) => {
            let decoder = match session.as_deref() {
                Some(id) => ClaudeDecoder::resume(&transcript_path(&turn, id), id).await,
                None => ClaudeDecoder::default(),
            };
            (None, decoder)
        }
        (Adoption::Absent, Opening::Woken) => {
            tracing::info!(thread = %turn.thread_id, "no parked Claude session waits for this run");
            return Outcome::Done;
        }
    };
    let needs_title = session.is_none() && adopted.is_none() && turn.launch.session_title.is_none();
    let mut inbox_open = true;
    let mut outcome = None;

    while (!next.is_empty() || adopted.is_some()) && !io.cancel.is_cancelled() {
        let took_over = adopted.is_some();
        let (mut engine, mut tenancy) = if let Some(held) = adopted.take() {
            decoder = held.decoder;
            (held.engine, held.tenancy)
        } else {
            let args = launch_args(&turn.config, session.as_deref(), &turn.launch.readable);
            match process::spawn(&turn, &args).await {
                Ok(engine) => (engine, Tenancy::of(&turn)),
                Err(failure) => {
                    let error: &dyn std::error::Error = &failure;
                    tracing::error!(thread = %turn.thread_id, error, "Claude could not start");
                    return Outcome::failed(format!(
                        "Claude could not start: {}",
                        diagnostics::chain(&failure)
                    ));
                }
            }
        };
        let mut delivered = 0;
        while let Some((input, steer)) = next.pop_front() {
            if let Err(failure) = deliver(&mut engine, &mut decoder, &io, &input, steer).await {
                let error: &dyn std::error::Error = &failure;
                tracing::error!(thread = %turn.thread_id, item = %input.id, error, "Claude did not take a message");
                return Outcome::failed(format!(
                    "Claude did not take the message: {}",
                    diagnostics::chain(&failure)
                ));
            }
            delivered += 1;
        }
        if needs_title && session.is_none() && delivered > 0 {
            request_title(&mut engine, &mut decoder, &turn.input.text).await;
        }

        let finished = drive(
            &turn.thread_id,
            &mut engine,
            &mut decoder,
            &mut io,
            &mut next,
            &mut inbox_open,
            &mut tenancy.applied,
        )
        .await;
        let finished = match finished {
            Ok(finished) => finished,
            Err(failure) => {
                {
                    let error: &dyn std::error::Error = &failure;
                    tracing::warn!(thread = %turn.thread_id, session = ?decoder.session(), error, "Claude protocol exchange failed");
                }
                engine.kill().await;
                emit_finished(&mut decoder, &io).await;
                return Outcome::failed(format!(
                    "Claude protocol exchange failed: {}",
                    diagnostics::chain(&failure)
                ));
            }
        };
        if let Some(id) = decoder.session() {
            session = Some(id.to_owned());
        }
        let cancelling = match finished {
            Finished::Parked => {
                assert!(
                    next.is_empty(),
                    "invariant: thread {} parks Claude only with every message delivered",
                    turn.thread_id
                );
                let parked = decoder
                    .take_outcome()
                    .expect("invariant: Claude parks only after the turn's result");
                decoder.start_next_run();
                let titled = decoder.titled();
                let lodging = crate::Lodging::next();
                io.emit(EngineEvent::Parked {
                    live: decoder.live_keys(),
                    lodging,
                })
                .await;
                resident::park(
                    turn.thread_id.clone(),
                    lodging,
                    resident::Held {
                        engine,
                        decoder,
                        tenancy,
                        heard: Vec::new(),
                    },
                    std::sync::Arc::clone(&grace),
                    &io.residency,
                );
                return titled_outcome(&turn, needs_title, titled, session.as_deref(), &io, parked)
                    .await;
            }
            Finished::Ended { cancelled } => cancelled,
        };
        let (exit, cancelled) = reap(&mut engine, &io.cancel, cancelling).await;
        emit_finished(&mut decoder, &io).await;
        if cancelled {
            return Outcome::cancelled();
        }
        if let Some(result) = decoder.take_outcome() {
            outcome = Some(result);
        } else if took_over && opening == Opening::Woken {
            tracing::warn!(thread = %turn.thread_id, exit = %diagnostics::chain(&exit), "Claude exited as a run took it over; resuming it in a new process");
            decoder = decoder.succeeded();
            next.push_front((recovery(&turn), false));
            continue;
        } else {
            let stderr = engine.stderr();
            let failure = exited_without_result(&exit, &stderr);
            tracing::warn!(thread = %turn.thread_id, session = ?decoder.session(), exit = %diagnostics::chain(&exit), stderr_bytes = stderr.bytes(), "Claude exited without a result");
            return failure;
        }
        if outcome
            .as_ref()
            .is_some_and(|outcome: &Outcome| *outcome != Outcome::Done)
        {
            break;
        }
    }

    if io.cancel.is_cancelled() {
        return Outcome::cancelled();
    }
    let outcome = outcome.unwrap_or_else(|| Outcome::failed("Claude produced no result"));
    titled_outcome(
        &turn,
        needs_title,
        decoder.titled(),
        session.as_deref(),
        &io,
        outcome,
    )
    .await
}

async fn titled_outcome(
    turn: &Turn,
    needs_title: bool,
    titled: bool,
    session: Option<&str>,
    io: &RunIo,
    outcome: Outcome,
) -> Outcome {
    if needs_title
        && !titled
        && let Some(title) = session.and_then(|id| transcript_title(turn, id))
    {
        io.emit(EngineEvent::Title { title }).await;
    }
    outcome
}

async fn emit_finished(decoder: &mut ClaudeDecoder, io: &RunIo) {
    for event in decoder.finish() {
        io.emit(event).await;
    }
}

fn exited_without_result(exit: &Exit, stderr: &StderrWritten) -> Outcome {
    Outcome::failed(format!(
        "Claude {} before finishing; {stderr}",
        diagnostics::chain(exit)
    ))
}

enum Finished {
    Ended { cancelled: bool },
    Parked,
}

async fn reap(
    engine: &mut EngineProcess,
    cancel: &CancellationToken,
    cancelling: bool,
) -> (Exit, bool) {
    let cancelled = tokio::select! {
        exit = engine.wait() => return (exit, cancelling),
        () = cancel.cancelled() => true,
        () = tokio::time::sleep(EXIT_GRACE) => cancelling,
    };
    engine.note("the output closed but the process lives on: killing it");
    engine.kill().await;
    (Exit::Killed, cancelled)
}

fn session_of(decoder: &ClaudeDecoder) -> Session {
    Session {
        in_turn: decoder.in_turn(),
        background: decoder.background_running(),
        awaiting: if decoder.steering() {
            Awaiting::Steer
        } else if decoder.titling() {
            Awaiting::Title
        } else {
            Awaiting::Nothing
        },
    }
}

fn step_door(
    engine: &mut EngineProcess,
    decoder: &mut ClaudeDecoder,
    door: &mut Door,
    cancelling: bool,
) {
    let session = session_of(decoder);
    let ending = decoder.take_result_seen().then_some(if cancelling {
        Ending::Cancelled
    } else {
        Ending::Replied
    });
    let next = ending.map_or_else(
        || door.after_frame(session),
        |ending| door.after_result(session, ending),
    );
    let why = ending.map_or(Moved::Frame, Moved::Result);
    move_door(engine, decoder, door, next, why);
}

async fn drive(
    thread: &ThreadId,
    engine: &mut EngineProcess,
    decoder: &mut ClaudeDecoder,
    io: &mut RunIo,
    next: &mut VecDeque<(UserInput, bool)>,
    inbox_open: &mut bool,
    applied: &mut EngineConfig,
) -> Result<Finished, ExchangeError> {
    let mut cancelling = false;
    let interrupted = tokio::time::sleep(Duration::from_secs(u64::from(u32::MAX)));
    tokio::pin!(interrupted);
    let mut door = Door::Open;
    step_door(engine, decoder, &mut door, cancelling);
    loop {
        if door == Door::Parked {
            return Ok(Finished::Parked);
        }
        tokio::select! {
            line = engine.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(error) => {
                        return Err(ExchangeError::Read(error));
                    }
                };
                for event in decoder.feed(&line).map_err(ExchangeError::Decode)? {
                    io.emit(event).await;
                }
                for reply in decoder.take_replies() {
                    if let Err(error) = engine.send(&reply).await {
                        tracing::warn!(%thread, session = ?decoder.session(), "answering Claude: {error:#}");
                    }
                }
                step_door(engine, decoder, &mut door, cancelling);
            }
            input = io.inbox.recv(), if *inbox_open && !cancelling => match input {
                Some(Input::Steer(steer)) => {
                    let delivered = door.takes_input()
                        && deliver(engine, decoder, io, &steer, true).await.is_ok();
                    if !delivered {
                        next.push_back((steer, true));
                    }
                }
                Some(Input::InterruptSteer(steer)) => {
                    let delivered = door.takes_input()
                        && interrupt_and_deliver(engine, decoder, io, &steer).await.is_ok();
                    if !delivered {
                        next.push_back((steer, true));
                    }
                }
                Some(Input::Answer { key, answer }) => {
                    for event in decoder.answer(&key, &answer) {
                        io.emit(event).await;
                    }
                    for reply in decoder.take_replies() {
                        if let Err(error) = engine.send(&reply).await {
                            tracing::warn!(%thread, session = ?decoder.session(), key, "answering Claude: {error:#}");
                        }
                    }
                }
                Some(Input::ClearGoal) => {}
                Some(Input::SetPermissions(permissions)) => {
                    match engine.send(&permission_request(permissions)).await {
                        Ok(()) => applied.permissions = permissions,
                        Err(error) => {
                            tracing::warn!(%thread, session = ?decoder.session(), ?permissions, "switching Claude's permission mode: {error:#}");
                        }
                    }
                }
                None => *inbox_open = false,
            },
            () = io.cancel.cancelled(), if !cancelling => {
                engine.note("the run was cancelled: interrupting");
                cancelling = true;
                let interrupt = json!({
                    "type": "control_request",
                    "request_id": "artisan-interrupt",
                    "request": { "subtype": "interrupt" },
                });
                if engine.send(&interrupt).await.is_err() {
                    engine.kill().await;
                }
                interrupted.as_mut().reset(tokio::time::Instant::now() + INTERRUPT_GRACE);
            }
            () = &mut interrupted, if cancelling => {
                tracing::warn!(%thread, session = ?decoder.session(), "Claude did not stop after an interrupt; killing it");
                engine.kill().await;
                interrupted.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(3600));
            }
        }
    }
    Ok(Finished::Ended {
        cancelled: cancelling,
    })
}

async fn counted_down(settle: &mut Option<BoxFuture<'static, ()>>) {
    match settle {
        Some(countdown) => countdown.await,
        None => std::future::pending().await,
    }
}

#[derive(Clone, Copy)]
enum Moved {
    Frame,
    Result(Ending),
}

fn move_door(
    engine: &mut EngineProcess,
    decoder: &ClaudeDecoder,
    door: &mut Door,
    next: Door,
    why: Moved,
) {
    let from = std::mem::replace(door, next);
    if from == next {
        return;
    }
    let jobs = decoder.background_summary();
    match (next, why) {
        (Door::Closed, Moved::Result(ending)) => engine.close_stdin(&format!(
            "result (cancelling: {}; {jobs})",
            ending == Ending::Cancelled
        )),
        (Door::Closed, Moved::Frame) => {
            engine.close_stdin("what held input open after the result was answered");
        }
        (Door::Parked, _) => {
            engine.note(&format!(
                "result; the turn ends and the session parks for background work ({jobs})"
            ));
        }
        (Door::HeldForReply, Moved::Result(_)) => {
            engine.note("result; input stays open: a steer or title request is on its way");
        }
        (Door::Open | Door::HeldForReply, _) => {}
    }
}

async fn deliver(
    engine: &mut EngineProcess,
    decoder: &mut ClaudeDecoder,
    io: &RunIo,
    input: &UserInput,
    _steer: bool,
) -> Result<(), DeliverError> {
    let line = user_line(input).await?;
    send_user_line(engine, decoder, io, input, line).await
}

async fn interrupt_and_deliver(
    engine: &mut EngineProcess,
    decoder: &mut ClaudeDecoder,
    io: &RunIo,
    input: &UserInput,
) -> Result<(), DeliverError> {
    let line = user_line(input).await?;
    if let Some(request) = decoder.tool_interrupt() {
        engine.note("a steer interrupts the foreground tool");
        engine
            .send(&request)
            .await
            .map_err(|source| DeliverError::Interrupt {
                item: input.id.clone(),
                source,
            })?;
        decoder.interrupt_sent();
    }
    send_user_line(engine, decoder, io, input, line).await
}

async fn send_user_line(
    engine: &mut EngineProcess,
    decoder: &mut ClaudeDecoder,
    io: &RunIo,
    input: &UserInput,
    line: Value,
) -> Result<(), DeliverError> {
    engine
        .send(&line)
        .await
        .map_err(|source| DeliverError::Send {
            item: input.id.clone(),
            source,
        })?;
    decoder.expect_replay(Some(input.id.clone()), &line);
    if crate::commands::compact_argument(&input.text).is_some()
        && let Some(event) = decoder.start_compaction()
    {
        io.emit(event).await;
    }
    Ok(())
}

async fn request_title(engine: &mut EngineProcess, decoder: &mut ClaudeDecoder, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let request = decoder.title_request(text);
    if let Err(failure) = engine.send(&request).await {
        let error: &dyn std::error::Error = &failure;
        tracing::debug!(error, "Claude did not take the title request");
        decoder.finish_title();
    }
}

async fn user_line(input: &UserInput) -> Result<Value, DeliverError> {
    let mut content = Vec::new();
    let native_text = crate::normalize_command(artisan_api::EngineId::Claude, &input.text)
        .map_err(|source| DeliverError::Command {
            item: input.id.clone(),
            source,
        })?
        .unwrap_or_else(|| input.text.clone());
    if !native_text.is_empty() {
        let mut block = json!({ "type": "text" });
        block["text"] = Value::String(native_text);
        content.push(block);
    }
    for path in &input.images {
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|source| DeliverError::Image {
                item: input.id.clone(),
                path: path.clone(),
                source,
            })?;
        let mut block = json!({
            "type": "image",
            "source": { "type": "base64", "media_type": "image/webp" },
        });
        block["source"]["data"] =
            Value::String(base64::engine::general_purpose::STANDARD.encode(bytes));
        content.push(block);
    }
    let mut line = json!({
        "type": "user",
        "message": { "role": "user" },
        "parent_tool_use_id": null,
        "session_id": "",
    });
    line["message"]["content"] = Value::Array(content);
    Ok(line)
}

fn launch_args(config: &EngineConfig, session: Option<&str>, readable: &[PathBuf]) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--forward-subagent-text",
        "--replay-user-messages",
        "--permission-prompt-tool",
        "stdio",
        "--thinking-display",
        "summarized",
    ]
    .map(str::to_owned)
    .into();
    match config.permissions {
        Permissions::Auto => args.extend(
            [
                "--permission-mode",
                "auto",
                "--allow-dangerously-skip-permissions",
            ]
            .map(str::to_owned),
        ),
        Permissions::Full => args.push("--dangerously-skip-permissions".to_owned()),
    }
    if let Some(effort) = config.effort.as_deref().filter(|effort| !effort.is_empty()) {
        args.extend(["--effort".to_owned(), effort.to_owned()]);
    }
    if let Some(model) = config.model.as_deref().filter(|model| !model.is_empty()) {
        args.extend(["--model".to_owned(), model.to_owned()]);
    }
    let mut settings = serde_json::Map::new();
    if let Some(fast) = fast_mode(config) {
        settings.insert("fastMode".into(), json!(fast));
    }
    if !settings.is_empty() {
        args.extend(["--settings".to_owned(), Value::Object(settings).to_string()]);
    }
    for dir in readable {
        args.extend(["--add-dir".to_owned(), dir.to_string_lossy().into_owned()]);
    }
    if let Some(session) = session {
        args.extend(["--resume".to_owned(), session.to_owned()]);
    }
    args
}

fn transcript_title(turn: &Turn, session: &str) -> Option<String> {
    title_from_transcript(&transcript_path(turn, session))
}

fn transcript_path(turn: &Turn, session: &str) -> PathBuf {
    config_dir(turn)
        .join("projects")
        .join(side::project_dir(turn))
        .join(format!("{session}.jsonl"))
}

fn config_dir(turn: &Turn) -> PathBuf {
    turn.launch
        .env
        .iter()
        .find(|(key, _)| key == "CLAUDE_CONFIG_DIR")
        .map_or_else(|| turn.home.join(".claude"), |(_, value)| value.into())
}

fn title_from_transcript(path: &Path) -> Option<String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "the Claude transcript can't be read for its title");
            return None;
        }
    };
    text.lines()
        .rev()
        .filter(|line| line.contains("\"ai-title\""))
        .find_map(|line| match serde_json::from_str::<Value>(line) {
            Ok(record) => {
                let title = record.get("aiTitle")?.as_str()?.trim();
                (!title.is_empty()).then(|| title.to_owned())
            }
            Err(error) => {
                tracing::debug!(path = %path.display(), %error, "skipped a transcript title line that isn't JSON");
                None
            }
        })
}

fn context_window_env(config: &EngineConfig) -> Option<(&'static str, String)> {
    config
        .compaction_window_override()
        .or_else(|| {
            config
                .context_window_override()
                .filter(|tokens| *tokens == 500_000)
        })
        .map(|tokens| ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", tokens.to_string()))
}

#[cfg(test)]
#[path = "../tests/claude/scenario.rs"]
mod scenario;

#[cfg(test)]
#[path = "../tests/claude/cancellation.rs"]
mod cancellation_tests;

#[cfg(test)]
#[path = "../tests/claude/background.rs"]
mod background_tests;

#[cfg(test)]
#[path = "../tests/claude/door.rs"]
mod door_tests;

#[cfg(test)]
#[path = "../tests/claude/reply.rs"]
mod reply_tests;

#[cfg(test)]
#[path = "../tests/claude/resident.rs"]
mod resident_tests;

#[cfg(test)]
#[path = "../tests/claude/takeover.rs"]
mod takeover_tests;

#[cfg(test)]
#[path = "../tests/claude/tools.rs"]
mod tools_tests;

#[cfg(test)]
#[path = "../tests/claude/unit.rs"]
mod tests;
