use artisan_api::{Run, RunOutcome, RunState, RunStatus};
use serde_json::json;

fn stored(status: &str, error: Option<&str>, ended_at: Option<i64>) -> serde_json::Value {
    json!({
        "id": "r1",
        "thread_id": "t1",
        "engine": "claude",
        "model": null,
        "input_cutoff": 0,
        "status": status,
        "usage": { "input": 0, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": null, "context_used": null, "context_window": null, "cost_usd": null },
        "session_id": null,
        "error": error,
        "seq": 3,
        "started_at": 100,
        "ended_at": ended_at,
    })
}

#[test]
fn a_finished_run_keeps_its_outcome_error_and_ending_through_the_wire() {
    let mut record = stored("failed", Some("overloaded"), Some(250));
    record["config"] = json!({
        "engine": "claude",
        "options": { "arguments": ["a", "b"], "nested": { "key": "c" } },
    });
    record["model"] = json!("model-a");
    record["session_id"] = json!("session-\"1\"");
    record["seat"] = json!({"kind": "pooled", "account": "primary-alt"});
    record["continuation"] = json!("overloaded");
    let run: Run = serde_json::from_value(record).expect("a failed run");
    assert_eq!(
        run.state,
        RunState::Finished {
            outcome: RunOutcome::Failed,
            error: Some("overloaded".to_owned()),
            ended_at: 250,
        }
    );
    assert_eq!(run.status(), RunStatus::Failed);
    let encoded = serde_json::to_value(&run).expect("encode");
    assert_eq!(encoded["status"], "failed");
    assert_eq!(encoded["ended_at"], 250);
    assert_eq!(serde_json::from_value::<Run>(encoded).expect("decode"), run);
}

#[test]
fn a_finished_run_stored_without_an_ending_ends_when_it_started() {
    let run: Run = serde_json::from_value(stored("done", None, None)).expect("a done run");
    assert_eq!(run.ended_at(), Some(100));
}

#[test]
fn a_running_run_cannot_carry_an_ending_or_an_error() {
    let run: Run = serde_json::from_value(stored("running", None, None)).expect("a live run");
    assert!(run.is_live());
    assert_eq!(
        serde_json::to_value(&run).expect("encode")["ended_at"],
        json!(null)
    );
    serde_json::from_value::<Run>(stored("running", None, Some(250)))
        .expect_err("a live run has no ending");
    serde_json::from_value::<Run>(stored("running", Some("boom"), None))
        .expect_err("a live run has no error");
}

fn assert_omitted(value: &serde_json::Value, keys: &[&str]) {
    let object = value.as_object().expect("JSON object");
    for key in keys {
        assert!(
            !object.contains_key(*key),
            "default wire field {key} should be omitted"
        );
    }
}

#[test]
fn lean_wire_omits_default_fields_and_round_trips() {
    use artisan_api::{
        EngineConfig, EngineId, Item, ItemId, ItemKind, ProjectId, Status, Thread, ThreadId,
    };

    let thread = Thread {
        id: ThreadId::from("t1"),
        project_id: ProjectId::from("p1"),
        title: None,
        config: EngineConfig::new(EngineId::Claude),
        archived: false,
        read_seq: 5,
        marked_unread: false,
        activity_seq: 5,
        activity_at: 100,
        prompted_at: Some(100),
        settled_seq: 0,
        seq: 5,
        created_at: 100,
        updated_at: 100,
        parent_thread_id: None,
        spawned_by: None,
        parked_until: None,
        background_work: false,
        queued: Vec::new(),
    };
    let encoded_thread = serde_json::to_value(&thread).expect("encode thread");
    assert_omitted(
        &encoded_thread,
        &[
            "title",
            "archived",
            "marked_unread",
            "settled_seq",
            "parent_thread_id",
            "spawned_by",
            "parked_until",
        ],
    );
    assert_omitted(&encoded_thread["config"], &["model", "effort", "options"]);
    assert_eq!(
        serde_json::from_value::<Thread>(encoded_thread).expect("decode lean thread"),
        thread
    );

    let item = Item {
        id: ItemId::from("i1"),
        thread_id: ThreadId::from("t1"),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 10,
        updated_at: 10,
        kind: ItemKind::UserMessage {
            text: "hi".into(),
            images: Vec::new(),
            steer: false,
            from_agent: None,
            sender: None,
        },
    };
    let encoded_item = serde_json::to_value(&item).expect("encode item");
    assert_omitted(&encoded_item, &["run_id", "parent_id"]);
    assert_omitted(
        &encoded_item["kind"],
        &["images", "steer", "from_agent", "sender"],
    );
    assert_eq!(
        serde_json::from_value::<Item>(encoded_item).expect("decode lean item"),
        item
    );

    let run: Run = serde_json::from_value(stored("running", None, None)).expect("running run");
    let encoded_run = serde_json::to_value(&run).expect("encode run");
    assert_omitted(
        &encoded_run,
        &["model", "config", "session_id", "error", "ended_at"],
    );
    assert_omitted(
        &encoded_run["usage"],
        &["cache_write", "context_used", "context_window", "cost_usd"],
    );
    assert_eq!(
        serde_json::from_value::<Run>(encoded_run).expect("decode lean run"),
        run
    );
}

#[test]
fn usage_omits_absent_cache_ttl_and_round_trips_present_ttl() {
    let legacy: Run =
        serde_json::from_value(stored("done", None, Some(250))).expect("legacy run without ttl");
    assert_eq!(legacy.usage.cache_ttl_seconds, None);
    let legacy_wire = serde_json::to_value(&legacy).expect("encode legacy");
    assert!(legacy_wire["usage"].get("cache_ttl_seconds").is_none());

    let mut with_ttl = legacy;
    with_ttl.usage.cache_ttl_seconds = Some(300);
    let encoded = serde_json::to_value(&with_ttl).expect("encode with ttl");
    assert_eq!(encoded["usage"]["cache_ttl_seconds"], json!(300));
    let decoded: Run = serde_json::from_value(encoded).expect("decode with ttl");
    assert_eq!(decoded.usage.cache_ttl_seconds, Some(300));
}
