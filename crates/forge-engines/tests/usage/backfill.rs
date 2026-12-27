use super::{LogLine, backfill, claude_line, codex_line};
use crate::usage::history::{History, WindowKey};
use artisan_api::{EngineId, UsageCadence};
use std::io::Write;
use std::time::SystemTime;

const SONNET_TURN: &str = r#"{"type":"assistant","timestamp":"2026-12-10T11:54:18.562Z","message":{"id":"msg_1","model":"claude-sonnet-5-5","usage":{"input_tokens":1000000,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0}}}"#;

fn claude_turn(id: &str, model: &str, stamp: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{stamp}","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":2,"cache_creation_input_tokens":28757,"cache_read_input_tokens":14655,"output_tokens":308,"cache_creation":{{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":28757}}}}}}}}"#
    )
}

#[test]
fn claude_turns_weigh_tokens_by_model_price() {
    let LogLine::Turn { activity, readings } = claude_line(SONNET_TURN) else {
        panic!("an assistant line with usage is a turn");
    };
    assert_eq!(activity.id, "msg_1");
    assert_eq!(activity.at, 1_796_903_658_562);
    assert!(
        (activity.weight - 3.0).abs() < 1e-9,
        "a million Sonnet input tokens weigh 3, got {}",
        activity.weight
    );
    assert!(readings.is_empty(), "Claude logs carry no usage readings");

    let LogLine::Turn { activity: opus, .. } = claude_line(&claude_turn(
        "msg_2",
        "claude-opus-5-5",
        "2026-12-10T11:54:18Z",
    )) else {
        panic!("an Opus turn is a turn");
    };
    let expected = 0.302_607_5;
    assert!(
        (opus.weight - expected).abs() < 1e-9,
        "1h cache writes cost double, got {}",
        opus.weight
    );

    assert_eq!(
        claude_line(r#"{"type":"user","message":{"content":"usage"}}"#),
        LogLine::Other
    );
    assert_eq!(
        claude_line(&claude_turn("msg_3", "<synthetic>", "2026-12-10T11:54:18Z")),
        LogLine::Other
    );
}

#[test]
fn claude_usage_ignores_nested_tool_fields_but_still_validates_the_entire_log_line() {
    let line = SONNET_TURN.replace(
        r#""id":"msg_1""#,
        r#""id":"old","id":"msg_1","content":[{"type":"tool_use","input":{"id":"nested","model":"opus","usage":{"input_tokens":42},"args":[true,null,-3,0.25,"a\nb"]}}]"#,
    );
    assert_eq!(claude_line(&line), claude_line(SONNET_TURN));
    for invalid in [
        line.replace("0.25", "1e99999"),
        line.replace(r"a\nb", r"\ud800"),
        format!("{line}{{}}"),
    ] {
        assert_eq!(claude_line(&invalid), LogLine::Other);
    }
}

#[test]
fn codex_token_counts_carry_real_usage_readings() {
    let line = r#"{"timestamp":"2026-12-07T04:12:53.502Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":23654},"last_token_usage":{"input_tokens":23468,"cached_input_tokens":7296,"output_tokens":186}},"rate_limits":{"limit_id":"codex","limit_name":null,"primary":{"used_percent":100.0,"window_minutes":300,"resets_at":1796624362},"secondary":{"used_percent":79.0,"window_minutes":10080,"resets_at":1796951615}}}}"#;
    let LogLine::Turn { activity, readings } = codex_line(line) else {
        panic!("a token count is a turn");
    };
    assert_eq!(activity.id, "2026-12-07T04:12:53.502Z:23654");
    let expected = 0.018_389_6;
    assert!(
        (activity.weight - expected).abs() < 1e-12,
        "cached input is cheap, got {}",
        activity.weight
    );
    let seen: Vec<_> = readings
        .iter()
        .map(|keyed| {
            (
                keyed.key.clone(),
                keyed.reading.used_percent,
                keyed.reading.resets_at,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                WindowKey::new(UsageCadence::Session, None),
                100.0,
                Some(1_796_624_362_000)
            ),
            (
                WindowKey::new(UsageCadence::Week, None),
                79.0,
                Some(1_796_951_615_000)
            ),
        ]
    );
}

#[test]
fn codex_uses_the_latest_usage_for_weight_and_cumulative_totals_for_identity() {
    let line = serde_json::json!({
        "timestamp": "2026-12-07T04:12:53.502Z",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {"total_tokens": 2000, "input_tokens": 1900},
                "last_token_usage": {"input_tokens": 9, "cached_input_tokens": 5, "output_tokens": 1, "total_tokens": 10}
            },
            "rate_limits": {
                "limit_name": "agent",
                "secondary": {"used_percent": 37.0, "window_minutes": 10080},
                "credits": {"primary": {"used_percent": 10.0}}
            }
        }
    }).to_string();
    let LogLine::Turn { activity, readings } = codex_line(&line) else {
        panic!("a scoped usage reading is a turn");
    };
    assert_eq!(activity.id, "2026-12-07T04:12:53.502Z:2000");
    assert!((activity.weight - 0.000_012_5).abs() < 1e-12);
    assert_eq!(readings.len(), 1);
    assert_eq!(
        readings[0].key,
        WindowKey::new(UsageCadence::Week, Some("agent"))
    );
    assert!((readings[0].reading.used_percent - 37.0).abs() < 1e-9);
}

#[test]
fn each_log_resumes_at_its_own_line_among_new_and_unchanged_sessions() {
    let home = tempfile::tempdir().unwrap();
    let projects = home.path().join(".claude/projects/repo");
    std::fs::create_dir_all(&projects).unwrap();
    let history = History::open(&home.path().join("history.sqlite3")).unwrap();
    let scan = || {
        backfill(
            &history,
            EngineId::Claude,
            home.path(),
            SystemTime::UNIX_EPOCH,
            &mut |error| panic!("{error}"),
        )
        .unwrap()
    };
    let path = |i| projects.join(format!("session {i} λ.jsonl"));
    let line = |i| SONNET_TURN.replace("msg_1", &format!("msg_{i}"));
    for i in 0..100 {
        std::fs::write(path(i), format!("{}{}\n", " ".repeat(i), line(i))).unwrap();
    }
    assert_eq!(scan().turns, 100);
    for i in (0..100).step_by(2) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(path(i))
            .unwrap();
        writeln!(file, "{}", line(i + 100)).unwrap();
    }
    for i in 200..230 {
        std::fs::write(path(i), format!("{}\n", line(i))).unwrap();
    }
    let resumed = scan();
    assert_eq!((resumed.files, resumed.turns), (80, 80));
    assert_eq!(scan().files, 0);
    let activity = history.hourly_activity(EngineId::Claude, None, 0).unwrap();
    assert!((activity.values().sum::<f64>() - 540.0).abs() < 1e-9);
}

#[test]
fn an_emptied_session_can_regrow_to_the_same_size_with_a_new_turn() {
    let home = tempfile::tempdir().unwrap();
    let projects = home.path().join(".claude/projects/repo");
    std::fs::create_dir_all(&projects).unwrap();
    let path = projects.join("session.jsonl");
    let history = History::open(&home.path().join("history.sqlite3")).unwrap();
    let scan = || {
        backfill(
            &history,
            EngineId::Claude,
            home.path(),
            SystemTime::UNIX_EPOCH,
            &mut |error| panic!("{error}"),
        )
        .unwrap()
    };
    let line = format!("{SONNET_TURN}\n");
    std::fs::write(&path, &line).unwrap();
    scan();
    let original = history.hourly_activity(EngineId::Claude, None, 0).unwrap();
    std::fs::write(&path, "").unwrap();
    scan();
    std::fs::write(&path, line.replace("msg_1", "msg_2")).unwrap();
    scan();
    scan();
    let after = history.hourly_activity(EngineId::Claude, None, 0).unwrap();
    let turns = after.values().sum::<f64>() / original.values().sum::<f64>();
    assert!((turns - 2.0).abs() < 1e-9);
}

#[test]
fn backfill_resumes_where_it_stopped_and_counts_each_turn_once() {
    let home = tempfile::tempdir().expect("temp home");
    let projects = home.path().join(".claude").join("projects").join("repo");
    std::fs::create_dir_all(&projects).expect("projects dir");
    let history = History::open(&home.path().join("history.sqlite3")).expect("open history");
    let since = SystemTime::UNIX_EPOCH;
    let mut errors = Vec::new();
    let mut run = |history: &History| {
        backfill(
            history,
            EngineId::Claude,
            home.path(),
            since,
            &mut |error| {
                errors.push(error.to_string());
            },
        )
        .expect("backfill stores")
    };
    let first = claude_turn("msg_a", "claude-opus-5-5", "2026-12-10T10:10:00Z");
    let second = claude_turn("msg_b", "claude-opus-5-5", "2026-12-10T10:20:00Z");

    let session = projects.join("one.jsonl");
    let mut file = std::fs::File::create(&session).expect("session log");
    writeln!(file, "{first}\n{first}").expect("write log");
    file.write_all(&second.as_bytes()[..40])
        .expect("write half a line");
    file.flush().expect("flush");
    assert_eq!(
        run(&history).turns,
        2,
        "the half-written line waits for its newline"
    );

    assert_eq!(run(&history).files, 0, "the partial line did not advance");
    file.write_all(&second.as_bytes()[40..])
        .expect("finish the line");
    writeln!(file).expect("end the line");
    file.flush().expect("flush");
    assert_eq!(
        run(&history).turns,
        1,
        "only the finished line is read again"
    );
    assert_eq!(run(&history).files, 0, "an unchanged log is skipped");

    std::fs::write(projects.join("fork.jsonl"), format!("{first}\n{second}\n"))
        .expect("forked log");
    run(&history);

    let activity = history
        .hourly_activity(EngineId::Claude, None, 0)
        .expect("load activity");
    let one_turn = match claude_line(&first) {
        LogLine::Turn { activity, .. } => activity.weight,
        LogLine::Other => panic!("the fixture is a turn"),
    };
    let hour = 1_796_897_400_000 / 3_600_000;
    assert_eq!(activity.keys().copied().collect::<Vec<_>>(), [hour]);
    assert!(
        (activity[&hour] / one_turn - 2.0).abs() < 1e-9,
        "two distinct turns, however many logs repeat them, got {}",
        activity[&hour] / one_turn
    );
    assert_eq!(
        history
            .hourly_activity(EngineId::Claude, Some("Sonnet"), 0)
            .expect("load scoped activity")
            .len(),
        0,
        "a Sonnet-only limit ignores Opus turns"
    );
    assert!(errors.is_empty(), "no log was unreadable: {errors:?}");
}

#[test]
fn a_truncate_to_zero_resets_the_cursor_before_the_next_same_size_turn() {
    let home = tempfile::tempdir().expect("create a home");
    let history = History::open(&home.path().join("history.sqlite3")).expect("open history");
    let projects = home.path().join(".claude/projects/repo");
    std::fs::create_dir_all(&projects).expect("make the project");
    let session = projects.join("session.jsonl");
    let scan = || {
        let batch = backfill(
            &history,
            EngineId::Claude,
            home.path(),
            SystemTime::UNIX_EPOCH,
            &mut |error| panic!("scan failed: {error}"),
        )
        .expect("store the batch");
        (batch.files, batch.turns)
    };
    for id in ["msg_a", "msg_b"] {
        let turn = claude_turn(id, "claude-opus-5-5", "2026-12-10T10:10:00Z");
        std::fs::write(&session, format!("{turn}\n")).expect("write turn");
        assert_eq!(scan(), (1, 1));
        assert_eq!(scan(), (0, 0));
        std::fs::write(&session, []).expect("truncate the log");
        assert_eq!(scan(), (1, 0));
        assert_eq!(scan(), (0, 0));
    }
}
