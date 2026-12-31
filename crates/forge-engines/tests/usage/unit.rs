use super::*;
#[cfg(unix)]
#[cfg(unix)]
use std::sync::Arc;

const NOW: Timestamp = 1_791_709_200_000;

#[test]
fn session_pace_uses_the_full_last_hour_of_the_same_reset() {
    use artisan_api::{ForecastBasis, ForecastLatest};
    use forecast::HOUR;

    let home = tempfile::tempdir().unwrap();
    let forecaster = Forecaster::open(&home.path().join("usage.sqlite3")).unwrap();
    let reset = NOW + 2 * HOUR;
    let sample = |offset, used_percent, resets_at| UsageLimits {
        windows: vec![UsageWindow {
            label: "Session".to_owned(),
            cadence: UsageCadence::Session,
            scope: None,
            used_percent,
            resets_at: Some(resets_at),
            forecast: None,
        }],
        spend: None,
        read_at: NOW + offset,
    };
    for prior in [
        sample(-HOUR - 1, 0.0, reset),
        sample(-HOUR, 20.0, reset),
        sample(-HOUR / 3, 55.0, reset),
        sample(-HOUR / 6, 10.0, reset + HOUR),
        sample(HOUR / 6, 90.0, reset),
    ] {
        forecaster.forecast(EngineId::Claude, &prior, NOW).unwrap();
    }
    let predictions = forecaster
        .forecast(EngineId::Claude, &sample(0, 60.0, reset), NOW)
        .unwrap();

    assert_eq!(
        predictions,
        [Some(UsageForecast::RunsOut {
            basis: ForecastBasis::Pace,
            likely: NOW + HOUR,
            earliest: NOW + HOUR,
            latest: ForecastLatest::RunsOut(NOW + HOUR),
        })]
    );
}

#[test]
fn forecasts_share_general_activity_and_keep_other_models_separate_after_backfill() {
    use forecast::HOUR;

    let home = tempfile::tempdir().unwrap();
    let forecaster = Forecaster::open(&home.path().join("usage.sqlite3")).unwrap();
    let window = |cadence, scope: Option<&str>| UsageWindow {
        label: format!("{cadence:?} {scope:?}"),
        cadence,
        scope: scope.map(str::to_owned),
        used_percent: 30.0,
        resets_at: Some(NOW + HOUR),
        forecast: None,
    };
    let limits = UsageLimits {
        windows: vec![
            window(UsageCadence::Session, None),
            window(UsageCadence::Week, Some("Opus")),
            window(UsageCadence::Week, None),
        ],
        spend: None,
        read_at: NOW,
    };
    let predict = || forecaster.forecast(EngineId::Claude, &limits, NOW).unwrap();
    assert_eq!(predict(), [None, None, None]);
    let turn = history::Activity {
        id: "turn".into(),
        at: NOW - HOUR,
        model: "claude-sonnet".into(),
        weight: 1.0,
    };
    forecaster
        .history
        .record_scans(
            EngineId::Claude,
            &[history::ScannedLog {
                path: home.path().join("session.jsonl"),
                offset: 1,
                activity: vec![turn],
                readings: Vec::new(),
            }],
        )
        .unwrap();
    assert!(matches!(predict().as_slice(), [Some(_), None, Some(_)]));
}

#[test]
fn claude_usage_text_becomes_windows() {
    let result = "You are currently using your subscription to power your Claude Code usage\n\nCurrent session: 3% used · resets Oct 11, 11:49am (UTC)\nCurrent week (all models): 34% used · resets Oct 13, 9:59pm (UTC)\nCurrent week (Fable): 0% used · resets Oct 13, 10pm (UTC)\n\nWhat's contributing to your limits usage?\nLast 24h · 3375 requests · 21 sessions\n  62% of your usage came from subagent-heavy sessions\n";
    insta::assert_debug_snapshot!(parse_claude_usage(result, NOW));
}

#[test]
fn claude_resets_keep_their_date_across_new_year() {
    let at = |year, month, day, hour| {
        chrono::NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis()
    };
    let now = at(2026, 12, 29, 22);
    for (line, expected) in [
        ("resets Jan 5, 2027, 10pm (UTC)", at(2027, 1, 5, 22)),
        ("resets Jan 5, 10pm (UTC)", at(2027, 1, 5, 22)),
        ("resets Dec 31, 10pm (UTC)", at(2026, 12, 31, 22)),
    ] {
        assert_eq!(claude_reset(line, now), Some(expected), "{line}");
    }
}

#[tokio::test(start_paused = true)]
async fn usage_is_read_again_as_soon_as_a_window_resets_and_until_the_new_one_shows() {
    let ttl = Duration::from_mins(5);
    let second = 1_000;
    let wait = |resets_at: Timestamp, failed| {
        let last = Last {
            good: Some(Reading {
                limits: UsageLimits {
                    windows: vec![UsageWindow {
                        label: "Week".to_owned(),
                        cadence: UsageCadence::Week,
                        scope: None,
                        used_percent: 94.0,
                        resets_at: Some(resets_at),
                        forecast: None,
                    }],
                    spend: None,
                    read_at: NOW,
                },
                plan: None,
            }),
            attempt: Some(Attempt {
                ended: Instant::now(),
                ended_at: NOW,
                failed,
            }),
        };
        last.due_at(ttl) - Instant::now()
    };
    for (resets_at, failed, expected, why) in [
        (
            NOW + 3_600 * second,
            false,
            ttl,
            "a distant reset keeps the usual pace",
        ),
        (
            NOW + 30 * second,
            false,
            Duration::from_secs(35),
            "a reset pulls the read forward",
        ),
        (
            NOW + 30 * second,
            true,
            Duration::from_secs(35),
            "a failed read still catches the reset",
        ),
        (
            NOW - second,
            false,
            RETRY_AFTER,
            "the old window is still reported",
        ),
        (
            NOW - 7_200 * second,
            false,
            ttl,
            "a window that never renews stops hurrying",
        ),
    ] {
        assert_eq!(wait(resets_at, failed), expected, "{why}");
    }
}

#[test]
fn codex_rate_limits_become_windows() {
    let recorded = json!({
        "rateLimits": { "limitId": "codex", "limitName": null, "primary": { "usedPercent": 2, "windowDurationMins": 10080, "resetsAt": 1_792_296_124 }, "secondary": null },
        "rateLimitsByLimitId": { "codex": { "limitId": "codex", "limitName": null, "primary": { "usedPercent": 2, "windowDurationMins": 10080, "resetsAt": 1_792_296_124 }, "secondary": null } }
    });
    let two_slots = json!({
        "rateLimitsByLimitId": { "codex": { "limitName": "GPT-5", "primary": { "usedPercent": 42.5, "windowDurationMins": 300, "resetsAt": 1_791_720_000 }, "secondary": { "usedPercent": 150.0, "windowDurationMins": 10080 } } }
    });
    insta::assert_debug_snapshot!((
        parse_codex_limits(&recorded),
        parse_codex_limits(&two_slots)
    ));
}

#[test]
fn codex_rate_limits_name_the_chatgpt_plan_from_the_backend() {
    let pro = json!({
        "rateLimits": { "limitId": "codex", "planType": "prolite", "primary": null },
        "rateLimitsByLimitId": { "codex": { "limitId": "codex", "planType": "prolite" } }
    });
    let bucketed = json!({ "rateLimitsByLimitId": { "codex": { "planType": "promax" } } });
    let unknown = json!({ "rateLimits": { "planType": "unknown" } });
    assert_eq!(
        [&pro, &bucketed, &unknown].map(parse_codex_plan),
        [
            Some(PlanReading::Known {
                plan: Plan::ChatgptPro100
            }),
            Some(PlanReading::Known {
                plan: Plan::ChatgptPro500
            }),
            Some(PlanReading::Unrecognised {
                raw: "unknown".to_owned()
            })
        ]
    );
}

#[test]
fn opencode_go_usage_becomes_three_windows() {
    let recorded = json!({"usage":{"rolling":{"status":"ok","percent":0,"resetsAt":"2026-10-21T12:51:10.000Z"},"weekly":{"status":"ok","percent":0,"resetsAt":"2026-10-26T00:00:00.000Z"},"monthly":{"status":"ok","percent":25,"resetsAt":"2026-11-02T21:57:01.000Z"}}});
    let windows = parse_go_usage(&recorded);
    assert_eq!(
        windows
            .iter()
            .map(|window| (window.cadence, window.used_percent, window.resets_at))
            .collect::<Vec<_>>(),
        [
            (UsageCadence::Session, 0.0, Some(1_792_587_070_000)),
            (UsageCadence::Week, 0.0, Some(1_792_972_800_000)),
            (UsageCadence::Month, 25.0, Some(1_793_656_621_000)),
        ]
    );
    let limited =
        json!({"usage":{"rolling":{"status":"rate-limited","percent":97,"resetsAt":null}}});
    assert!(
        (parse_go_usage(&limited)[0].used_percent - 100.0).abs() < f64::EPSILON,
        "rate-limited usage reads as 100%"
    );
}

#[test]
fn console_accounts_without_go_read_as_zen_and_other_refusals_stay_errors() {
    let refused =
        br#"{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}"#;
    assert!(matches!(
        go_answer(reqwest::StatusCode::FORBIDDEN, refused),
        Ok(Go::Unsubscribed)
    ));
    let subscribed = br#"{"usage":{"weekly":{"status":"ok","percent":10,"resetsAt":null}}}"#;
    assert!(matches!(
        go_answer(reqwest::StatusCode::OK, subscribed),
        Ok(Go::Subscribed(windows)) if windows.len() == 1
    ));
    assert!(matches!(
        go_answer(reqwest::StatusCode::FORBIDDEN, b"<html>denied</html>"),
        Err(ReadGoUsageError::Status { .. })
    ));
    assert!(matches!(
        go_answer(
            reqwest::StatusCode::BAD_GATEWAY,
            b"<html>bad gateway</html>"
        ),
        Err(ReadGoUsageError::Status { .. })
    ));
}

#[test]
fn a_go_key_wins_and_an_expired_console_sign_in_reads_nothing() {
    let console = |expires: i64| json!({"integrationID":"opencode","active":true,"value":{"type":"oauth","access":"console","expires":expires,"metadata":{"orgID":"org"}}});
    let go = json!({"integrationID":"opencode-go","active":true,"value":{"type":"key","key":"go"}});
    assert_eq!(
        go_credential(&json!({"data":[console(NOW + 1), go]}), NOW),
        Some(("go".to_owned(), None))
    );
    assert_eq!(
        go_credential(&json!([console(NOW + 1)]), NOW),
        Some(("console".to_owned(), Some("org".to_owned())))
    );
    assert_eq!(go_credential(&json!([console(NOW - 1)]), NOW), None);
}

#[test]
fn opencode_spend_sums_variants_costliest_first() {
    let models = json!([
        {"model":{"id":"minimax-m3.1-flash-free","providerID":"opencode-go","variant":"high"},"tokens":{"input":1_623_901,"output":54_112,"reasoning":78_255,"cache":{"read":71_616_226,"write":0}},"cost":0},
        {"model":{"id":"glm-5.2","providerID":"opencode-go"},"tokens":{"input":10,"output":5,"reasoning":0,"cache":{"read":0,"write":0}},"cost":0.42},
        {"model":{"id":"minimax-m3.1-flash-free","providerID":"opencode-go","variant":"max"},"tokens":{"input":374_992,"output":54_446,"reasoning":109_314,"cache":{"read":54_992_977,"write":0}},"cost":0}
    ]);
    let lines = spend_by_model(models.as_array().unwrap());
    assert_eq!(
        lines
            .iter()
            .map(|line| (line.label.as_str(), line.cost_usd, line.tokens))
            .collect::<Vec<_>>(),
        [
            ("glm-5.2", 0.42, 15),
            ("minimax-m3.1-flash-free", 0.0, 2_295_020),
        ]
    );
}

#[cfg(unix)]
fn gated_usage_cli(home: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let binary = home.join("fake-usage");
    std::fs::write(&binary, r#"#!/bin/sh
percentage=$(cat "$PWD/percentage")
printf 'probe\n' >> "$PWD/calls"
touch "$PWD/started"
while [ ! -e "$PWD/release" ]; do sleep 0.01; done
printf '{"result":"Current week (all models): %s%% used · resets Oct 13, 9:59pm (UTC)"}\n' "$percentage"
"#).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(home.join("percentage"), "34").unwrap();
    binary
}

#[cfg(unix)]
async fn wait_for_usage_probe(home: &Path) {
    let started = home.join("started");
    test_support::wait::eventually(
        "the usage probe to start",
        test_support::wait::LIVENESS,
        || std::future::ready(started.exists()),
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn an_invalidated_old_account_read_cannot_repopulate_usage() {
    let directory = tempfile::tempdir().unwrap();
    let binary = gated_usage_cli(directory.path());
    let cache = Arc::new(UsageCache::new(Duration::from_secs(300)));
    let owner = Arc::clone(&cache);
    let home = directory.path().to_owned();
    let old_binary = binary.clone();
    let old_read =
        tokio::spawn(async move { owner.read(EngineId::Claude, &old_binary, &home, true).await });
    wait_for_usage_probe(directory.path()).await;
    cache.invalidate(EngineId::Claude);
    std::fs::write(directory.path().join("percentage"), "15").unwrap();
    std::fs::write(directory.path().join("release"), "").unwrap();
    assert!(old_read.await.unwrap().is_none());
    assert!(cache.cached(EngineId::Claude).is_none());
    let current = cache
        .read(EngineId::Claude, &binary, directory.path(), true)
        .await
        .unwrap();
    assert_eq!(current.windows[0].used_percent, 15.0);
}

#[cfg(unix)]
#[tokio::test]
async fn overlapping_forced_usage_reads_share_the_same_probe() {
    let directory = tempfile::tempdir().unwrap();
    let binary = gated_usage_cli(directory.path());
    let cache = Arc::new(UsageCache::new(Duration::from_secs(300)));
    let owner = Arc::clone(&cache);
    let home = directory.path().to_owned();
    let first_binary = binary.clone();
    let first = tokio::spawn(async move {
        owner
            .read(EngineId::Claude, &first_binary, &home, true)
            .await
    });
    wait_for_usage_probe(directory.path()).await;
    let owner = Arc::clone(&cache);
    let home = directory.path().to_owned();
    let (started, waiting) = tokio::sync::oneshot::channel();
    let second = tokio::spawn(async move {
        let _peer_gone = started.send(());
        owner.read(EngineId::Claude, &binary, &home, true).await
    });
    waiting.await.unwrap();
    std::fs::write(directory.path().join("release"), "").unwrap();
    assert_eq!(first.await.unwrap(), second.await.unwrap());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_read_keeps_the_last_good_one() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::Builder::new()
        .prefix("Claude home ")
        .tempdir()
        .unwrap();
    let fail = dir.path().join("fail");
    let binary = dir.path().join("claude");
    let result = "Current week (all models): 34% used · resets Oct 13, 9:59pm (UTC)";
    std::fs::write(
        &binary,
        format!(
            "#!/bin/sh\nif [ -e fail ]; then : > failed; exit 1; fi\necho '{{\"result\":\"{result}\"}}'\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cache = UsageCache::new(Duration::from_secs(300));
    let read = |force| cache.read(EngineId::Claude, &binary, dir.path(), force);
    let good = read(true).await.expect("the first read");
    std::fs::write(&fail, "").unwrap();
    let after = read(true).await;
    assert!(
        dir.path().join("failed").exists(),
        "the second CLI call took its error path"
    );
    assert_eq!(
        after.as_ref(),
        Some(&good),
        "a failed read dropped the last good one"
    );
}

#[test]
fn agy_usage_groups_become_windows_and_untouched_buckets_have_no_reset() {
    let printed = br#"{"conversation_id":"","status":"SUCCESS","response":"","command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.75,"reset_time":"2026-12-08T10:38:53Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","reset_time":"2026-12-03T01:43:50Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
    let windows = antigravity::parse_usage(printed).unwrap();
    let shown: Vec<_> = windows
        .iter()
        .map(|window| {
            (
                window.label.as_str(),
                window.cadence,
                window.scope.as_deref(),
                window.used_percent,
                window.resets_at,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                "Weekly",
                UsageCadence::Week,
                Some("Gemini Models"),
                25.0,
                Some(1_796_726_333_000)
            ),
            (
                "5 hours",
                UsageCadence::Session,
                Some("Gemini Models"),
                100.0,
                Some(1_796_262_230_000)
            ),
            (
                "Weekly",
                UsageCadence::Week,
                Some("Claude and GPT models"),
                0.0,
                None
            ),
        ],
        "a bucket without remaining_fraction has none left, and an epoch reset means the window never started"
    );
}

#[test]
fn antigravity_plan_is_the_paid_tier_over_the_free_one() {
    let pro = br#"{"currentTier":{"id":"free-tier","name":"Antigravity"},"allowedTiers":[{"id":"free-tier","name":"Antigravity","isDefault":true},{"id":"standard-tier","name":"Antigravity"}],"gcpManaged":false,"paidTier":{"id":"g1-pro-tier","name":"Google AI Pro","upgradeButtonText":"Upgrade to AI Ultra"}}"#;
    let ultra = br#"{"currentTier":{"id":"free-tier","name":"Antigravity"},"paidTier":{"id":"g1-ultra-tier","name":"Google AI Ultra"}}"#;
    let free = br#"{"currentTier":{"id":"free-tier","name":"Antigravity"},"allowedTiers":[]}"#;
    let unknown = br#"{"currentTier":{"id":"standard-tier","name":"Antigravity"}}"#;
    assert_eq!(
        antigravity::parse_plan(pro).unwrap(),
        Some(PlanReading::Known {
            plan: Plan::GooglePro
        })
    );
    assert_eq!(
        antigravity::parse_plan(ultra).unwrap(),
        Some(PlanReading::Known {
            plan: Plan::GoogleUltra
        })
    );
    assert_eq!(
        antigravity::parse_plan(free).unwrap(),
        Some(PlanReading::Known {
            plan: Plan::GoogleFree
        })
    );
    assert_eq!(
        antigravity::parse_plan(unknown).unwrap(),
        Some(PlanReading::Unrecognised {
            raw: "standard-tier".to_owned()
        })
    );
}
