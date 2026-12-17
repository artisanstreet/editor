use artisan_api::{EngineId, ForecastBasis, UsageCadence, UsageForecast, UsageLimits, UsageWindow};
use editor_aqua::frame::limits::{Gauge, essentials, explanation, quick_view};
use editor_aqua::ui::hint_card::Phrase;

#[test]
fn account_quota_uses_one_relevant_subscription_window_per_engine() {
    let claude = usage(vec![
        window(UsageCadence::Session, None, 40.0),
        window(UsageCadence::Week, Some("Fable"), 80.0),
        window(UsageCadence::Week, None, 30.0),
    ]);
    let antigravity = usage(vec![
        window(UsageCadence::Session, Some("Claude and GPT models"), 50.0),
        window(UsageCadence::Week, Some("Gemini Models"), 23.0),
    ]);
    let opencode = usage(vec![window(UsageCadence::Month, None, 40.0)]);
    let quotas = quick_view([
        (EngineId::Antigravity, &antigravity),
        (EngineId::OpenCode, &opencode),
        (EngineId::Claude, &claude),
    ]);
    let shown = quotas
        .iter()
        .flat_map(|quota| match &quota.gauge {
            Gauge::Meters(meters) => meters
                .iter()
                .map(|meter| (meter.label.as_str(), meter.used_percent)),
            Gauge::Spend { .. } => panic!("account quick view included spend"),
        })
        .collect::<Vec<_>>();
    assert_eq!(shown, [("Weekly", 30.0), ("Gemini", 23.0)]);
}

fn window(cadence: UsageCadence, scope: Option<&str>, used_percent: f64) -> UsageWindow {
    UsageWindow {
        label: String::new(),
        cadence,
        scope: scope.map(str::to_owned),
        used_percent,
        resets_at: None,
        forecast: None,
    }
}

fn usage(windows: Vec<UsageWindow>) -> UsageLimits {
    UsageLimits {
        windows,
        spend: None,
        read_at: 0,
    }
}

fn limit(label: &str, used_percent: f64) -> (String, f64) {
    (label.to_owned(), used_percent)
}

fn shown(engine: EngineId, usage: &UsageLimits) -> Vec<(String, f64)> {
    essentials(engine, usage)
        .into_iter()
        .map(|limit| (limit.label, limit.used_percent))
        .collect()
}

#[test]
fn claude_shows_its_session_and_model_limits_but_not_the_all_models_week() {
    let limits = usage(vec![
        window(UsageCadence::Week, None, 40.0),
        window(UsageCadence::Week, Some("Fable"), 70.0),
        window(UsageCadence::Session, None, 12.0),
    ]);
    assert_eq!(
        shown(EngineId::Claude, &limits),
        vec![limit("Session", 12.0), limit("Fable", 70.0)]
    );
}

#[test]
fn claude_without_a_session_limit_falls_back_to_the_week() {
    let limits = usage(vec![
        window(UsageCadence::Week, Some("Fable"), 70.0),
        window(UsageCadence::Week, None, 40.0),
    ]);
    assert_eq!(
        shown(EngineId::Claude, &limits),
        vec![limit("Weekly", 40.0), limit("Fable", 70.0)]
    );
}

#[test]
fn codex_shows_only_its_shortest_limit() {
    let both = usage(vec![
        window(UsageCadence::Week, Some("codex"), 30.0),
        window(UsageCadence::Session, Some("codex"), 5.0),
    ]);
    assert_eq!(shown(EngineId::Codex, &both), vec![limit("Session", 5.0)]);
    let weekly = usage(vec![window(UsageCadence::Week, Some("codex"), 30.0)]);
    assert_eq!(shown(EngineId::Codex, &weekly), vec![limit("Weekly", 30.0)]);
}

#[test]
fn opencode_shows_its_session_and_unreadable_windows_are_skipped() {
    let limits = usage(vec![
        window(UsageCadence::Session, Some("OpenCode Go"), f64::NAN),
        window(UsageCadence::Month, Some("OpenCode Go"), 2.0),
        window(UsageCadence::Session, Some("OpenCode Go"), 8.0),
    ]);
    assert_eq!(
        shown(EngineId::OpenCode, &limits),
        vec![limit("Session", 8.0)]
    );
}

#[test]
fn account_usage_counts_down_to_the_reset_even_with_a_forecast() {
    for (cadence, word) in [
        (UsageCadence::Week, "weekly"),
        (UsageCadence::Month, "monthly"),
        (UsageCadence::Session, "session"),
    ] {
        let reset = 1_800_000_000_000;
        let mut report = window(cadence, None, 97.9);
        report.forecast = Some(UsageForecast::Lasts {
            basis: ForecastBasis::Pattern,
        });
        report.resets_at = Some(reset);
        let limits = quick_view([(EngineId::Claude, &usage(vec![report]))]);
        let Gauge::Meters(meters) = &limits[0].gauge else {
            panic!("missing usage meter")
        };
        let describe = |now| explanation(&meters[0], EngineId::Claude, now);
        let expected = [
            Phrase::Muted("You have used ".into()),
            Phrase::Strong("98%".into()),
            Phrase::Muted(format!(" of your {word} usage for Claude Code.")),
            Phrase::Muted(" It resets ".into()),
            Phrase::Strong("in 4 days and 18 hours".into()),
            Phrase::Muted(".".into()),
        ];
        assert_eq!(describe(reset - (4 * 24 + 18) * 3_600_000), expected);
        assert_eq!(describe(reset), expected[..3]);
    }
}
