use artisan_api::{EngineId, SpendLine, UsageCadence, UsageLimits, UsageSpend, UsageWindow};
use editor_ui::chrome::limits::{
    Accounts, Gauge, Limit, Pool, explanation, pool, pool_explanation, resolve, spend_explanation,
};
use editor_ui::hint_card::Phrase;

fn line(label: &str, cost_usd: f64) -> SpendLine {
    SpendLine {
        label: label.into(),
        cost_usd,
        tokens: 0,
    }
}

fn spend() -> UsageSpend {
    UsageSpend {
        periods: vec![
            line("Today", 0.0),
            line("Last 7 days", 3.2),
            line("Last 30 days", 16.884),
        ],
        models: Vec::new(),
    }
}

#[test]
fn an_engine_with_only_spend_shows_its_longest_period_and_one_with_limits_keeps_its_meters() {
    let limited = UsageLimits {
        windows: vec![UsageWindow {
            label: "5 hours".into(),
            cadence: UsageCadence::Session,
            scope: Some("Claude and GPT models".into()),
            used_percent: 40.0,
            resets_at: None,
            forecast: None,
        }],
        spend: Some(Box::new(spend())),
        read_at: 0,
    };
    let spend_only = UsageLimits {
        windows: Vec::new(),
        spend: Some(Box::new(spend())),
        read_at: 0,
    };
    let nothing = UsageLimits {
        windows: Vec::new(),
        spend: Some(Box::new(UsageSpend::default())),
        read_at: 0,
    };
    let resolved = resolve([
        (EngineId::Antigravity, &limited),
        (EngineId::OpenCode, &spend_only),
        (EngineId::Codex, &nothing),
    ]);
    assert_eq!(
        resolved
            .iter()
            .map(|engine| engine.engine)
            .collect::<Vec<_>>(),
        [EngineId::Antigravity, EngineId::OpenCode],
        "an engine with neither limits nor spend takes no row"
    );
    assert!(
        matches!(&resolved[0].gauge, Gauge::Meters(meters) if meters.len() == 1 && meters[0].label == "Session")
    );
    assert!(matches!(
        &resolved[1].gauge,
        Gauge::Spend { headline, periods } if headline.label == "Last 30 days" && periods.len() == 3
    ));
}

#[test]
fn spend_lists_every_period_with_its_cost() {
    let text: String = spend_explanation(&spend().periods)
        .into_iter()
        .map(|phrase| match phrase {
            Phrase::Muted(text) | Phrase::Strong(text) => text,
        })
        .collect();
    assert_eq!(
        text,
        "Today $0.00 · Last 7 days $3.20 · Last 30 days $16.88"
    );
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

#[test]
fn antigravity_shows_its_claude_and_gpt_session_and_one_gemini_row() {
    let usage = UsageLimits {
        windows: vec![
            window(UsageCadence::Week, Some("Claude and GPT models"), 10.0),
            window(UsageCadence::Session, Some("Claude and GPT models"), 30.0),
            window(UsageCadence::Session, Some("Gemini"), 60.0),
        ],
        spend: None,
        read_at: 0,
    };
    let resolved = resolve([(EngineId::Antigravity, &usage)]);
    let Gauge::Meters(meters) = &resolved[0].gauge else {
        panic!("Antigravity has limits, not spend: {resolved:?}");
    };
    assert_eq!(
        meters
            .iter()
            .map(|meter| (meter.label.as_str(), meter.used_percent))
            .collect::<Vec<_>>(),
        [("Session", 30.0), ("Gemini", 60.0)],
        "the weekly Claude and GPT window stays in its group's tooltip pool, not a second row"
    );
}

#[test]
fn claude_keeps_one_row_per_model_limit() {
    let usage = UsageLimits {
        windows: vec![
            window(UsageCadence::Session, None, 3.0),
            window(UsageCadence::Week, None, 34.0),
            window(UsageCadence::Week, Some("Fable"), 0.0),
        ],
        spend: None,
        read_at: 0,
    };
    let resolved = resolve([(EngineId::Claude, &usage)]);
    let Gauge::Meters(meters) = &resolved[0].gauge else {
        panic!("Claude has limits: {resolved:?}");
    };
    assert_eq!(
        meters
            .iter()
            .map(|meter| meter.label.as_str())
            .collect::<Vec<_>>(),
        ["Session", "Fable"]
    );
}

fn signed_in(plan: artisan_api::PlanReading) -> artisan_api::SignInState {
    artisan_api::SignInState::SignedIn {
        account: None,
        plan: Some(plan),
    }
}

fn plan(plan: artisan_api::Plan) -> artisan_api::SignInState {
    signed_in(artisan_api::PlanReading::Known { plan })
}

fn weekly(used_percent: f64, resets_at: i64) -> UsageLimits {
    UsageLimits {
        windows: vec![
            UsageWindow {
                label: "Session".into(),
                cadence: UsageCadence::Session,
                scope: None,
                used_percent: 99.0,
                resets_at: None,
                forecast: None,
            },
            UsageWindow {
                label: "Week".into(),
                cadence: UsageCadence::Week,
                scope: None,
                used_percent,
                resets_at: Some(resets_at),
                forecast: None,
            },
        ],
        spend: None,
        read_at: 0,
    }
}

#[test]
fn a_pro_beside_an_ultra_weighs_a_twentieth_of_it_in_the_pooled_week() {
    use artisan_api::Plan::{ClaudePro, ClaudeUltra};
    let (ultra, pro) = (plan(ClaudeUltra), plan(ClaudePro));
    let (ultra_week, pro_week) = (weekly(30.0, 7_000), weekly(80.0, 2_000));
    let mixed = pool([(&ultra, Some(&ultra_week)), (&pro, Some(&pro_week))]).unwrap();
    assert_eq!((mixed.counted, mixed.total_credits), (2, 420));
    assert!((mixed.used_credits - 136.0).abs() < 1e-9);
    assert!((mixed.used_percent() - 13_600.0 / 420.0).abs() < 1e-9);
    assert_eq!(
        mixed.resets,
        [2_000, 7_000],
        "the soonest reset comes first"
    );

    let twin = plan(ClaudeUltra);
    let twins = pool([(&ultra, Some(&ultra_week)), (&twin, Some(&pro_week))]).unwrap();
    assert_eq!(twins.total_credits, 800);
    assert!((twins.used_percent() - 55.0).abs() < 1e-9);
}

#[test]
fn an_account_without_a_weighted_plan_is_never_counted_in_the_pool() {
    use artisan_api::Plan::{ClaudePro, ClaudeTeam, ClaudeUltra};
    let (ultra, pro) = (plan(ClaudeUltra), plan(ClaudePro));
    let tierless = signed_in(artisan_api::PlanReading::Unrecognised {
        raw: "max/no tier".into(),
    });
    let team = plan(ClaudeTeam);
    let week = weekly(50.0, 1_000);
    let pooled = pool([
        (&ultra, Some(&week)),
        (&pro, Some(&week)),
        (&tierless, Some(&week)),
        (&team, Some(&week)),
    ])
    .unwrap();
    assert_eq!(
        (pooled.counted, pooled.uncounted, pooled.total_credits),
        (2, 2, 420)
    );
    assert!(
        pool([(&ultra, Some(&week)), (&tierless, Some(&week))]).is_none(),
        "one weighed account and one unknown never form a pool"
    );
    assert!(pool([(&ultra, Some(&week))]).is_none());
}

#[test]
fn an_account_switched_out_of_the_pool_leaves_the_accumulated_bar() {
    use artisan_api::Plan::{ClaudeMax, ClaudePro, ClaudeUltra};
    use artisan_api::{AccountId, AccountStatus, EngineId, EngineStatus, InstallState, Pooling};
    use editor_ui::chrome::limits::{Accounts, account_view};
    let pooled = |id: &str, sign_in, used| AccountStatus {
        id: AccountId::new(id.to_owned()),
        sign_in,
        usage: Some(weekly(used, 5_000)),
        pooling: Pooling::Included,
    };
    let mut status = EngineStatus {
        discovery: artisan_api::DiscoveryState::default(),
        engine: EngineId::Claude,
        install: InstallState::Absent,
        sign_in: plan(ClaudeUltra),
        models: std::sync::Arc::from([]),
        default_model: None,
        commands: std::sync::Arc::from([]),
        usage: Some(weekly(30.0, 7_000)),
        integrity: None,
        versions: std::sync::Arc::from([]),
        partial_models: false,
        partial_commands: false,
        accounts: vec![
            pooled("pro", plan(ClaudePro), 80.0),
            pooled("max", plan(ClaudeMax), 50.0),
        ],
        primary_pooling: Pooling::Included,
    };
    let counted = |status: &EngineStatus| match &account_view([status])[0].gauge {
        Gauge::Meters(meters) => match &meters[0].accounts {
            Accounts::Pooled(pool) => Some((pool.counted, pool.uncounted, pool.total_credits)),
            Accounts::One => None,
        },
        Gauge::Spend { .. } => panic!("Claude has limits"),
    };
    assert_eq!(counted(&status), Some((3, 0, 520)));
    status.accounts[1].pooling = Pooling::Excluded;
    assert_eq!(counted(&status), Some((2, 0, 420)));
    status.primary_pooling = Pooling::Excluded;
    assert_eq!(counted(&status), None, "one account left is no pool");
}

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

#[test]
fn a_reset_counts_down_in_its_two_largest_units() {
    let now = 1_800_000_000_000;
    let shown = |left: i64| {
        let limit = Limit {
            label: "Weekly".into(),
            cadence: UsageCadence::Week,
            scope: None,
            used_percent: 11.0,
            resets_at: Some(now + left),
            accounts: Accounts::One,
        };
        match explanation(&limit, EngineId::Claude, now).as_slice() {
            [.., Phrase::Strong(when), Phrase::Muted(_)] => when.clone(),
            phrases => panic!("no reset in {phrases:?}"),
        }
    };
    for (left, expected) in [
        (4 * DAY + 12 * HOUR, "in 4 days and 12 hours"),
        (5 * DAY - 1, "in 4 days and 23 hours"),
        (5 * DAY + 59 * MINUTE, "in 5 days"),
        (DAY + HOUR, "in 1 day and 1 hour"),
        (DAY - 1, "in 23 hours and 59 minutes"),
        (3 * HOUR, "in 3 hours"),
        (HOUR + MINUTE, "in 1 hour and 1 minute"),
        (HOUR - 1, "in 59 minutes"),
        (MINUTE - 1, "in under a minute"),
    ] {
        assert_eq!(shown(left), expected, "{left} ms left");
    }
}

fn text(phrases: Vec<Phrase>) -> String {
    phrases
        .into_iter()
        .filter_map(|phrase| match phrase {
            Phrase::Strong(text) => Some(text),
            Phrase::Muted(_) => None,
        })
        .collect()
}

#[test]
fn a_pool_keeps_saying_when_it_resets_through_the_reset_itself() {
    let now = 1_800_000_000_000;
    let ahead = now + 2 * DAY + 6 * HOUR;
    for (resets, expected) in [
        (
            vec![now - HOUR, ahead],
            "Your next reset lands in 2 days and 6 hours.",
        ),
        (
            vec![now - MINUTE, ahead],
            "Your next reset lands right about now.",
        ),
        (vec![now, now], "Your next reset lands right about now."),
        (vec![now - HOUR], "It has reset since the last check."),
    ] {
        let pooled = Pool {
            counted: 2,
            uncounted: 0,
            used_credits: 20.0,
            total_credits: 40,
            resets,
        };
        assert_eq!(
            text(pool_explanation(&pooled, now)),
            format!("You have used 50% of the weekly pooled usage. {expected}")
        );
    }
}

#[test]
fn one_account_keeps_saying_when_it_resets_through_the_reset_itself() {
    let now = 1_800_000_000_000;
    for (resets_at, expected) in [
        (now + MINUTE, "It resets in 1 minute."),
        (now, "It resets right about now."),
        (now - HOUR + 1, "It resets right about now."),
        (now - HOUR, "It has reset since the last check."),
    ] {
        let limit = Limit {
            label: "Weekly".into(),
            cadence: UsageCadence::Week,
            scope: None,
            used_percent: 94.0,
            resets_at: Some(resets_at),
            accounts: Accounts::One,
        };
        assert_eq!(
            text(explanation(&limit, EngineId::Claude, now)),
            format!("You have used 94% of your weekly usage for Claude Code. {expected}")
        );
    }
}
