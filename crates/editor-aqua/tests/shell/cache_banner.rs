use artisan_api::{EngineId, Run, RunId, RunOutcome, RunState, ThreadId, Timestamp, Usage};
use editor_aqua::core::HostId;
use editor_aqua::shell::cache_banner::{
    self, CacheState, DEFAULT_TTL_SECONDS, ExpiryCheck, MIN_CONTEXT_TOKENS,
};
use std::time::Duration;

fn run(
    engine: EngineId,
    state: RunState,
    context_used: Option<u64>,
    cache_ttl_seconds: Option<u64>,
) -> Run {
    Run {
        config: None,
        id: RunId("run-1".into()),
        thread_id: ThreadId("thread-1".into()),
        engine,
        model: Some("model-1".into()),
        input_cutoff: 0,
        state,
        usage: Usage {
            context_used,
            cache_ttl_seconds,
            ..Usage::default()
        },
        session_id: Some("session-1".into()),
        seq: 1,
        started_at: 1_000_000,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

fn finished(ended_at: Timestamp) -> RunState {
    RunState::Finished {
        outcome: RunOutcome::Done,
        error: None,
        ended_at,
    }
}

#[test]
fn banner_only_applies_to_finished_runs_at_or_above_threshold() {
    let running = run(
        EngineId::Claude,
        RunState::Running,
        Some(200_000),
        Some(300),
    );
    assert_eq!(
        cache_banner::state(&running, 9_000_000),
        CacheState::NotApplicable
    );

    let small = run(
        EngineId::Claude,
        finished(1_000_000),
        Some(MIN_CONTEXT_TOKENS - 1),
        Some(300),
    );
    assert_eq!(
        cache_banner::state(&small, 9_000_000),
        CacheState::NotApplicable
    );

    let unknown_context = run(EngineId::Codex, finished(1_000_000), None, None);
    assert_eq!(
        cache_banner::state(&unknown_context, 9_000_000),
        CacheState::NotApplicable
    );
}

#[test]
fn claude_exact_ttl_and_default_one_hour_expiry_boundaries() {
    let ended_at = 10_000_000;
    let claude_5m = run(
        EngineId::Claude,
        finished(ended_at),
        Some(150_000),
        Some(300),
    );
    assert_eq!(
        cache_banner::state(&claude_5m, ended_at + 299_999),
        CacheState::Warm {
            expires_at: ended_at + 300_000,
        }
    );
    assert_eq!(
        cache_banner::state(&claude_5m, ended_at + 300_000),
        CacheState::Cold {
            context_tokens: 150_000,
        }
    );

    let claude_hourly = run(
        EngineId::Claude,
        finished(ended_at),
        Some(226_884),
        Some(3_600),
    );
    assert_eq!(
        cache_banner::state(&claude_hourly, ended_at + 3_599_999),
        CacheState::Warm {
            expires_at: ended_at + 3_600_000,
        }
    );
    assert_eq!(
        cache_banner::state(&claude_hourly, ended_at + 3_600_000),
        CacheState::Cold {
            context_tokens: 226_884,
        }
    );

    for engine in [
        EngineId::Claude,
        EngineId::Codex,
        EngineId::Antigravity,
        EngineId::OpenCode,
    ] {
        let fallback = run(engine, finished(ended_at), Some(MIN_CONTEXT_TOKENS), None);
        let ttl_ms = i64::try_from(DEFAULT_TTL_SECONDS).unwrap() * 1_000;
        assert_eq!(
            cache_banner::state(&fallback, ended_at + ttl_ms - 1),
            CacheState::Warm {
                expires_at: ended_at + ttl_ms,
            }
        );
        assert_eq!(
            cache_banner::state(&fallback, ended_at + ttl_ms),
            CacheState::Cold {
                context_tokens: MIN_CONTEXT_TOKENS,
            }
        );
    }
}

#[test]
fn expiry_watch_schedules_while_warm_and_fires_once_when_crossing_deadline() {
    let host = HostId("host-1".into());
    let thread = ThreadId("thread-1".into());
    let ended_at = 1_000_000;
    let active = run(
        EngineId::Claude,
        finished(ended_at),
        Some(200_000),
        Some(300),
    );
    let mut watch = None;

    assert_eq!(
        cache_banner::sync_watch(&mut watch, &host, &thread, Some(&active), ended_at + 50_000),
        ExpiryCheck::Schedule(Duration::from_secs(250))
    );
    assert_eq!(
        cache_banner::sync_watch(
            &mut watch,
            &host,
            &thread,
            Some(&active),
            ended_at + 300_000
        ),
        ExpiryCheck::Expired
    );
    assert_eq!(
        cache_banner::sync_watch(
            &mut watch,
            &host,
            &thread,
            Some(&active),
            ended_at + 301_000
        ),
        ExpiryCheck::Idle
    );

    let mut fresh_watch = None;
    assert_eq!(
        cache_banner::sync_watch(
            &mut fresh_watch,
            &host,
            &thread,
            Some(&active),
            ended_at + 500_000
        ),
        ExpiryCheck::Idle
    );
}

#[test]
fn token_formatting_matches_banner_copy() {
    assert_eq!(cache_banner::token_count(100_000), "100K");
    assert_eq!(cache_banner::token_count(226_884), "227K");
    assert_eq!(cache_banner::token_count(999_499), "999K");
    assert_eq!(cache_banner::token_count(999_500), "1M");
    assert_eq!(cache_banner::token_count(1_240_000), "1.2M");
    assert_eq!(
        cache_banner::body(226_884),
        "Sending another message to this thread will cost you 227K tokens. Start a new thread instead."
    );
}
