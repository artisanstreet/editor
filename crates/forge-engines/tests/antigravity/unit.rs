use super::decoder::{Answered, Decoder, Formed, Permitted};
use super::protocol::{Frame, Opened, Prompted};
use crate::EngineEvent;
use artisan_api::{Answer, Decision, Permissions, QuestionAnswer};
use serde_json::Value;
use std::collections::HashSet;
use std::time::{Duration, Instant};

#[derive(Debug)]
#[expect(dead_code, reason = "read through the Debug snapshot")]
enum Step {
    Event(Box<EngineEvent>),
    Reply(Value),
    AutoReply(Value),
    ProtocolError(String),
}

fn recorded_answer(later: &[Value], rpc: &Value, request: &Value) -> Option<Answer> {
    let reply = later
        .iter()
        .find_map(|line| line.get("client").filter(|client| client["id"] == *rpc))?;
    let outcome = &reply["result"]["outcome"];
    let question = request["toolCall"]["toolCallId"]
        .as_str()
        .is_some_and(|id| id.starts_with("interaction_"));
    let chosen = (outcome["outcome"] == "selected")
        .then(|| outcome["optionId"].as_str())
        .flatten();
    if question {
        return Some(Answer::Question {
            answers: vec![chosen.map(|id| QuestionAnswer::Choices {
                ids: vec![id.to_owned()].into(),
            })],
        });
    }
    let Some(chosen) = chosen else {
        return Some(Answer::Approval {
            decision: Decision::Cancelled,
        });
    };
    let kind = request["options"]
        .as_array()?
        .iter()
        .find(|option| option["optionId"] == chosen)?["kind"]
        .as_str()?;
    let decision = match kind {
        "allow_once" => Decision::AllowOnce,
        "allow_always" => Decision::AllowAlways,
        "reject_always" => Decision::DenyAlways,
        _ => Decision::DenyOnce,
    };
    Some(Answer::Approval { decision })
}

fn recorded_form(later: &[Value], rpc: &Value, request: &Value) -> Option<Answer> {
    let reply = later
        .iter()
        .find_map(|line| line.get("client").filter(|client| client["id"] == *rpc))?;
    let result = &reply["result"];
    let properties = request["requestedSchema"]["properties"].as_object()?;
    let asked = properties.keys().filter(|key| {
        key.strip_suffix("_other")
            .is_none_or(|base| !properties.contains_key(base))
    });
    let answers = asked
        .map(|key| {
            if result["action"] != "accept" {
                return None;
            }
            match &result["content"][key] {
                Value::String(id) => Some(QuestionAnswer::Choices {
                    ids: vec![id.clone()].into(),
                }),
                Value::Array(ids) => Some(QuestionAnswer::Choices {
                    ids: ids
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                        .into(),
                }),
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
            }
        })
        .collect();
    Some(Answer::Question { answers })
}

#[derive(Default)]
struct Sent {
    prompts: HashSet<Value>,
    open_prompts: HashSet<Value>,
    opens: HashSet<Value>,
}

impl Sent {
    fn superseded(&self) -> bool {
        !self.open_prompts.is_empty()
    }

    fn track(&mut self, client: &Value, decoder: &mut Decoder, now: Instant) {
        match client["method"].as_str() {
            Some("session/prompt") => {
                decoder.prompted(false, now);
                self.prompts.insert(client["id"].clone());
                self.open_prompts.insert(client["id"].clone());
            }
            Some("session/new" | "session/resume" | "session/set_config_option") => {
                self.opens.insert(client["id"].clone());
            }
            _ => {}
        }
    }
}

fn answered(
    decoder: &mut Decoder,
    key: &str,
    asked: Vec<EngineEvent>,
    answer: Option<Answer>,
    steps: &mut Vec<Step>,
) {
    steps.extend(asked.into_iter().map(|event| Step::Event(Box::new(event))));
    if let Some(answer) = answer
        && let Answered::Reply { result, events, .. } = decoder.answer(key, &answer, Instant::now())
    {
        steps.push(Step::Reply(result));
        steps.extend(events.into_iter().map(|event| Step::Event(Box::new(event))));
    }
}

fn replay(case: &str, permissions: Permissions) -> Vec<Step> {
    let transcript = crate::transcript_tests::read("antigravity", case);
    let lines: Vec<&str> = transcript
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let parsed: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or(Value::Null))
        .collect();
    let mut decoder = Decoder::default();
    let mut sent = Sent::default();
    let mut steps = Vec::new();
    for (index, (line, value)) in lines.iter().zip(&parsed).enumerate() {
        let now = Instant::now();
        if let Some(client) = value.get("client") {
            sent.track(client, &mut decoder, now);
            continue;
        }
        let frame = match Frame::parse(line) {
            Ok(frame) => frame,
            Err(error) => {
                steps.push(Step::ProtocolError(diagnostics::chain(&error)));
                continue;
            }
        };
        let mut events = Vec::new();
        match frame {
            Frame::Update { update } => events.extend(decoder.update(*update, now)),
            Frame::Response {
                id,
                result: Ok(result),
            } if sent.prompts.contains(&Value::from(id)) => {
                sent.open_prompts.remove(&Value::from(id));
                match serde_json::from_value::<Prompted>(result) {
                    Ok(prompted) => events.extend(decoder.ended(&prompted, sent.superseded(), now)),
                    Err(error) => steps.push(Step::ProtocolError(error.to_string())),
                }
            }
            Frame::Response {
                id,
                result: Ok(result),
            } if sent.opens.contains(&Value::from(id)) => {
                if let Ok(opened) = serde_json::from_value::<Opened>(result) {
                    decoder.configured(&opened.config_options, &mut events);
                }
            }
            Frame::Permission { id, request } => {
                let key = request.tool_call.tool_call_id.clone();
                let raw = value["params"].clone();
                match decoder.permission(id.clone(), *request, permissions, now) {
                    Permitted::Ask(asked) => answered(
                        &mut decoder,
                        &key,
                        asked,
                        recorded_answer(&parsed[index + 1..], &id, &raw),
                        &mut steps,
                    ),
                    Permitted::Reply {
                        result,
                        events: announced,
                        ..
                    } => {
                        events.extend(announced);
                        steps.push(Step::AutoReply(result));
                    }
                }
            }
            Frame::Form { id, request } => {
                let key = request.tool_call_id.clone().unwrap_or_default();
                let raw = value["params"].clone();
                match decoder.form(id.clone(), *request, now) {
                    Formed::Asked(asked) => answered(
                        &mut decoder,
                        &key,
                        asked,
                        recorded_form(&parsed[index + 1..], &id, &raw),
                        &mut steps,
                    ),
                    Formed::Refused {
                        result,
                        events: refused,
                        ..
                    } => {
                        events.extend(refused);
                        steps.push(Step::AutoReply(result));
                    }
                }
            }
            Frame::Response { .. } | Frame::Notice { .. } | Frame::Unsupported { .. } => {}
        }
        steps.extend(events.into_iter().map(|event| Step::Event(Box::new(event))));
    }
    steps.extend(
        decoder
            .finish()
            .into_iter()
            .map(|event| Step::Event(Box::new(event))),
    );
    merge_live(steps)
}

fn merge_live(steps: Vec<Step>) -> Vec<Step> {
    let mut merged: Vec<Step> = Vec::new();
    for step in steps {
        if let Step::Event(event) = &step
            && let Some(Step::Event(last)) = merged.last_mut()
            && crate::transcript_tests::merge_live(last.as_mut(), event.as_ref())
        {
            continue;
        }
        merged.push(step);
    }
    merged
}

#[test]
fn a_plain_reply_streams_into_one_final_message_with_its_usage() {
    insta::assert_debug_snapshot!(replay("plain", Permissions::Auto));
}

#[test]
fn reads_commands_and_new_files_become_typed_tool_rows() {
    insta::assert_debug_snapshot!(replay("tools", Permissions::Auto));
}

#[test]
fn a_command_waits_on_the_user_and_the_answer_goes_back_as_the_chosen_option() {
    insta::assert_debug_snapshot!(replay("approval", Permissions::Auto));
}

#[test]
fn full_access_approves_for_the_user_without_asking() {
    let steps = replay("approval", Permissions::Full);
    assert!(
        steps.iter().any(|step| matches!(step, Step::AutoReply(_))),
        "Full access left Antigravity's approval for the user: {steps:#?}"
    );
    assert!(
        !steps.iter().any(|step| matches!(
            step,
            Step::Event(event) if matches!(**event, EngineEvent::Item { status: artisan_api::Status::AwaitingUser, .. })
        )),
        "Full access showed an approval card: {steps:#?}"
    );
}

#[test]
fn a_form_question_is_asked_and_answered_with_the_chosen_choice() {
    insta::assert_debug_snapshot!(replay("question", Permissions::Full));
}

#[test]
fn a_steer_keeps_streaming_into_one_reply_instead_of_ending_the_turn() {
    insta::assert_debug_snapshot!(replay("steer", Permissions::Auto));
}

#[test]
fn a_cancelled_prompt_settles_the_partial_reply() {
    insta::assert_debug_snapshot!(replay("cancel", Permissions::Auto));
}

#[test]
fn a_resumed_session_answers_from_its_history() {
    insta::assert_debug_snapshot!(replay("resume", Permissions::Auto));
}

fn opened_on(case: &str) -> Opened {
    let transcript = crate::transcript_tests::read("antigravity", case);
    let frames: Vec<Value> = transcript
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("{case} transcript line {} is not JSON: {error}", index + 1)
            })
        })
        .collect();
    let request = frames
        .iter()
        .filter_map(|frame| frame.get("client"))
        .find(|client| client["method"] == "session/new")
        .map(|client| client["id"].clone())
        .expect("invariant: the transcript opens a session");
    let result = frames
        .iter()
        .find(|frame| frame.get("client").is_none() && frame["id"] == request)
        .map(|frame| frame["result"].clone())
        .expect("invariant: the transcript answers session/new");
    serde_json::from_value(result).expect("the session/new result parses")
}

fn listed(opened: &Opened) -> Result<crate::catalog::Listing, crate::catalog::ListModelsError> {
    crate::catalog::listed_antigravity(super::models(opened))
        .map(|listing| crate::catalog::finish(artisan_api::EngineId::Antigravity, listing))
}

fn current_model(opened: &mut Opened, id: &str) {
    opened
        .config_options
        .iter_mut()
        .find(|option| option.is(super::protocol::MODEL))
        .expect("invariant: the session offers models")
        .current_value = Some(id.to_owned());
}

#[test]
fn the_picker_hides_orchestrators_and_shows_fixed_efforts_as_the_only_effort() {
    let listing = listed(&opened_on("plain")).unwrap();
    let rows: Vec<(&str, &str, Vec<&str>, Option<&str>)> = listing
        .models
        .iter()
        .map(|model| {
            (
                model.id.as_str(),
                model.name.as_str(),
                model.efforts.iter().map(String::as_str).collect(),
                model.default_effort.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "gemini-4-neon",
                "Gemini 4 Neon",
                vec!["low", "medium", "high", "xhigh"],
                Some("high")
            ),
            (
                "gemini-4-argon",
                "Gemini 4 Argon",
                vec!["low", "medium", "high"],
                None
            ),
            (
                "gemini-4-hydrogen",
                "Gemini 4 Hydrogen",
                vec!["low", "medium", "high", "xhigh"],
                None
            ),
            (
                "gemini-3.8-flash",
                "Gemini 3.8 Flash",
                vec!["low", "medium", "high"],
                None
            ),
            (
                "claude-opus-5-5",
                "Claude Opus 5.5",
                vec!["low", "medium", "high"],
                None
            ),
            (
                "claude-sonnet-5-5",
                "Claude Sonnet 5.5",
                vec!["low", "medium", "high"],
                None
            ),
            (
                "gpt-oss-120b-medium",
                "GPT OSS 120B",
                vec!["medium"],
                Some("medium")
            ),
        ]
    );
    assert_eq!(listing.default.as_deref(), Some("gemini-4-neon"));
}

#[test]
fn orchestrator_aliases_are_hidden_without_losing_the_regular_carbon_model() {
    use super::protocol::ConfigChoice;

    let mut opened = opened_on("plain");
    let model = opened
        .config_options
        .iter_mut()
        .find(|option| option.is(super::protocol::MODEL))
        .unwrap();
    model.current_value = Some("gemini-carbon-agent".into());
    model.options = [
        ("gemini-4-carbon", Some("Gemini 4 Carbon")),
        ("gemini-carbon-agent", Some("Orchestrator (Carbon)")),
        ("gemini-next-agent", Some("orchestrator(Neon)")),
        ("gemini-4-orchestrator-hydrogen", None),
    ]
    .map(|(id, name)| ConfigChoice::Value {
        value: id.into(),
        name: name.map(str::to_owned),
        description: None,
    })
    .into();

    let listing = listed(&opened).unwrap();
    assert_eq!(listing.default, None);
    assert_eq!(listing.models.len(), 1);
    assert_eq!(listing.models[0].id, "gemini-4-carbon");
}

#[test]
fn a_hidden_orchestrator_as_the_current_model_is_never_the_default() {
    let mut opened = opened_on("plain");
    current_model(&mut opened, "gemini-pro-orchestrator-neon");
    let listing = listed(&opened).unwrap();
    assert_eq!(listing.default, None);
    assert!(
        listing
            .models
            .iter()
            .all(|model| !model.id.starts_with("gemini-pro-orchestrator-")),
        "{:?}",
        listing.models
    );
}

#[test]
fn a_session_offering_only_orchestrators_says_so_instead_of_listing_nothing() {
    let mut opened = opened_on("plain");
    let model = opened
        .config_options
        .iter_mut()
        .find(|option| option.is(super::protocol::MODEL))
        .expect("invariant: the session offers models");
    model.options.retain(|choice| {
        matches!(choice, super::protocol::ConfigChoice::Value { value, .. }
            if value.starts_with("gemini-pro-orchestrator-"))
    });
    assert!(matches!(
        listed(&opened),
        Err(crate::catalog::ListModelsError::AntigravityOnlyOrchestrators { hidden: 2 })
    ));
}

struct Replayed {
    dir: tempfile::TempDir,
    running: tokio::task::JoinHandle<crate::Outcome>,
    received: tokio::sync::mpsc::Receiver<EngineEvent>,
}

impl Replayed {
    fn prepare(case: &str, model: &str, effort: &str) -> (tempfile::TempDir, crate::Turn) {
        use crate::{Turn, UserInput};
        use artisan_api::{EngineConfig, EngineId, ThreadId};
        let dir = tempfile::tempdir().unwrap();
        let engine = dir
            .path()
            .join(format!("agy{}", std::env::consts::EXE_SUFFIX));
        test_support::executable::install(&crate::fake_engine::binary(), &engine);
        std::fs::copy(
            test_support::executable::package_dir()
                .join("transcripts/replay/antigravity")
                .join(format!("{case}.jsonl")),
            dir.path().join("transcript.jsonl"),
        )
        .unwrap();
        let turn = Turn {
            thread_id: ThreadId::new(),
            engine: EngineId::Antigravity,
            binary: engine,
            home: dir.path().join("home"),
            cwd: dir.path().to_owned(),
            config: EngineConfig {
                model: Some(model.to_owned()),
                effort: Some(effort.to_owned()),
                permissions: Permissions::Full,
                ..EngineConfig::new(EngineId::Antigravity)
            },
            session_id: None,
            input: UserInput {
                text: "Reply with the single word: pong".to_owned(),
                ..UserInput::default()
            },
            launch: crate::Launch::default(),
            trace_dir: None,
        };
        (dir, turn)
    }

    fn start(case: &str, model: &str, effort: &str, gates: &[&str]) -> (Self, Vec<std::fs::File>) {
        use crate::{Harness as _, RunIo};
        let (dir, turn) = Self::prepare(case, model, effort);
        let held = gates
            .iter()
            .map(|name| {
                let file = std::fs::File::create(dir.path().join(format!("{name}.gate"))).unwrap();
                file.lock().unwrap();
                file
            })
            .collect();
        let (_inputs, inbox) = tokio::sync::mpsc::channel(8);
        let (events, received) = tokio::sync::mpsc::channel(256);
        let running = tokio::spawn(super::AntigravityHarness.run(
            turn,
            RunIo {
                inbox,
                events,
                cancel: tokio_util::sync::CancellationToken::new(),
                residency: crate::Residency::channel().0,
            },
        ));
        (
            Self {
                dir,
                running,
                received,
            },
            held,
        )
    }

    async fn until(
        &mut self,
        what: &str,
        seen: impl Fn(&EngineEvent) -> bool + Send,
    ) -> Vec<EngineEvent> {
        let received = &mut self.received;
        test_support::wait::within(what, test_support::wait::LIVENESS, async move {
            let mut events = Vec::new();
            while let Some(event) = received.recv().await {
                let found = seen(&event);
                events.push(event);
                if found {
                    return events;
                }
            }
            panic!("the run ended before {what}: {events:#?}");
        })
        .await
    }

    async fn finish(self) -> (crate::Outcome, Vec<EngineEvent>) {
        let Self {
            dir,
            running,
            mut received,
        } = self;
        let drain = tokio::spawn(async move {
            let mut events = Vec::new();
            while let Some(event) = received.recv().await {
                events.push(event);
            }
            events
        });
        let outcome = test_support::wait::within(
            "the replayed turn ends",
            test_support::wait::LIVENESS,
            running,
        )
        .await
        .unwrap();
        let events = drain.await.unwrap();
        let log = std::fs::read_to_string(dir.path().join("replay.log"))
            .unwrap_or_else(|error| format!("no replay log: {error}"));
        assert_eq!(
            outcome.run_outcome().status(),
            artisan_api::RunStatus::Done,
            "{:?}\n{log}",
            outcome.error()
        );
        (outcome, events)
    }
}

async fn replayed_turn(case: &str, model: &str, effort: &str) {
    let (replayed, _gates) = Replayed::start(case, model, effort, &[]);
    replayed.finish().await;
}

fn waiting_status(event: &EngineEvent) -> Option<&str> {
    if let EngineEvent::Live {
        target: crate::harness::LiveKind::Status,
        text,
        ..
    } = event
    {
        Some(text)
    } else {
        None
    }
}

#[tokio::test]
async fn a_command_left_running_holds_the_run_until_the_woken_reply_is_the_answer() {
    use artisan_api::{ItemKind, Phase, Status};
    let (mut replayed, gates) =
        Replayed::start("background-wake", "gemini-3.8-flash", "low", &["job"]);
    let mut events = replayed
        .until("Antigravity waits on its background command", |event| {
            waiting_status(event).is_some_and(|text| !text.is_empty())
        })
        .await;
    assert!(
        !replayed.running.is_finished(),
        "the run ended while the command still ran"
    );
    for gate in gates {
        gate.unlock().unwrap();
    }
    let (_outcome, rest) = replayed.finish().await;
    events.extend(rest);
    let mut items: Vec<(String, Status, ItemKind)> = Vec::new();
    for event in &events {
        if let EngineEvent::Item {
            key, status, kind, ..
        } = event
        {
            items.retain(|(seen, ..)| seen != key);
            items.push((key.clone(), *status, kind.clone()));
        }
    }
    let messages: Vec<(String, Phase)> = items
        .iter()
        .filter_map(|(_, _, kind)| {
            if let ItemKind::AssistantMessage { text, phase } = kind {
                Some((text.inline().unwrap_or_default().to_owned(), *phase))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        messages,
        vec![
            (
                "I have launched the command in the background and will report back once it finishes."
                    .to_owned(),
                Phase::Commentary
            ),
            (
                "The background command has finished with output: BGDONE".to_owned(),
                Phase::Final
            ),
        ]
    );
    let command = items
        .iter()
        .find(|(key, ..)| key == "call_10289241707886692278")
        .expect("the command is a row");
    assert_eq!(command.1, Status::Done);
    assert_eq!(
        events.iter().filter_map(waiting_status).next_back(),
        Some(""),
        "the waiting status is cleared once the command finishes"
    );
}

#[tokio::test]
async fn a_turn_on_a_fixed_effort_model_never_sets_the_thought_level() {
    replayed_turn("fixed-effort", "gpt-oss-120b-medium", "low").await;
}

#[tokio::test]
async fn a_turn_on_an_adjustable_model_sets_the_model_then_the_thought_level() {
    replayed_turn("adjustable-effort", "gemini-3.8-flash", "low").await;
}

fn change(update: Value) -> super::protocol::Change {
    serde_json::from_value(update).expect("invariant: the test writes a valid session update")
}

fn command(id: &str, status: &str, daemon: bool) -> super::protocol::Change {
    change(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "status": status,
        "kind": "execute",
        "rawInput": { "CommandLine": "cargo test", "IsDaemon": daemon },
    }))
}

fn say(text: &str) -> super::protocol::Change {
    change(serde_json::json!({
        "sessionUpdate": "agent_message_chunk",
        "content": { "type": "text", "text": text },
    }))
}

fn step_ended() -> super::protocol::Change {
    change(serde_json::json!({ "sessionUpdate": "usage_update", "used": 1, "size": 2 }))
}

fn end_turn() -> Prompted {
    serde_json::from_value(serde_json::json!({ "stopReason": "end_turn" }))
        .expect("invariant: the test writes a valid prompt result")
}

fn schedule(id: &str, status: &str) -> super::protocol::Change {
    change(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "status": status,
        "kind": "other",
        "title": "Run schedule",
        "rawInput": { "DurationSeconds": 600, "Prompt": "Check the deploy." },
    }))
}

fn read(id: &str, status: &str) -> super::protocol::Change {
    change(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "status": status,
        "kind": "read",
        "rawInput": { "AbsolutePath": "/work/src/lib.rs" },
    }))
}

#[derive(Debug, PartialEq, Eq)]
enum Run {
    Live,
    Settled,
    Abandoned,
}

struct Turn {
    decoder: Decoder,
    start: Instant,
    now: Instant,
    probes: usize,
    events: Vec<EngineEvent>,
    spawned: Vec<super::brain::Spawned>,
}

impl Turn {
    fn prompt() -> Self {
        let start = Instant::now();
        let mut decoder = Decoder::default();
        let events = decoder.prompted(false, start);
        Self {
            decoder,
            start,
            now: start,
            probes: 0,
            events,
            spawned: Vec::new(),
        }
    }

    fn at(&mut self, secs: u64) -> Instant {
        let at = self.start + Duration::from_secs(secs);
        assert!(
            at >= self.now,
            "invariant: the scenario moves forward in time"
        );
        self.now = at;
        at
    }

    fn update(&mut self, secs: u64, change: super::protocol::Change) {
        assert_eq!(
            self.idle(secs, false),
            Run::Live,
            "the run ended before {secs}s"
        );
        let at = self.at(secs);
        self.events.extend(self.decoder.update(change, at));
    }

    fn steer(&mut self, secs: u64) {
        let at = self.at(secs);
        self.events.extend(self.decoder.prompted(false, at));
    }

    fn end_turn(&mut self, secs: u64) {
        let at = self.at(secs);
        self.events
            .extend(self.decoder.ended(&end_turn(), false, at));
    }

    fn idle(&mut self, secs: u64, queued: bool) -> Run {
        let until = self.start + Duration::from_secs(secs);
        loop {
            if self.decoder.wake() == super::wake::Wake::Quiet {
                return Run::Settled;
            }
            match self.decoder.due() {
                Some((at, due)) if at <= until => {
                    self.now = at;
                    match due {
                        super::wake::Due::Probe => {
                            self.probes += 1;
                            self.events.extend(self.decoder.probed(queued, at));
                        }
                        super::wake::Due::Survey => {
                            self.events.extend(self.decoder.surveyed(&self.spawned, at));
                        }
                        super::wake::Due::Lapse => self.events.extend(self.decoder.lapse(at)),
                        super::wake::Due::Abandon => return Run::Abandoned,
                    }
                }
                Some(_) | None => {
                    self.now = until;
                    return Run::Live;
                }
            }
        }
    }

    fn messages(&mut self) -> Vec<(String, artisan_api::Phase)> {
        self.events.extend(self.decoder.finish());
        let mut latest: Vec<(String, String, artisan_api::Phase)> = Vec::new();
        for event in &self.events {
            if let EngineEvent::Item {
                key,
                kind: artisan_api::ItemKind::AssistantMessage { text, phase },
                ..
            } = event
            {
                latest.retain(|(seen, ..)| seen != key);
                latest.push((
                    key.clone(),
                    text.inline().unwrap_or_default().to_owned(),
                    *phase,
                ));
            }
        }
        latest
            .into_iter()
            .map(|(_, text, phase)| (text, phase))
            .collect()
    }

    fn waiting(&self) -> Option<&str> {
        self.events.iter().filter_map(waiting_status).next_back()
    }

    fn agents(&self) -> Vec<(String, artisan_api::Status, Option<String>, Option<String>)> {
        let mut keys: Vec<String> = Vec::new();
        let mut latest: Vec<(String, artisan_api::Status, Option<String>, Option<String>)> =
            Vec::new();
        for event in &self.events {
            let EngineEvent::Item {
                key, status, kind, ..
            } = event
            else {
                continue;
            };
            let artisan_api::ItemKind::Agent {
                label,
                agent_id,
                result,
                ..
            } = kind
            else {
                assert!(
                    !key.starts_with("call_spawn"),
                    "subagent {key} turned into {kind:?}"
                );
                continue;
            };
            let row = (
                label.clone().expect("every subagent is named"),
                *status,
                agent_id.clone(),
                result
                    .as_ref()
                    .map(|text| text.inline().unwrap_or_default().to_owned()),
            );
            if let Some(index) = keys.iter().position(|seen| seen == key) {
                latest[index] = row;
            } else {
                keys.push(key.clone());
                latest.push(row);
            }
        }
        latest
    }
}

fn spawn(id: &str, role: &str) -> super::protocol::Change {
    change(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "name": "invoke_subagent",
        "status": "completed",
        "kind": "other",
        "title": "Run invoke_subagent",
        "rawInput": {
            "Prompt": format!("Do a thorough inventory for the {role}."),
            "Role": role,
            "TypeName": "research",
        },
    }))
}

fn spawned(
    conversation: &str,
    role: &str,
    life: super::brain::Life,
    activity: u64,
) -> super::brain::Spawned {
    super::brain::Spawned {
        conversation: conversation.to_owned(),
        role: role.to_owned(),
        type_name: "research".to_owned(),
        spawn_step: 15,
        life,
        activity,
    }
}

fn reported(text: &str) -> super::brain::Life {
    super::brain::Life::Reported {
        report: text.to_owned(),
    }
}

fn auditing() -> Turn {
    let mut turn = Turn::prompt();
    turn.update(1, spawn("call_spawn_core", "Core Repo Auditor"));
    turn.update(1, spawn("call_spawn_relay", "Relay Repo Auditor"));
    turn.update(2, say("still auditing core and relay in parallel."));
    turn.update(2, step_ended());
    turn.spawned = vec![
        spawned(
            "core-conv",
            "Core Repo Auditor",
            super::brain::Life::Working,
            10,
        ),
        spawned(
            "relay-conv",
            "Relay Repo Auditor",
            super::brain::Life::Working,
            10,
        ),
    ];
    turn.end_turn(3);
    turn
}

fn backgrounded_command() -> Turn {
    let mut turn = Turn::prompt();
    turn.update(1, command("build", "in_progress", false));
    turn.update(11, say("Building in the background."));
    turn.update(11, step_ended());
    turn.end_turn(11);
    turn
}

#[test]
fn a_wake_agy_queued_while_the_last_reply_closed_is_not_cut_off() {
    let mut turn = backgrounded_command();
    turn.update(40, command("build", "completed", false));
    turn.update(45, say("Tests passed; waiting for clippy."));
    turn.update(45, step_ended());
    assert_eq!(
        turn.idle(50, true),
        Run::Live,
        "the queued wake was cut off"
    );
    turn.update(50, say("Clippy is clean too."));
    turn.update(51, step_ended());
    assert_eq!(turn.idle(60, false), Run::Settled);
    assert_eq!(turn.now, turn.start + Duration::from_secs(54));
    assert_eq!(
        turn.messages().last(),
        Some(&("Clippy is clean too.".to_owned(), artisan_api::Phase::Final))
    );
}

#[test]
fn a_closed_reply_with_nothing_queued_settles_after_the_short_quiet() {
    let mut turn = backgrounded_command();
    turn.update(40, command("build", "completed", false));
    turn.update(45, say("The build passed."));
    turn.update(45, step_ended());
    assert_eq!(turn.idle(60, false), Run::Settled);
    assert_eq!(turn.now, turn.start + Duration::from_secs(48));
    assert_eq!(turn.probes, 1);
}

#[test]
fn eighteen_silent_seconds_inside_an_open_woken_reply_do_not_end_the_turn() {
    let mut turn = backgrounded_command();
    turn.update(40, command("build", "completed", false));
    turn.update(42, say("Reading the failure."));
    turn.update(42, read("look", "in_progress"));
    turn.update(43, read("look", "completed"));
    assert_eq!(
        turn.idle(61, false),
        Run::Live,
        "the open reply was cut off"
    );
    turn.update(61, say("Fixed the failing assertion."));
    turn.update(61, step_ended());
    assert_eq!(turn.idle(70, false), Run::Settled);
    assert_eq!(
        turn.messages().last(),
        Some(&(
            "Fixed the failing assertion.".to_owned(),
            artisan_api::Phase::Final
        ))
    );
}

#[test]
fn an_open_reply_that_never_closes_gives_up_after_two_minutes_of_silence() {
    let mut turn = backgrounded_command();
    turn.update(40, command("build", "completed", false));
    turn.update(42, say("Reading the failure."));
    assert_eq!(turn.idle(161, false), Run::Live);
    assert_eq!(turn.idle(163, false), Run::Settled);
}

#[test]
fn a_daemon_left_running_does_not_hold_the_turn() {
    let mut turn = Turn::prompt();
    turn.update(1, command("serve", "in_progress", true));
    turn.update(2, say("The dev server is up."));
    turn.update(2, step_ended());
    turn.end_turn(2);
    assert_eq!(turn.idle(2, false), Run::Settled);
    assert_eq!(turn.waiting(), None);
}

#[test]
fn a_command_left_running_holds_the_turn_until_it_finishes() {
    let mut turn = backgrounded_command();
    assert_eq!(turn.idle(20 * 60, false), Run::Live);
    assert_eq!(
        turn.waiting(),
        Some("Antigravity is waiting on a background job")
    );
    turn.update(20 * 60, command("build", "completed", false));
    assert_eq!(turn.waiting(), Some(""));
}

#[test]
fn a_command_that_goes_silent_for_thirty_minutes_releases_the_turn() {
    let mut turn = backgrounded_command();
    turn.update(10 * 60, command("build", "in_progress", false));
    assert_eq!(turn.idle(40 * 60 - 1, false), Run::Live);
    assert_eq!(turn.idle(40 * 60, false), Run::Settled);
}

#[test]
fn a_pending_schedule_holds_the_turn_past_every_silence_bound() {
    let mut turn = Turn::prompt();
    turn.update(1, schedule("timer", "in_progress"));
    turn.update(2, say("I'll check back in ten minutes."));
    turn.update(2, step_ended());
    turn.end_turn(2);
    assert_eq!(turn.idle(2 * 60 * 60, false), Run::Live);
    assert_eq!(
        turn.waiting(),
        Some("Antigravity is waiting on a background job")
    );
    turn.update(2 * 60 * 60, schedule("timer", "completed"));
    turn.update(2 * 60 * 60 + 1, say("The deploy finished."));
    turn.update(2 * 60 * 60 + 1, step_ended());
    assert_eq!(turn.idle(2 * 60 * 60 + 10, false), Run::Settled);
}

#[test]
fn a_prompt_silent_for_fifteen_minutes_is_abandoned() {
    let mut turn = Turn::prompt();
    turn.update(5, say("Thinking it over."));
    assert_eq!(turn.idle(15 * 60 + 4, false), Run::Live);
    assert_eq!(turn.idle(15 * 60 + 5, false), Run::Abandoned);
}

#[test]
fn a_prompt_waiting_on_a_running_tool_is_never_abandoned() {
    let mut turn = Turn::prompt();
    turn.update(5, read("big", "in_progress"));
    assert_eq!(turn.idle(60 * 60, false), Run::Live);
}

#[test]
fn a_hung_background_command_does_not_keep_a_later_silent_prompt_alive() {
    let mut turn = backgrounded_command();
    turn.steer(60);
    turn.update(65, say("Rebuilding the ocean shader."));
    assert_eq!(turn.idle(65 + 15 * 60 - 1, false), Run::Live);
    assert_eq!(turn.idle(65 + 15 * 60, false), Run::Abandoned);
}

struct Brain {
    dir: tempfile::TempDir,
}

const SESSION: &str = "9b843313-9bdf-4693-b379-66db2d082483";

impl Brain {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn generated(&self) -> std::path::PathBuf {
        self.dir
            .path()
            .join("antigravity-cli/brain")
            .join(SESSION)
            .join(".system_generated")
    }

    fn message(&self, id: &str, priority: &str) -> &Self {
        let inbox = self.generated().join("messages");
        std::fs::create_dir_all(inbox.join("undelivered")).unwrap();
        std::fs::write(
            inbox.join(format!("{id}.json")),
            serde_json::json!({
                "id": id,
                "recipient": SESSION,
                "sender": format!("{SESSION}/task-108"),
                "priority": priority,
                "timestamp": "2026-11-23T08:44:29.112931711Z",
                "content": "Task id finished with result:\nCommand exited with code 0.",
            })
            .to_string(),
        )
        .unwrap();
        self
    }

    fn read(&self, ids: &[&str]) -> &Self {
        let receipts: serde_json::Map<String, Value> = ids
            .iter()
            .map(|id| ((*id).to_owned(), Value::Bool(true)))
            .collect();
        std::fs::write(
            self.generated().join("messages/read.json"),
            Value::Object(receipts).to_string(),
        )
        .unwrap();
        self
    }

    fn transcript(&self, steps: &[(&str, &str)]) -> &Self {
        let logs = self.generated().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let mut lines = String::new();
        for (index, (kind, content)) in steps.iter().enumerate() {
            let step = serde_json::json!({
                "step_index": index.to_string(),
                "source": if *kind == "SYSTEM_MESSAGE" { "SYSTEM" } else { "MODEL" },
                "type": kind,
                "status": "DONE",
                "created_at": "2026-11-23T08:44:34Z",
                "content": content,
            });
            lines.push_str(&step.to_string());
            lines.push('\n');
        }
        std::fs::write(logs.join("transcript.jsonl"), lines).unwrap();
        self
    }

    async fn pending(&self) -> bool {
        super::brain::pending_wake(self.dir.path(), SESSION)
            .await
            .expect("the fixture is readable")
    }
}

const TASK_FINISHED: &str = "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-23T08:44:29Z sender=s/task-108 priority=MESSAGE_PRIORITY_HIGH content=Task finished";
const RESTARTED: &str = "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-23T08:52:55Z sender=system priority=MESSAGE_PRIORITY_LOW content=[Notice] All your subagents and background tasks have been stopped";

#[tokio::test]
async fn an_unread_task_message_is_a_queued_wake() {
    let brain = Brain::new();
    brain
        .message("a1b3a93f", "MESSAGE_PRIORITY_HIGH")
        .message("ca885867", "MESSAGE_PRIORITY_HIGH")
        .read(&["ca885867"]);
    assert!(brain.pending().await);
    brain.read(&["ca885867", "a1b3a93f"]);
    assert!(!brain.pending().await);
}

#[tokio::test]
async fn an_unread_low_priority_notice_does_not_wake_the_model() {
    let brain = Brain::new();
    brain.message("3e16a40d", "MESSAGE_PRIORITY_LOW");
    assert!(!brain.pending().await);
}

#[tokio::test]
async fn a_task_message_dequeued_without_a_reply_yet_is_a_queued_wake() {
    let brain = Brain::new();
    brain.transcript(&[
        (
            "PLANNER_RESPONSE",
            "Tests passed (12/12); waiting for clippy.",
        ),
        ("SYSTEM_MESSAGE", TASK_FINISHED),
    ]);
    assert!(brain.pending().await);
    brain.transcript(&[
        ("SYSTEM_MESSAGE", TASK_FINISHED),
        ("PLANNER_RESPONSE", "Clippy is clean."),
    ]);
    assert!(!brain.pending().await);
    brain.transcript(&[("PLANNER_RESPONSE", "Done."), ("SYSTEM_MESSAGE", RESTARTED)]);
    assert!(!brain.pending().await);
}

#[tokio::test]
async fn a_session_agy_never_recorded_has_nothing_queued() {
    assert!(!Brain::new().pending().await);
}

#[test]
fn a_compact_prompt_emits_running_compaction_and_settles_before_output() {
    let start = Instant::now();
    let mut decoder = Decoder::default();
    let started = decoder.prompted(true, start);
    assert!(matches!(
        started.as_slice(),
        [EngineEvent::Item {
            key,
            status: artisan_api::Status::Running,
            kind: artisan_api::ItemKind::Compaction { .. },
            ..
        }] if key == "compaction:1"
    ));
    let events = decoder.update(
        super::protocol::Change::AgentThoughtChunk {
            content: super::protocol::Block::Text {
                text: "Checking theme tokens".to_owned(),
            },
        },
        start + Duration::from_secs(15),
    );
    assert!(matches!(
        events.first(),
        Some(EngineEvent::Item {
            key,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::Compaction { .. },
            ..
        }) if key == "compaction:1"
    ));
}

#[test]
fn a_turn_that_ends_while_its_subagents_work_waits_for_their_reports() {
    use artisan_api::Status;
    let mut turn = auditing();
    assert_eq!(
        turn.idle(10 * 60, false),
        Run::Live,
        "the subagents were cut off"
    );
    assert_eq!(
        turn.waiting(),
        Some("Antigravity is waiting on a background job")
    );
    assert_eq!(
        turn.agents(),
        vec![
            (
                "Core Repo Auditor".to_owned(),
                Status::Running,
                Some("core-conv".to_owned()),
                None
            ),
            (
                "Relay Repo Auditor".to_owned(),
                Status::Running,
                Some("relay-conv".to_owned()),
                None
            ),
        ]
    );
    turn.spawned[0].life = reported("core: auth lives in Workers");
    assert_eq!(
        turn.idle(11 * 60, false),
        Run::Live,
        "one report released the turn"
    );
    turn.spawned[1].life = reported("relay: no datagram transport yet");
    assert_eq!(
        turn.idle(12 * 60, true),
        Run::Live,
        "the woken reply was cut off"
    );
    turn.update(12 * 60, step_ended());
    turn.update(
        12 * 60,
        say("Inventory: relay has no datagram transport yet."),
    );
    turn.update(12 * 60 + 1, step_ended());
    assert_eq!(turn.idle(12 * 60 + 10, false), Run::Settled);
    assert_eq!(
        turn.agents(),
        vec![
            (
                "Core Repo Auditor".to_owned(),
                Status::Done,
                Some("core-conv".to_owned()),
                Some("core: auth lives in Workers".to_owned())
            ),
            (
                "Relay Repo Auditor".to_owned(),
                Status::Done,
                Some("relay-conv".to_owned()),
                Some("relay: no datagram transport yet".to_owned())
            ),
        ]
    );
    assert_eq!(
        turn.messages().last(),
        Some(&(
            "Inventory: relay has no datagram transport yet.".to_owned(),
            artisan_api::Phase::Final
        ))
    );
}

#[test]
fn subagents_that_keep_working_keep_the_turn_past_thirty_minutes() {
    let mut turn = auditing();
    for minute in 1..=50 {
        turn.spawned[0].activity += 1;
        assert_eq!(
            turn.idle(minute * 60, false),
            Run::Live,
            "released at {minute} min"
        );
    }
}

#[test]
fn subagents_silent_for_thirty_minutes_release_the_turn_as_cancelled() {
    let mut turn = auditing();
    assert_eq!(turn.idle(30 * 60, false), Run::Live);
    assert_eq!(turn.idle(31 * 60, false), Run::Settled);
    turn.events.extend(turn.decoder.finish());
    assert!(
        turn.agents()
            .iter()
            .all(|(_, status, ..)| *status == artisan_api::Status::Cancelled),
        "{:?}",
        turn.agents()
    );
}

#[test]
fn a_subagent_killed_by_the_model_releases_the_turn() {
    let mut turn = auditing();
    turn.spawned[0].life = super::brain::Life::Killed;
    turn.spawned[1].life = super::brain::Life::Killed;
    assert_eq!(turn.idle(60, false), Run::Settled);
    assert!(
        turn.agents()
            .iter()
            .all(|(_, status, ..)| *status == artisan_api::Status::Cancelled)
    );
}

#[test]
fn a_subagent_from_an_earlier_turn_is_not_taken_for_a_new_one() {
    let mut turn = Turn::prompt();
    turn.decoder.known_subagents(vec!["old-conv".to_owned()]);
    turn.update(1, spawn("call_spawn_core", "Core Repo Auditor"));
    turn.spawned = vec![
        spawned("old-conv", "Core Repo Auditor", reported("stale"), 3),
        spawned(
            "new-conv",
            "Core Repo Auditor",
            super::brain::Life::Working,
            1,
        ),
    ];
    assert_eq!(turn.idle(5, false), Run::Live);
    assert_eq!(
        turn.agents(),
        vec![(
            "Core Repo Auditor".to_owned(),
            artisan_api::Status::Running,
            Some("new-conv".to_owned()),
            None
        )]
    );
}

#[test]
fn a_subagent_agy_never_records_fails_instead_of_holding_the_turn() {
    let mut turn = Turn::prompt();
    turn.update(1, spawn("call_spawn_core", "Core Repo Auditor"));
    turn.update(2, step_ended());
    turn.end_turn(2);
    assert_eq!(turn.idle(50, false), Run::Live);
    assert_eq!(turn.idle(2 * 60, false), Run::Settled);
    assert_eq!(turn.agents()[0].1, artisan_api::Status::Failed);
}

#[test]
fn a_reported_subagent_given_more_work_holds_the_turn_again() {
    let mut turn = auditing();
    turn.spawned[0].life = reported("core done");
    turn.spawned[1].life = reported("relay done");
    assert_eq!(turn.idle(10, true), Run::Live);
    turn.update(
        10,
        change(serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_message",
            "name": "send_message",
            "status": "completed",
            "kind": "other",
            "rawInput": { "Recipient": "core-conv", "Message": "Also check the D1 schema." },
        })),
    );
    turn.spawned[0].life = super::brain::Life::Working;
    turn.update(11, say("Asked the core auditor for the schema too."));
    turn.update(11, step_ended());
    assert_eq!(
        turn.idle(20 * 60, false),
        Run::Live,
        "the revived subagent was cut off"
    );
    assert_eq!(turn.agents()[0].1, artisan_api::Status::Running);
}

impl Brain {
    fn conversation(&self, conversation: &str) -> std::path::PathBuf {
        self.dir
            .path()
            .join("antigravity-cli/brain")
            .join(conversation)
            .join(".system_generated")
    }

    fn subagent(&self, conversation: &str, role: &str, state: &str) -> &Self {
        let records = self.generated().join("subagents");
        std::fs::create_dir_all(&records).unwrap();
        std::fs::write(
            records.join(format!("{conversation}.json")),
            serde_json::json!({
                "conversationId": conversation,
                "subagentDescriptor": { "typeName": "research", "role": role },
                "state": state,
                "spawnStepIndex": 15,
                "workspaceUris": ["file:///work"],
            })
            .to_string(),
        )
        .unwrap();
        self
    }

    fn letter(inbox: &std::path::Path, id: &str, sender: &str, at: &str, content: &str) {
        std::fs::create_dir_all(inbox).unwrap();
        std::fs::write(
            inbox.join(format!("{id}.json")),
            serde_json::json!({
                "id": id,
                "sender": sender,
                "priority": "MESSAGE_PRIORITY_HIGH",
                "timestamp": at,
                "content": content,
            })
            .to_string(),
        )
        .unwrap();
    }

    fn instruct(&self, conversation: &str, id: &str, at: &str) -> &Self {
        Self::letter(
            &self.conversation(conversation).join("messages"),
            id,
            SESSION,
            at,
            "Audit the core repo.",
        );
        self
    }

    fn report(&self, conversation: &str, id: &str, at: &str, content: &str) -> &Self {
        Self::letter(
            &self.generated().join("messages"),
            id,
            conversation,
            at,
            content,
        );
        self
    }

    async fn survey(&self) -> Vec<(String, super::brain::Life)> {
        super::brain::subagents(self.dir.path(), SESSION, std::time::SystemTime::UNIX_EPOCH)
            .await
            .expect("the fixture is readable")
            .into_iter()
            .map(|spawned| (spawned.conversation, spawned.life))
            .collect()
    }
}

#[tokio::test]
async fn a_subagent_is_working_until_it_answers_its_latest_instruction() {
    use super::brain::Life;
    let brain = Brain::new();
    brain
        .subagent("core-conv", "Core Repo Auditor", "SUBAGENT_STATE_ALIVE")
        .subagent("old-conv", "Web Repo Auditor", "SUBAGENT_STATE_KILLED")
        .instruct("core-conv", "i1", "2026-11-29T12:46:19.5Z");
    assert_eq!(
        brain.survey().await,
        vec![
            ("core-conv".to_owned(), Life::Working),
            ("old-conv".to_owned(), Life::Killed)
        ]
    );
    brain.report(
        "core-conv",
        "r1",
        "2026-11-29T12:59:17.974397270Z",
        "core: done",
    );
    assert_eq!(brain.survey().await[0].1, reported("core: done"));
    brain.instruct("core-conv", "i2", "2026-11-29T13:00:01Z");
    assert_eq!(brain.survey().await[0].1, Life::Working);
    brain.report(
        "core-conv",
        "r2",
        "2026-11-29T13:02:00Z",
        "core: schema too",
    );
    assert_eq!(brain.survey().await[0].1, reported("core: schema too"));
}

#[tokio::test]
async fn a_finished_subagent_wakes_the_run_and_its_report_is_recorded() {
    use artisan_api::{ItemKind, Phase, Status};
    const SPAWN: &str = "call_9714301237992667763";
    let (mut replayed, gates) =
        Replayed::start("subagent-wake", "gemini-3.8-flash", "low", &["report"]);
    let brain = replayed
        .dir
        .path()
        .join("home/.gemini/antigravity-cli/brain");
    let parent = brain.join(PARENT).join(".system_generated");
    let mut events = replayed
        .until(
            "Antigravity spawns the subagent",
            |event| matches!(event, EngineEvent::Item { key, .. } if key == SPAWN),
        )
        .await;
    spawn_sleep_tester(&brain);
    events.extend(
        replayed
            .until("Forge finds the subagent's conversation", |event| {
                matches!(
                    event,
                    EngineEvent::Item { kind: ItemKind::Agent { agent_id: Some(id), .. }, .. }
                        if id == CHILD
                )
            })
            .await,
    );
    assert!(
        !replayed.running.is_finished()
            && events
                .iter()
                .filter_map(waiting_status)
                .any(|text| !text.is_empty()),
        "the run stopped waiting while the subagent still worked"
    );
    report_back(&parent);
    events.extend(
        replayed
            .until("the subagent's report lands", |event| {
                matches!(event, EngineEvent::Item { key, status: Status::Done, .. } if key == SPAWN)
            })
            .await,
    );
    agy_dequeues_the_report(&parent);
    for gate in gates {
        gate.unlock().unwrap();
    }
    events.extend(
        replayed
            .until("Antigravity replies after the report", |event| {
                matches!(
                    event,
                    EngineEvent::Live {
                        target: crate::harness::LiveKind::Text { .. },
                        ..
                    }
                )
            })
            .await,
    );
    write_last_step(
        &parent,
        "PLANNER_RESPONSE",
        "The subagent completed its task.",
    );
    let (_outcome, rest) = replayed.finish().await;
    events.extend(rest);
    let items = latest_items(&events);
    assert_reported(&items, SPAWN);
    let last = items.iter().rev().find_map(|(_, _, kind)| {
        if let ItemKind::AssistantMessage { text, phase } = kind {
            Some((text.inline().unwrap_or_default().to_owned(), *phase))
        } else {
            None
        }
    });
    assert_eq!(
        last,
        Some((
            "\n\nThe subagent completed its task. Output:\n\n```\nslept\n```".to_owned(),
            Phase::Final
        ))
    );
}

const PARENT: &str = "b5bc6c90-4376-4438-a99c-779d92e4699b";
const CHILD: &str = "75d31e64-730b-41f3-ae01-1308456d07fa";

fn spawn_sleep_tester(brain: &std::path::Path) {
    let records = brain.join(PARENT).join(".system_generated/subagents");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(
        records.join(format!("{CHILD}.json")),
        serde_json::json!({
            "conversationId": CHILD,
            "subagentDescriptor": { "typeName": "research", "role": "Sleep Tester" },
            "state": "SUBAGENT_STATE_ALIVE",
            "spawnStepIndex": 2,
        })
        .to_string(),
    )
    .unwrap();
    Brain::letter(
        &brain.join(CHILD).join(".system_generated/messages"),
        "f5b0d675",
        PARENT,
        "2026-11-29T12:58:47Z",
        "Run the shell command `sleep 25 && echo slept` and report its output.",
    );
}

fn assert_reported(items: &[(String, artisan_api::Status, artisan_api::ItemKind)], spawn: &str) {
    use artisan_api::{ItemKind, Status};
    let (_, status, kind) = items
        .iter()
        .find(|(key, ..)| key == spawn)
        .expect("the subagent is a row");
    assert_eq!(*status, Status::Done);
    let ItemKind::Agent {
        label,
        agent_id,
        result,
        prompt,
        ..
    } = kind
    else {
        panic!("the subagent is shown as {kind:?}");
    };
    assert_eq!(label.as_deref(), Some("Sleep Tester"));
    assert_eq!(agent_id.as_deref(), Some(CHILD));
    assert_eq!(
        prompt.as_ref().and_then(|text| text.inline()),
        Some("Run the shell command `sleep 25 && echo slept` and report its output.")
    );
    assert_eq!(
        result.as_ref().and_then(|text| text.inline()),
        Some("The command `sleep 25 && echo slept` completed with exit code 0.\nOutput:\nslept")
    );
}

fn report_back(parent: &std::path::Path) {
    Brain::letter(
        &parent.join("messages"),
        "a7f1b20d",
        CHILD,
        "2026-11-29T12:59:17.974397270Z",
        "The command `sleep 25 && echo slept` completed with exit code 0.\nOutput:\nslept",
    );
}

fn agy_dequeues_the_report(parent: &std::path::Path) {
    std::fs::write(parent.join("messages/read.json"), r#"{"a7f1b20d":true}"#).unwrap();
    write_last_step(
        parent,
        "SYSTEM_MESSAGE",
        &format!(
            "<SYSTEM_MESSAGE>\n[Message] sender={CHILD} priority=MESSAGE_PRIORITY_HIGH content=slept"
        ),
    );
}

fn write_last_step(parent: &std::path::Path, kind: &str, content: &str) {
    let logs = parent.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let step = serde_json::json!({
        "step_index": 4,
        "type": kind,
        "status": "DONE",
        "content": content,
    });
    std::fs::write(logs.join("transcript.jsonl"), format!("{step}\n")).unwrap();
}

fn latest_items(
    events: &[EngineEvent],
) -> Vec<(String, artisan_api::Status, artisan_api::ItemKind)> {
    let mut items: Vec<(String, artisan_api::Status, artisan_api::ItemKind)> = Vec::new();
    for event in events {
        if let EngineEvent::Item {
            key, status, kind, ..
        } = event
        {
            items.retain(|(seen, ..)| seen != key);
            items.push((key.clone(), *status, kind.clone()));
        }
    }
    items
}

fn tool_row(update: Value) -> (Option<String>, artisan_api::ToolKind) {
    Decoder::default()
        .update(change(update), Instant::now())
        .into_iter()
        .find_map(|event| {
            if let EngineEvent::Item {
                kind: artisan_api::ItemKind::Tool { title, tool, .. },
                ..
            } = event
            {
                Some((title, tool))
            } else {
                None
            }
        })
        .expect("the call became a tool row")
}

#[test]
fn edit_updates_preserve_unified_diffs_for_new_removed_and_rewritten_files() {
    let (_, tool) = tool_row(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "change",
        "status": "completed",
        "kind": "edit",
        "content": [
            {"type":"diff", "path":"new", "newText":"α\r\nβ"},
            {"type":"diff", "path":"gone", "oldText":"removed"},
            {"type":"diff", "path":"doc", "oldText":"a\nb", "newText":"c\nd\n"},
            {"type":"diff", "path":"moved", "oldText":"a\nb\nc\n", "newText":"c\nb\na\n"}
        ]
    }));
    let artisan_api::ToolKind::Edit { changes } = tool else {
        panic!("expected a file edit, got {tool:?}");
    };
    let changes = changes.inline().unwrap();
    let files = [
        ("", "α\r\nβ"),
        ("removed", ""),
        ("a\nb", "c\nd\n"),
        ("a\nb\nc\n", "c\nb\na\n"),
    ];
    assert_eq!(changes.len(), files.len());
    for (change, (old, new)) in changes.iter().zip(files) {
        let expected = similar::TextDiff::from_lines(old, new)
            .unified_diff()
            .to_string();
        assert_eq!(change.diff, Some(expected.into()), "{}", change.path);
    }
}

#[test]
fn a_long_script_is_titled_by_its_summary_and_keeps_the_whole_command() {
    let script = long_script();
    let (title, tool) = tool_row(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "classify",
        "status": "in_progress",
        "kind": "execute",
        "title": script,
        "rawInput": {
            "CommandLine": script,
            "toolSummary": "Classify Finn.no Mac mini listings",
        },
    }));
    assert_eq!(title.as_deref(), Some("Classify Finn.no Mac mini listings"));
    let artisan_api::ToolKind::Shell { command, .. } = tool else {
        panic!("the command row is not a shell row: {tool:?}");
    };
    assert_eq!(command.shown(), Some(script.as_str()));
}

#[test]
fn a_long_script_without_a_summary_is_not_titled_by_its_own_text() {
    let script = long_script();
    let (title, _) = tool_row(serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "classify",
        "status": "in_progress",
        "kind": "execute",
        "title": script,
        "rawInput": { "CommandLine": script },
    }));
    assert_eq!(title, None);
}

fn mcp_rows(servers: &[&str], updates: Vec<Value>) -> Vec<(Option<String>, artisan_api::ToolKind)> {
    let mut decoder = Decoder::serving(servers.iter().map(|server| (*server).to_owned()));
    updates
        .into_iter()
        .flat_map(|update| decoder.update(change(update), Instant::now()))
        .filter_map(|event| {
            if let EngineEvent::Item {
                kind: artisan_api::ItemKind::Tool { title, tool, .. },
                ..
            } = event
            {
                Some((title, tool))
            } else {
                None
            }
        })
        .collect()
}

fn mcp_update(name: &str, status: &str, input: &Value) -> Value {
    serde_json::json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "call_8669259549384317672",
        "name": name,
        "args": input,
        "status": status,
        "kind": "other",
        "title": format!("Run {name}"),
        "rawInput": input,
    })
}

#[test]
fn an_mcp_call_is_a_row_of_its_server_and_tool_titled_by_its_summary() {
    let input =
        serde_json::json!({ "pageId": 13, "toolSummary": "Take a11y snapshot of web preview" });
    let rows = mcp_rows(
        &["helium", "artisan"],
        vec![
            mcp_update("mcp_helium_take_snapshot", "in_progress", &input),
            mcp_update("mcp_helium_take_snapshot", "completed", &input),
        ],
    );
    for (title, tool) in rows {
        assert_eq!(title.as_deref(), Some("Take a11y snapshot of web preview"));
        assert_eq!(
            tool,
            artisan_api::ToolKind::Mcp {
                server: "helium".to_owned(),
                tool: "take_snapshot".to_owned(),
                input: Some(input.to_string().into()),
            }
        );
    }
}

#[test]
fn an_mcp_call_without_a_summary_drops_the_run_title() {
    let rows = mcp_rows(
        &["artisan"],
        vec![mcp_update(
            "mcp_artisan_list_skills",
            "in_progress",
            &serde_json::json!({}),
        )],
    );
    assert_eq!(
        rows,
        vec![(
            None,
            artisan_api::ToolKind::Mcp {
                server: "artisan".to_owned(),
                tool: "list_skills".to_owned(),
                input: None,
            }
        )]
    );
}

#[test]
fn artisan_calls_leave_their_title_to_the_thread_they_name() {
    let rows = mcp_rows(
        &["artisan"],
        vec![mcp_update(
            "mcp_artisan_read_thread",
            "in_progress",
            &serde_json::json!({
                "thread": "01a248c5-7545-7c60-ace0-38a998166fc5",
                "toolSummary": "Read Artisan editor data transport thread",
            }),
        )],
    );
    assert_eq!(rows[0].0, None);
    assert!(
        matches!(&rows[0].1, artisan_api::ToolKind::Mcp { server, tool, .. } if server == "artisan" && tool == "read_thread"),
        "{:?}",
        rows[0].1
    );
}

#[test]
fn a_server_whose_name_holds_an_underscore_keeps_its_whole_name() {
    let rows = mcp_rows(
        &["artisan", "artisan_browser"],
        vec![mcp_update(
            "mcp_artisan_browser_take_snapshot",
            "in_progress",
            &serde_json::json!({}),
        )],
    );
    let artisan_api::ToolKind::Mcp { server, tool, .. } = &rows[0].1 else {
        panic!("the call is not an MCP row: {:?}", rows[0].1);
    };
    assert_eq!(
        (server.as_str(), tool.as_str()),
        ("artisan_browser", "take_snapshot")
    );
}

#[test]
fn an_mcp_call_keeps_its_identity_when_a_later_update_omits_the_name() {
    let rows = mcp_rows(
        &["helium"],
        vec![
            mcp_update(
                "mcp_helium_click",
                "in_progress",
                &serde_json::json!({ "uid": "1_2" }),
            ),
            serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_8669259549384317672",
                "status": "completed",
                "kind": "other",
                "title": "Run mcp_helium_click",
                "rawOutput": "clicked",
            }),
        ],
    );
    let artisan_api::ToolKind::Mcp { server, tool, .. } = &rows[1].1 else {
        panic!("the finished call is not an MCP row: {:?}", rows[1].1);
    };
    assert_eq!((server.as_str(), tool.as_str()), ("helium", "click"));
}

#[test]
fn built_in_tools_without_the_mcp_prefix_stay_plain_tool_rows() {
    let rows = mcp_rows(
        &["helium"],
        vec![mcp_update(
            "update_steps",
            "in_progress",
            &serde_json::json!({ "steps": [] }),
        )],
    );
    assert!(
        matches!(&rows[0].1, artisan_api::ToolKind::Other { name, .. } if name == "update_steps"),
        "{:?}",
        rows[0].1
    );
}

fn long_script() -> String {
    format!(
        "python3 - << 'EOF'\n{}EOF",
        "print('listing')\n".repeat(600)
    )
}

#[tokio::test]
async fn limited_subagents_add_a_separate_delegation_block_without_rewriting_the_request() {
    let input = crate::UserInput {
        text: "Review the changes".into(),
        ..crate::UserInput::default()
    };
    let plain = super::blocks(&input, None).await.unwrap();
    let limited = super::blocks(&input, std::num::NonZeroU32::new(2))
        .await
        .unwrap();
    assert_eq!(&limited[1..], plain.as_slice());
    assert!(
        limited[0]["text"]
            .as_str()
            .unwrap()
            .contains("2 concurrent")
    );
}

#[test]
fn background_notifications_never_stream_as_the_assistants_words() {
    let notice = "USER_INTERVENTION: Wait for the build!\nuser\nThe following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-13T07:03:54Z sender=build/task-467 priority=MESSAGE_PRIORITY_HIGH content=Task finished\nCommand output:\nCompiling aqua\n</SYSTEM_MESSAGE>";
    let reply = format!("Waiting for the build.\n{notice}\nBuild passed.");
    let expected = "Waiting for the build.\n\nBuild passed.";
    for split in 0..=reply.len() {
        let mut turn = Turn::prompt();
        let (first, second) = reply.split_at(split);
        turn.update(0, say(first));
        turn.update(1, say(second));
        turn.end_turn(2);
        let live: String = turn
            .events
            .iter()
            .filter_map(|event| {
                if let EngineEvent::Live {
                    target: crate::LiveKind::Text { .. },
                    text,
                    ..
                } = event
                {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(live, expected, "split at {split}");
        assert_eq!(
            turn.messages(),
            [(expected.to_owned(), artisan_api::Phase::Final)]
        );
    }
}

#[test]
fn prose_that_resembles_a_notification_survives_message_boundaries() {
    let mut turn = Turn::prompt();
    let prose = "USER_INTERVENTION: example\nuser\nThe following is a different message.\nuser";
    turn.update(0, say(prose));
    turn.end_turn(1);
    assert_eq!(
        turn.messages(),
        [(prose.to_owned(), artisan_api::Phase::Final)]
    );
}

#[tokio::test]
async fn maintenance_uses_a_fresh_session_and_returns_only_the_answer_and_usage() {
    use crate::Harness as _;
    let (_dir, mut turn) = Replayed::prepare("adjustable-effort", "gemini-3.8-flash", "low");
    turn.session_id = Some("previous-chat".into());
    let reply = tokio::time::timeout(
        test_support::wait::LIVENESS,
        super::AntigravityHarness.maintenance(turn, tokio_util::sync::CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reply.text, "pong");
    assert_eq!(reply.usage.input, 8949);
    assert_eq!(reply.usage.output, 1);
}

#[tokio::test]
async fn a_tool_call_aborts_an_antigravity_maintenance_turn_even_on_a_full_access_profile() {
    use crate::Harness as _;
    let (_dir, turn) = Replayed::prepare("background-wake", "gemini-3.8-flash", "low");
    let result = tokio::time::timeout(
        test_support::wait::LIVENESS,
        super::AntigravityHarness.maintenance(turn, tokio_util::sync::CancellationToken::new()),
    )
    .await
    .unwrap();
    assert!(
        matches!(result, Err(crate::SideQueryError::Antigravity{source,..}) if matches!(*source,super::SummaryError::Interaction))
    );
}
