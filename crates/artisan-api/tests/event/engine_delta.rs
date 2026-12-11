use super::*;
#[test]
fn install_delta_wire_does_not_repeat_catalog_or_account_fields() {
    let event = Event::EngineInstall {
        engine: crate::EngineId::Codex,
        install: crate::InstallState::Downloading {
            version: "1.2.3".into(),
            received: 1024,
            total: Some(2048),
        },
        revision: None,
    };
    let wire = serde_json::to_value(&event).unwrap();
    assert_eq!(wire["type"], "engine_install");
    assert_eq!(wire.as_object().unwrap().len(), 3);
    assert!(wire.get("models").is_none() && wire.get("status").is_none());
    let replay: Event = serde_json::from_value(wire).unwrap();
    assert_eq!(event, replay);
}

#[test]
fn engine_delta_events_round_trip_without_repeating_catalog_fields() {
    let cases = [
        (
            Event::EngineUsage {
                engine: crate::EngineId::Claude,
                usage: Some(crate::UsageLimits {
                    windows: vec![crate::UsageWindow {
                        label: "5h".into(),
                        cadence: crate::UsageCadence::Session,
                        scope: None,
                        used_percent: 42.0,
                        resets_at: None,
                        forecast: None,
                    }],
                    spend: None,
                    read_at: 1000,
                }),
                revision: Some(7),
            },
            "engine_usage",
        ),
        (
            Event::EngineDiscovery {
                engine: crate::EngineId::Codex,
                discovery: crate::DiscoveryState::Refreshing {
                    last_success_at: Some(900),
                },
                revision: Some(8),
            },
            "engine_discovery",
        ),
        (
            Event::EngineSignIn {
                engine: crate::EngineId::OpenCode,
                sign_in: crate::SignInState::SignedIn {
                    account: Some("me@example.com".into()),
                    plan: None,
                },
                revision: Some(9),
            },
            "engine_sign_in",
        ),
    ];
    for (event, expected_type) in cases {
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["type"], expected_type);
        assert!(wire.get("models").is_none() && wire.get("commands").is_none());
        let replay: Event = serde_json::from_value(wire).unwrap();
        assert_eq!(event, replay);
    }
}

#[test]
fn run_usage_delta_omits_zero_counters_and_round_trips() {
    let event = Event::RunUsage {
        id: RunId::from("run_1"),
        thread_id: ThreadId::from("thr_1"),
        usage: crate::Usage {
            input: 1200,
            output: 340,
            reasoning: 0,
            cache_read: 0,
            cache_write: None,
            cache_ttl_seconds: None,
            context_used: Some(1540),
            context_window: Some(200_000),
            cost_usd: None,
        },
    };
    let wire = serde_json::to_value(&event).unwrap();
    assert_eq!(wire["type"], "run_usage");
    assert!(wire["usage"].get("reasoning").is_none());
    assert!(wire["usage"].get("cache_read").is_none());
    assert!(wire.get("config").is_none() && wire.get("session_id").is_none());
    let replay: Event = serde_json::from_value(wire).unwrap();
    assert_eq!(event, replay);
}
