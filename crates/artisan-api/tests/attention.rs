use artisan_api::daemon::{HOUR, Profile};
use artisan_api::{
    AttentionPolicy, AttentionReason, EngineConfig, EngineId, ProjectId, RunOutcome, Thread,
    ThreadId,
};

fn thread(project: &ProjectId, id: ThreadId) -> Thread {
    Thread {
        id,
        project_id: project.clone(),
        title: None,
        config: EngineConfig::new(EngineId::Claude),
        activity_seq: 2,
        activity_at: 23 * HOUR,
        read_seq: 1,
        marked_unread: false,
        settled_seq: 0,
        seq: 2,
        created_at: 0,
        updated_at: 0,
        archived: false,
        parent_thread_id: None,
        spawned_by: None,
        parked_until: None,
        background_work: false,
        prompted_at: None,
        queued: Vec::new(),
    }
}

fn profile(value: &serde_json::Value) -> Profile {
    Profile::read(Some(value)).expect("a valid profile")
}

const FINISHED: AttentionReason = AttentionReason::Stopped(RunOutcome::Done);

#[test]
fn quiet_hours_and_mutes_silence_the_assistant_but_never_its_questions() {
    let project = ProjectId("project".into());
    let conversation = thread(&project, project.conversation());
    let ordinary = thread(&project, ThreadId("thread".into()));
    for (settings, finished) in [
        (serde_json::json!({}), true),
        (serde_json::json!({"notifications": false}), false),
        (
            serde_json::json!({"quiet": {"start_utc": 22, "end_utc": 7}}),
            false,
        ),
        (
            serde_json::json!({"quiet": {"start_utc": 7, "end_utc": 22}}),
            true,
        ),
        (
            serde_json::json!({"projects": {"project": {"notifications": false}}}),
            false,
        ),
        (
            serde_json::json!({
                "notifications": false,
                "projects": {"project": {"notifications": true}}
            }),
            true,
        ),
    ] {
        let assistant = profile(&settings);
        let policy = AttentionPolicy {
            assistant: Some(&assistant),
            continues_after_restart: true,
        };
        assert_eq!(
            policy.notifies(&conversation, FINISHED),
            finished,
            "{settings}"
        );
        assert!(policy.notifies(&conversation, AttentionReason::Question));
        assert!(policy.notifies(&ordinary, FINISHED), "{settings}");
    }
}

#[test]
fn a_stop_that_forge_resumes_or_that_belongs_to_another_thread_stays_silent() {
    let project = ProjectId("project".into());
    let idle = thread(&project, ThreadId("thread".into()));
    let policy = |continues_after_restart| AttentionPolicy {
        assistant: None,
        continues_after_restart,
    };
    let interrupted = AttentionReason::Stopped(RunOutcome::Interrupted);
    assert!(!policy(true).notifies(&idle, interrupted));
    assert!(policy(false).notifies(&idle, interrupted));
    assert!(!policy(false).notifies(&idle, AttentionReason::Stopped(RunOutcome::Cancelled)));
    let parked = Thread {
        parked_until: Some(1),
        ..idle.clone()
    };
    let working = Thread {
        background_work: true,
        ..idle.clone()
    };
    for thread in [&parked, &working] {
        assert!(!policy(false).notifies(thread, FINISHED));
        assert!(policy(false).notifies(thread, AttentionReason::Question));
    }
    let archived = Thread {
        archived: true,
        ..idle.clone()
    };
    let child = Thread {
        parent_thread_id: Some(ThreadId("parent".into())),
        ..idle
    };
    let disabled_assistant = thread(&project, project.conversation());
    for thread in [&archived, &child, &disabled_assistant] {
        assert!(!policy(false).notifies(thread, AttentionReason::Question));
    }
}
