use super::ClaudeDecoder;
use artisan_api::ItemId;

#[test]
fn claude_receives_the_subagent_limit_in_its_launch_environment() {
    let dir = tempfile::tempdir().unwrap();
    let mut turn = super::scenario::turn(dir.path(), "plain", &[]);
    turn.launch.subagent_limit = std::num::NonZeroU32::new(15);
    super::apply_env(&mut turn);
    assert!(
        turn.launch
            .env
            .iter()
            .any(|(key, value)| key == "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS" && value == "15")
    );
}

#[tokio::test]
async fn generated_title_is_persisted_without_replacing_the_claude_transcript() {
    use crate::{Harness as _, Launch, Turn, UserInput};
    use artisan_api::{EngineConfig, EngineId, ThreadId};
    let dir = tempfile::tempdir().unwrap();
    let turn = Turn {
        thread_id: ThreadId::new(),
        engine: EngineId::Claude,
        binary: dir.path().join("unused-claude"),
        home: dir.path().join("home"),
        cwd: dir.path().to_owned(),
        config: EngineConfig::new(EngineId::Claude),
        session_id: Some("working-session".to_owned()),
        input: UserInput::default(),
        launch: Launch::default(),
        trace_dir: None,
    };
    let path = super::config_dir(&turn)
        .join("projects")
        .join(super::side::project_dir(&turn))
        .join("working-session.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let history = "{\"type\":\"user\",\"message\":{\"content\":\"repair the sidebar\"}}\n";
    std::fs::write(&path, history).unwrap();
    super::ClaudeHarness::new(std::sync::Arc::new(super::WallClock))
        .set_title(turn, "Fix sidebar titles".to_owned())
        .await
        .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with(history));
    assert_eq!(
        super::title_from_transcript(&path).as_deref(),
        Some("Fix sidebar titles")
    );
}

#[tokio::test]
async fn protocol_output_errors_fail_even_after_a_successful_result() {
    use crate::fake_engine;
    use artisan_api::RunStatus;
    for (after_result, malformed) in [(false, false), (true, false), (false, true), (true, true)] {
        let directory = tempfile::tempdir().unwrap();
        let after = after_result.to_string();
        let oversized = (crate::process::MAX_LINE_BYTES + 1).to_string();
        let mut env = vec![("ARTISAN_TEST_AFTER_RESULT", after.as_str())];
        if !malformed {
            env.push(("ARTISAN_TEST_LINE_BYTES", &oversized));
        }
        let mut running = super::scenario::start(super::scenario::turn(
            directory.path(),
            "claude-protocol-error",
            &env,
        ));
        let outcome = running
            .outcome(test_support::wait::LIVENESS)
            .await
            .expect("protocol failure must not await a blocked process");
        assert_eq!(outcome.run_outcome().status(), RunStatus::Failed);
        assert!(outcome.error().unwrap().contains(if malformed {
            "protocol JSON"
        } else {
            "wrote a line over"
        }));
        for marker in ["parent", "child"] {
            assert!(
                fake_engine::ended(directory.path(), marker).await,
                "the owned process and its descendant stop"
            );
        }
        #[cfg(unix)]
        assert!(
            fake_engine::reaped(directory.path(), "parent"),
            "the owned process is reaped"
        );
        running.drained().await;
    }
}

async fn done(running: &mut super::scenario::Running, what: &str) {
    let outcome = running
        .outcome(test_support::wait::LIVENESS)
        .await
        .unwrap_or_else(|| panic!("{what}"));
    assert_eq!(
        outcome.run_outcome().status(),
        artisan_api::RunStatus::Done,
        "{what}: {outcome:?}"
    );
}

async fn woke(running: &mut super::scenario::Running, turn: &crate::Turn) {
    assert!(
        matches!(
            running.news().await,
            crate::ResidentNews::Woke { thread, .. } if thread == turn.thread_id
        ),
        "the parked session asks for a run once Claude starts a turn of its own"
    );
}

fn traces(dir: &std::path::Path) -> String {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn a_background_agent_parks_the_session_and_its_report_wakes_a_new_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut turn = super::scenario::turn(dir.path(), "claude-background-agent", &[]);
    let trace_dir = dir.path().join("data/traces");
    turn.trace_dir = Some(trace_dir.clone());
    let mut parked = super::scenario::start(turn.clone());
    done(&mut parked, "the reply ends the run while the agent works").await;
    woke(&mut parked, &turn).await;
    let mut woken =
        super::scenario::resume_with(turn.clone(), std::sync::Arc::new(super::WallClock));
    done(&mut woken, "the woken run ends at the agent's report").await;
    test_support::wait::eventually(
        "the trace to record the exit",
        test_support::wait::LIVENESS,
        || std::future::ready(traces(&trace_dir).contains("exited")),
    )
    .await;
    let trace = traces(&trace_dir);
    for expected in [
        "the session parks for background work (1 background task(s)",
        "Claude started a turn of its own",
        "a new run takes over the parked session",
        "closing stdin: result (cancelling: false; 0 background task(s)",
        "exited",
    ] {
        assert!(
            trace.contains(expected),
            "the trace lacks {expected:?}:\n{trace}"
        );
    }
}

#[derive(Debug, Default)]
struct HeldGrace {
    started: std::sync::atomic::AtomicUsize,
    alive: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct Alive(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl super::InputGrace for HeldGrace {
    fn length(&self) -> std::time::Duration {
        std::time::Duration::from_secs(30)
    }

    fn countdown(&self) -> futures::future::BoxFuture<'static, ()> {
        self.started
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.alive.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let alive = Alive(std::sync::Arc::clone(&self.alive));
        Box::pin(async move {
            let _alive = alive;
            std::future::pending::<()>().await;
        })
    }
}

#[tokio::test]
async fn a_turn_claude_starts_while_parked_stops_the_close_countdown() {
    let dir = tempfile::tempdir().unwrap();
    let gate_path = dir.path().join("countdown-gate");
    let gate = std::fs::File::create(&gate_path).unwrap();
    gate.lock().unwrap();
    let gate_env = gate_path.to_string_lossy().into_owned();
    let mut turn = super::scenario::turn(
        dir.path(),
        "claude-long-turn",
        &[("ARTISAN_TEST_COUNTDOWN_GATE", &gate_env)],
    );
    let trace_dir = dir.path().join("data/traces");
    turn.trace_dir = Some(trace_dir.clone());
    let grace = std::sync::Arc::new(HeldGrace::default());
    let mut parked =
        super::scenario::start_with(turn.clone(), std::sync::Arc::<HeldGrace>::clone(&grace));
    done(&mut parked, "the reply ends the run while the agent works").await;
    woke(&mut parked, &turn).await;
    assert_eq!(
        grace.started.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the agent's report started one close countdown"
    );
    assert_eq!(
        grace.alive.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the countdown outlived the turn Claude started, so it would close Claude's input mid-turn"
    );
    let mut woken =
        super::scenario::resume_with(turn.clone(), std::sync::Arc::<HeldGrace>::clone(&grace));
    test_support::wait::eventually(
        "the woken run to take over the session",
        test_support::wait::LIVENESS,
        || {
            std::future::ready(
                traces(&trace_dir).contains("a new run takes over the parked session"),
            )
        },
    )
    .await;
    gate.unlock().unwrap();
    done(
        &mut woken,
        "the woken turn ends when it launches the next agent",
    )
    .await;
    woke(&mut woken, &turn).await;
    let mut reported =
        super::scenario::resume_with(turn.clone(), std::sync::Arc::<HeldGrace>::clone(&grace));
    done(&mut reported, "the second agent's report ends the last run").await;
}

#[tokio::test]
async fn a_side_query_answers_from_a_fork_and_leaves_the_thread_alone() {
    use crate::Harness as _;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    #[cfg(unix)]
    let cwd = {
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&project, &linked).unwrap();
        linked
    };
    #[cfg(not(unix))]
    let cwd = project;
    let mut turn = super::scenario::turn(&cwd, "claude-side-fork", &[]);
    let projects = home
        .join(".claude")
        .join("projects")
        .join(super::side::project_dir(&turn));
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("s1.jsonl"), "{}\n").unwrap();
    turn.home = home;
    turn.config.permissions = artisan_api::Permissions::Full;
    turn.input.text = "What next?".into();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        super::ClaudeHarness::new(std::sync::Arc::new(super::WallClock))
            .side_query(turn, tokio_util::sync::CancellationToken::new()),
    )
    .await
    .expect("the fork answers")
    .expect("the side query succeeds");
    assert_eq!(reply.text, "Ship it.");
    assert_eq!(reply.usage.cached_input, 9000);
    assert_eq!(reply.usage.input, 9010);
    assert!(
        projects.join("s1.jsonl").exists(),
        "the thread's transcript stays"
    );
    assert!(
        !projects.join("f1.jsonl").exists(),
        "the fork's transcript is gone"
    );
}

#[test]
fn the_fast_speed_turns_on_fast_mode() {
    let mut config = artisan_api::EngineConfig::new(artisan_api::EngineId::Claude);
    config.model = Some("claude-opus-5-5".into());
    let settings = |config: &artisan_api::EngineConfig| {
        let args = super::launch_args(config, None, &[]);
        args.iter()
            .position(|arg| arg == "--settings")
            .map(|at| args[at + 1].clone())
    };
    assert_eq!(settings(&config), None);
    config.speed = Some("standard".into());
    assert_eq!(settings(&config).as_deref(), Some(r#"{"fastMode":false}"#));
    config.speed = Some("fast".into());
    assert_eq!(settings(&config).as_deref(), Some(r#"{"fastMode":true}"#));
}

#[test]
fn compaction_window_keeps_model_identity() {
    let mut config = artisan_api::EngineConfig::new(artisan_api::EngineId::Claude);
    config.model = Some("claude-opus-test".to_owned());
    assert_eq!(super::context_window_env(&config), None);
    config
        .options
        .insert("compaction_window".to_owned(), serde_json::json!(400_000));
    assert_eq!(
        super::context_window_env(&config),
        Some(("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "400000".to_owned()))
    );
    let args = super::launch_args(&config, None, &[]);
    let model = args.iter().position(|arg| arg == "--model").unwrap();
    assert_eq!(args[model + 1], "claude-opus-test");
}

#[tokio::test]
async fn ultra_commands_reach_claude_as_keywords_of_their_turn() {
    for (typed, sent) in [
        ("/ultrathink audit this", "ultrathink\naudit this"),
        ("/ultracode ship the parser", "ultracode\nship the parser"),
        ("ship the parser", "ship the parser"),
    ] {
        let input = crate::UserInput {
            text: typed.to_owned(),
            ..crate::UserInput::default()
        };
        let line = super::user_line(&input).await.unwrap();
        assert_eq!(line["message"]["content"][0]["text"], sent);
    }
}

#[test]
fn permissions_pick_auto_mode_or_skip_prompts() {
    let mut config = artisan_api::EngineConfig::new(artisan_api::EngineId::Claude);
    let args = super::launch_args(&config, None, &[]);
    let mode = args.iter().position(|arg| arg == "--permission-mode");
    assert_eq!(mode.map(|at| args[at + 1].as_str()), Some("auto"));
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--dangerously-skip-permissions")
    );

    config.permissions = artisan_api::Permissions::Full;
    let args = super::launch_args(&config, None, &[]);
    assert!(
        args.iter()
            .any(|arg| arg == "--dangerously-skip-permissions")
    );
    assert!(!args.iter().any(|arg| arg == "--permission-mode"));
}

#[test]
fn transcripts() {
    let directory = test_support::executable::package_dir().join("transcripts/claude");
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .expect("transcripts directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .collect();
    files.sort();
    assert_ne!(files, <[std::path::PathBuf; 0]>::default());
    for path in files {
        let name = path
            .file_stem()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        let text = crate::transcript_tests::read_path(&path);
        let mut decoder = ClaudeDecoder::default();
        let mut events = Vec::new();
        let mut user_lines = 0;
        if text.contains("\"artisan-title\"") {
            decoder.title_request("first message");
        }
        let mut protocol_errors = Vec::new();
        for line in text.lines() {
            if line.contains("\"isReplay\":true") {
                user_lines += 1;
                decoder.expect_replay(
                    (user_lines > 1).then(|| ItemId::from(format!("steer-{user_lines}"))),
                    &serde_json::from_str(line).expect("a replay line is JSON"),
                );
            }
            match decoder.feed(line) {
                Ok(line_events) => events.extend(line_events),
                Err(error) => protocol_errors.push(diagnostics::chain(&error)),
            }
        }
        events.extend(decoder.finish());
        let outcome = decoder.take_outcome();
        if protocol_errors.is_empty() {
            insta::assert_debug_snapshot!(name, (events, outcome));
        } else {
            insta::assert_debug_snapshot!(name, (events, outcome, protocol_errors));
        }
    }
}

fn turn_end(case: &str) -> crate::Outcome {
    let text = crate::transcript_tests::read("claude", case);
    let mut decoder = ClaudeDecoder::default();
    for line in text.lines() {
        decoder.feed(line).unwrap();
    }
    decoder.take_outcome().expect("the turn ends")
}

#[test]
fn a_turn_the_usage_limit_rejected_waits_for_the_reset_it_named() {
    let outcome = turn_end("usage-limit");
    assert_eq!(
        outcome.run_outcome().status(),
        artisan_api::RunStatus::Failed
    );
    assert_eq!(
        outcome.retry(),
        Some(crate::Retry::UsageLimit {
            resets_at: Some(1_791_931_800_000)
        })
    );
}

#[test]
fn an_overloaded_turn_can_be_retried() {
    let outcome = turn_end("overloaded");
    assert_eq!(
        outcome.run_outcome().status(),
        artisan_api::RunStatus::Failed
    );
    assert_eq!(outcome.retry(), Some(crate::Retry::Overloaded));
}

#[test]
fn a_command_moved_to_the_background_runs_until_its_notification() {
    use artisan_api::Status::{Done, Running};
    let text = crate::transcript_tests::read("claude", "command-moved-to-background");
    let mut decoder = ClaudeDecoder::default();
    let mut states = Vec::new();
    for line in text.lines() {
        for event in decoder.feed(line).unwrap() {
            if let crate::EngineEvent::Item {
                status,
                kind:
                    artisan_api::ItemKind::Tool {
                        tool: artisan_api::ToolKind::Shell { background, .. },
                        output,
                        ..
                    },
                ..
            } = event
            {
                states.push((status, background, output.is_some()));
            }
        }
    }
    assert_eq!(
        states,
        [
            (Running, false, false),
            (Running, true, false),
            (Running, true, true),
            (Done, true, true),
        ],
    );
}

#[test]
fn an_agent_waiting_on_its_own_shell_keeps_the_session_open_and_reports_at_the_end() {
    let text = crate::transcript_tests::read("claude", "agent-waits-on-its-shell");
    let mut decoder = ClaudeDecoder::default();
    let mut results = Vec::new();
    let mut open_while_waiting = true;
    for line in text.lines() {
        for event in decoder.feed(line).unwrap() {
            if let crate::EngineEvent::Item {
                status,
                kind: artisan_api::ItemKind::Agent { result, .. },
                ..
            } = event
            {
                results.push((status, result));
            }
        }
        if line.contains("\"local_bash\"") && line.contains("background_tasks_changed") {
            open_while_waiting &= decoder.background_running();
        }
    }
    assert!(
        open_while_waiting,
        "the session keeps taking input while the agent's shell runs"
    );
    assert_eq!(
        results.last(),
        Some(&(artisan_api::Status::Done, Some("FINISHED".into()))),
        "the agent's report is what it said once resumed: {results:?}"
    );
    assert!(
        results
            .iter()
            .all(|(status, _)| *status == artisan_api::Status::Running
                || results.last().is_some_and(|(last, _)| last == status)),
        "the agent never shows finished while it waits: {results:?}"
    );
}

#[test]
fn starting_a_compact_command_reuses_one_compaction_item_through_boundary() {
    let mut decoder = ClaudeDecoder::default();
    let started = decoder.start_compaction().expect("starts compaction");
    let crate::EngineEvent::Item {
        key,
        status: artisan_api::Status::Running,
        kind: artisan_api::ItemKind::Compaction { .. },
        ..
    } = started
    else {
        panic!("expected a running compaction");
    };
    let status = decoder
        .feed(r#"{"type":"system","subtype":"status","status":"compacting"}"#)
        .unwrap();
    assert!(
        status.is_empty(),
        "status=compacting must not duplicate: {status:?}"
    );
    let boundary = decoder
        .feed(r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"pre_tokens":50000,"post_tokens":4000}}"#)
        .unwrap();
    assert!(matches!(
        boundary.as_slice(),
        [crate::EngineEvent::Item {
            key: done_key,
            status: artisan_api::Status::Done,
            kind: artisan_api::ItemKind::Compaction {
                tokens_before: Some(50000),
                tokens_after: Some(4000),
                ..
            },
            ..
        }] if *done_key == key
    ));
}

#[test]
fn a_steer_interrupts_only_while_a_foreground_command_holds_the_turn() {
    let mut decoder = ClaudeDecoder::default();
    assert_eq!(decoder.tool_interrupt(), None);
    decoder
        .feed(r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"watch","name":"Bash","input":{"command":"tail -f log","run_in_background":true}}]}}"#)
        .unwrap();
    assert_eq!(
        decoder.tool_interrupt(),
        None,
        "a background shell never holds a steer back"
    );
    decoder
        .feed(r#"{"type":"assistant","message":{"id":"m2","stop_reason":"tool_use","content":[{"type":"tool_use","id":"tests","name":"Bash","input":{"command":"cargo test"}}]}}"#)
        .unwrap();
    assert_eq!(
        decoder
            .tool_interrupt()
            .map(|request| request["request"]["subtype"].clone()),
        Some(serde_json::json!("interrupt"))
    );
    decoder
        .feed(r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tests","content":"ok"}]}}"#)
        .unwrap();
    assert_eq!(
        decoder.tool_interrupt(),
        None,
        "once the command ends the steer must not cut off Claude's reply"
    );
}

#[test]
fn extreme_cache_counts_cannot_wrap_the_current_context() {
    let mut decoder = ClaudeDecoder::default();
    decoder
        .feed(r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}}}"#)
        .unwrap();
    let updates=decoder.feed(r#"{"type":"stream_event","event":{"type":"message_delta","usage":{"input_tokens":123,"cache_read_input_tokens":18446744073709551615}}}"#).unwrap();
    assert!(updates.iter().any(|event|matches!(event,crate::EngineEvent::Usage(usage) if usage.context_used==Some(u64::MAX))));
}

#[test]
fn claude_cache_ttl_comes_from_root_cache_creation_buckets() {
    let mut five_min = ClaudeDecoder::default();
    five_min
        .feed(r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1","usage":{"input_tokens":10,"cache_creation":{"ephemeral_5m_input_tokens":500,"ephemeral_1h_input_tokens":0}}}}}"#)
        .unwrap();
    let events = five_min
        .feed(r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":10,"output_tokens":4,"cache_read_input_tokens":0,"cache_creation_input_tokens":500,"cache_creation":{"ephemeral_5m_input_tokens":500,"ephemeral_1h_input_tokens":0}}}"#)
        .unwrap();
    let usage = events
        .iter()
        .find_map(|event| {
            if let crate::EngineEvent::Usage(usage) = event {
                Some(usage)
            } else {
                None
            }
        })
        .expect("result emits usage");
    assert_eq!(usage.cache_ttl_seconds, Some(300));

    let mut one_hour = ClaudeDecoder::default();
    one_hour
        .feed(r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1","usage":{"input_tokens":10,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":466}}}}}"#)
        .unwrap();
    one_hour
        .feed(r#"{"type":"assistant","parent_tool_use_id":"sub1","message":{"id":"m2","content":[],"usage":{"input_tokens":10,"cache_creation":{"ephemeral_5m_input_tokens":200,"ephemeral_1h_input_tokens":0}}}}"#)
        .unwrap();
    let events = one_hour
        .feed(r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":20,"output_tokens":4,"cache_read_input_tokens":0,"cache_creation_input_tokens":666,"cache_creation":{"ephemeral_5m_input_tokens":200,"ephemeral_1h_input_tokens":466}}}"#)
        .unwrap();
    let usage = events
        .iter()
        .find_map(|event| {
            if let crate::EngineEvent::Usage(usage) = event {
                Some(usage)
            } else {
                None
            }
        })
        .expect("result emits usage");
    assert_eq!(usage.cache_ttl_seconds, Some(3_600));
}

fn settled_status(events: &[crate::EngineEvent], tool: &str) -> artisan_api::Status {
    events
        .iter()
        .find_map(|event| {
            if let crate::EngineEvent::Item { key, status, .. } = event
                && key == tool
            {
                Some(*status)
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("no event for {tool}: {events:?}"))
}

#[test]
fn a_steer_never_interrupts_a_question_or_a_plan_awaiting_approval() {
    let mut decoder = ClaudeDecoder::default();
    decoder
        .feed(r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"ask","name":"AskUserQuestion","input":{"questions":[{"question":"Which parser?","header":"Parser","options":[{"label":"A","description":"a"},{"label":"B","description":"b"}],"multiSelect":false}]}},{"type":"tool_use","id":"plan","name":"ExitPlanMode","input":{"plan":"Rewrite the parser"}}]}}"#)
        .unwrap();
    assert_eq!(
        decoder.tool_interrupt(),
        None,
        "a steer must not cancel a prompt that waits on the user"
    );
}

#[test]
fn a_second_steer_does_not_interrupt_the_command_the_first_already_stopped() {
    let mut decoder = ClaudeDecoder::default();
    decoder
        .feed(r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"tests","name":"Bash","input":{"command":"cargo test"}}]}}"#)
        .unwrap();
    assert!(decoder.tool_interrupt().is_some());
    assert!(
        decoder.tool_interrupt().is_some(),
        "an interrupt that never reached Claude is sent again with the next steer"
    );
    decoder.interrupt_sent();
    assert_eq!(
        decoder.tool_interrupt(),
        None,
        "a second interrupt would abort Claude's answer to the first steer"
    );
}

#[test]
fn only_the_interrupted_command_settles_as_cancelled() {
    let mut decoder = ClaudeDecoder::default();
    decoder
        .feed(r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"watch","name":"Bash","input":{"command":"tail -f log","run_in_background":true}},{"type":"tool_use","id":"tests","name":"Bash","input":{"command":"cargo test"}}]}}"#)
        .unwrap();
    assert!(decoder.tool_interrupt().is_some());
    decoder.interrupt_sent();
    let events = decoder
        .feed(r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"watch","is_error":true,"content":"tail: log: No such file"},{"type":"tool_result","tool_use_id":"tests","is_error":true,"content":"Interrupted"}]}}"#)
        .unwrap();
    assert_eq!(
        settled_status(&events, "watch"),
        artisan_api::Status::Failed,
        "a background command that failed on its own is not shown as stopped"
    );
    assert_eq!(
        settled_status(&events, "tests"),
        artisan_api::Status::Cancelled
    );
}

#[test]
fn send_message_that_resumes_a_local_agent_records_a_running_subagent() {
    let mut decoder = ClaudeDecoder::default();
    decoder
        .feed(r#"{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"toolu_resume","name":"SendMessage","input":{"to":"agent_abc","summary":"Resume web UI","message":"Finish the rebuild"}}]}}"#)
        .unwrap();
    let started = decoder
        .feed(r#"{"type":"system","subtype":"task_started","task_id":"agent_abc","tool_use_id":"toolu_resume","task_type":"local_agent","subagent_type":"general-purpose","description":"Rebuild workforce web UI","prompt":"Finish the rebuild","is_backgrounded":true}"#)
        .unwrap();
    assert!(
        matches!(
            started.as_slice(),
            [crate::EngineEvent::Item {
                key,
                status: artisan_api::Status::Running,
                kind: artisan_api::ItemKind::Agent {
                    name: Some(name),
                    description,
                    agent_id: Some(agent_id),
                    background: true,
                    ..
                },
                ..
            }] if key == "toolu_resume"
                && name == "general-purpose"
                && description.inline() == Some("Rebuild workforce web UI")
                && agent_id == "agent_abc"
        ),
        "task_started for local_agent must promote SendMessage to a running Agent item: {started:?}"
    );
    let ack = decoder
        .feed(r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_resume","content":"{\"success\":true,\"resumedAgentId\":\"agent_abc\"}"}]}}"#)
        .unwrap();
    assert!(
        ack.is_empty(),
        "background resume ack must leave the agent running: {ack:?}"
    );
    let done = decoder
        .feed(r#"{"type":"system","subtype":"task_notification","task_id":"agent_abc","tool_use_id":"toolu_resume","status":"completed","summary":"Web UI passes checks"}"#)
        .unwrap();
    assert!(
        matches!(
            done.as_slice(),
            [crate::EngineEvent::Item {
                key,
                status: artisan_api::Status::Done,
                kind: artisan_api::ItemKind::Agent {
                    result: Some(result),
                    ..
                },
                ..
            }] if key == "toolu_resume" && result.inline() == Some("Web UI passes checks")
        ),
        "task_notification must complete the resumed agent with its summary: {done:?}"
    );
}

#[test]
fn a_workflow_reports_each_change_in_its_phases_and_agents_until_it_settles() {
    use artisan_api::Status::{Done, Running};
    use artisan_api::WorkflowAgentState::{Done as Finished, Failed, Running as Busy};
    let text = crate::transcript_tests::read("claude", "workflow-progress");
    let mut decoder = ClaudeDecoder::default();
    let mut states = Vec::new();
    for line in text.lines() {
        for event in decoder.feed(line).unwrap() {
            if let crate::EngineEvent::Item {
                status,
                kind:
                    artisan_api::ItemKind::Tool {
                        tool: artisan_api::ToolKind::Workflow { progress, .. },
                        ..
                    },
                ..
            } = event
            {
                let summary = progress.map(|progress| {
                    progress
                        .phases
                        .into_iter()
                        .map(|phase| {
                            let agents = phase
                                .agents
                                .into_iter()
                                .map(|agent| agent.state)
                                .collect::<Vec<_>>();
                            (phase.title, agents)
                        })
                        .collect::<Vec<_>>()
                });
                states.push((status, summary));
            }
        }
    }
    let wide = |states: [artisan_api::WorkflowAgentState; 6]| ("Wide".to_owned(), states.to_vec());
    let broken = |states: &[artisan_api::WorkflowAgentState]| ("Break".to_owned(), states.to_vec());
    assert_eq!(states.first(), Some(&(Running, None)));
    assert_eq!(
        states.last(),
        Some(&(Done, Some(vec![wide([Finished; 6]), broken(&[Failed])]))),
        "the notification settles the workflow with its final snapshot"
    );
    assert!(
        states.contains(&(
            Running,
            Some(vec![
                wide([Finished, Finished, Busy, Busy, Busy, Busy]),
                broken(&[])
            ])
        )),
        "agents still sleeping show as running while the quick ones are done: {states:#?}"
    );
    let snapshots: Vec<_> = states
        .iter()
        .filter(|(_, progress)| progress.is_some())
        .collect();
    assert!(
        snapshots.windows(2).all(|pair| pair[0] != pair[1]),
        "an unchanged snapshot is not reported again: {snapshots:#?}"
    );
}
