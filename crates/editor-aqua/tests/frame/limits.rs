use artisan_api::{
    EngineId, ForecastBasis, ForecastLatest, UsageCadence, UsageForecast, UsageLimits, UsageWindow,
};
use editor_aqua::frame::limits::{Limit, Outlook, essentials, explanation, outlook};
use editor_aqua::ui::hint_card::Phrase;

#[test]
fn account_quota_uses_one_relevant_subscription_window_per_engine() {
    use editor_aqua::ui::chrome::limits::{Gauge, quick_view};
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

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

fn weekly(used_percent: f64, resets_at: Option<i64>) -> Limit {
    Limit {
        label: "Weekly".to_owned(),
        cadence: UsageCadence::Week,
        scope: None,
        used_percent,
        resets_at,
        forecast: None,
        accounts: editor_aqua::frame::limits::Accounts::One,
    }
}

fn sentence(limit: &Limit, outlook: Outlook) -> String {
    explanation(limit, outlook, |at| format!("at {at}"))
        .into_iter()
        .map(|phrase| match phrase {
            Phrase::Muted(words) | Phrase::Strong(words) => words,
        })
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

fn forecast(limit: Limit, forecast: UsageForecast) -> Limit {
    Limit {
        forecast: Some(forecast),
        ..limit
    }
}

#[test]
fn a_pattern_forecast_names_the_likely_time_and_its_range() {
    let now = 10 * DAY;
    let limit = forecast(
        weekly(29.0, Some(now + 5 * DAY)),
        UsageForecast::RunsOut {
            basis: ForecastBasis::Pattern,
            likely: now + 31 * HOUR,
            earliest: now + 27 * HOUR,
            latest: ForecastLatest::RunsOut(now + 47 * HOUR),
        },
    );
    let outlook = outlook(&limit, now);
    assert_eq!(
        sentence(&limit, outlook),
        format!(
            "You have used up 29% of your weekly usage. Going by how you usually work, you'll likely run out at {} (earliest at {}, latest at {}).",
            now + 31 * HOUR,
            now + 27 * HOUR,
            now + 47 * HOUR
        )
    );
}

#[test]
fn a_forecast_that_may_last_says_a_lighter_week_could_reach_the_reset() {
    let now = 10 * DAY;
    let limit = forecast(
        weekly(29.0, Some(now + 5 * DAY)),
        UsageForecast::RunsOut {
            basis: ForecastBasis::Pattern,
            likely: now + 31 * HOUR,
            earliest: now + 31 * HOUR,
            latest: ForecastLatest::RunsOut(now + 6 * DAY),
        },
    );
    assert_eq!(
        sentence(&limit, outlook(&limit, now)),
        format!(
            "You have used up 29% of your weekly usage. Going by how you usually work, you'll likely run out at {}. A lighter week could last until it resets.",
            now + 31 * HOUR
        ),
        "a latest time past the reset means the limit may last"
    );
}

#[test]
fn a_pace_forecast_says_it_follows_the_current_pace() {
    let now = 10 * DAY;
    let reset = now + 2 * DAY;
    let runs_out = forecast(
        weekly(50.0, Some(reset)),
        UsageForecast::RunsOut {
            basis: ForecastBasis::Pace,
            likely: now + DAY,
            earliest: now + DAY,
            latest: ForecastLatest::RunsOut(now + DAY),
        },
    );
    assert_eq!(
        sentence(&runs_out, outlook(&runs_out, now)),
        format!(
            "You have used up 50% of your weekly usage. At your current pace you'll run out at {}.",
            now + DAY
        )
    );
    let lasts = forecast(
        weekly(10.0, Some(reset)),
        UsageForecast::Lasts {
            basis: ForecastBasis::Pace,
        },
    );
    assert_eq!(
        sentence(&lasts, outlook(&lasts, now)),
        format!(
            "You have used up 10% of your weekly usage. At your current pace it will last until it resets at {reset}."
        )
    );
}

#[test]
fn without_a_forecast_the_card_only_says_when_it_resets() {
    let now = 10 * DAY;
    let reset = now + 2 * DAY;
    let limit = weekly(30.0, Some(reset));
    assert_eq!(outlook(&limit, now), Outlook::Resets(reset));
    assert_eq!(
        sentence(&limit, outlook(&limit, now)),
        format!("You have used up 30% of your weekly usage. It resets at {reset}.")
    );
}

#[test]
fn a_spent_or_unscheduled_limit_says_no_projection() {
    let now = 10 * DAY;
    let spent = forecast(
        weekly(100.0, Some(now + DAY)),
        UsageForecast::Lasts {
            basis: ForecastBasis::Pattern,
        },
    );
    assert_eq!(outlook(&spent, now), Outlook::Resets(now + DAY));
    assert_eq!(outlook(&weekly(40.0, None), now), Outlook::Unknown);
    assert_eq!(
        outlook(&weekly(40.0, Some(now - HOUR)), now),
        Outlook::Unknown
    );
}

#[test]
fn a_limit_shown_as_full_is_spent_rather_than_running_out_now() {
    let now = 10 * DAY;
    let reset = now + DAY;
    let limit = forecast(
        weekly(99.8, Some(reset)),
        UsageForecast::RunsOut {
            basis: ForecastBasis::Pace,
            likely: now,
            earliest: now,
            latest: ForecastLatest::RunsOut(now),
        },
    );
    assert_eq!(outlook(&limit, now), Outlook::Resets(reset));
    assert_eq!(
        sentence(&limit, outlook(&limit, now)),
        format!("You have used up 100% of your weekly usage. It resets at {reset}.")
    );
}

#[test]
fn model_limits_name_their_scope() {
    let fable = Limit {
        label: "Fable".to_owned(),
        scope: Some("Fable".to_owned()),
        ..weekly(49.4, None)
    };
    assert_eq!(
        sentence(&fable, Outlook::Unknown),
        "You have used up 49% of your weekly Fable usage."
    );
}
