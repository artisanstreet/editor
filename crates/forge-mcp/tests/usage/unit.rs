use artisan_api::{
    AccountId, AccountStatus, EngineId, EngineStatus, Pooling, SignInState, SpendLine, TokenBucket,
    UsageCadence, UsageLimits, UsageSpend, UsageWindow,
};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const NOW: i64 = 1_797_768_000_000;

fn status(engine: EngineId) -> EngineStatus {
    serde_json::from_value(serde_json::json!({
        "engine": engine,
        "install": { "state": "absent" },
        "sign_in": { "state": "signed_out" },
        "models": [],
    }))
    .unwrap_or_else(|error| panic!("a bare engine status decodes: {error}"))
}

fn window(
    cadence: UsageCadence,
    scope: Option<&str>,
    used_percent: f64,
    resets_in: Option<i64>,
) -> UsageWindow {
    UsageWindow {
        label: "internal credits label".to_owned(),
        cadence,
        scope: scope.map(str::to_owned),
        used_percent,
        resets_at: resets_in.map(|millis| NOW + millis),
        forecast: None,
    }
}

fn signed_in(account: &str) -> SignInState {
    SignInState::SignedIn {
        account: Some(account.to_owned()),
        plan: None,
    }
}

fn bucket(at: i64, engine: EngineId, account: Option<&str>, model: Option<&str>) -> TokenBucket {
    TokenBucket {
        at,
        engine,
        account: account.map(str::to_owned),
        pooled: None,
        model: model.map(str::to_owned),
        threads_started: 0,
        runs: 1,
        input: 0,
        cached: 0,
        written: 0,
        output: 0,
        reasoning: 0,
        priced: 0,
        cost_usd: None,
    }
}

#[test]
fn a_reset_is_written_as_its_two_largest_units_joined_by_and() {
    let minute = 60_000;
    for (millis, words) in [
        (4 * DAY + 17 * HOUR, "4 days and 17 hours"),
        (4 * DAY + 16 * HOUR + minute, "4 days and 17 hours"),
        (DAY, "1 day"),
        (DAY + HOUR, "1 day and 1 hour"),
        (3 * HOUR + 12 * minute, "3 hours and 12 minutes"),
        (HOUR, "1 hour"),
        (59 * minute + 1, "1 hour"),
        (45 * minute, "45 minutes"),
        (1, "1 minute"),
    ] {
        assert_eq!(super::span(millis).as_deref(), Some(words), "{millis} ms");
    }
    assert_eq!(
        super::span(0),
        None,
        "a reset that already passed has no wait"
    );
}

#[test]
fn limits_read_as_percent_left_per_account_with_the_reset_spelled_out() {
    let mut claude = status(EngineId::Claude);
    claude.sign_in = signed_in("one@example.com");
    claude.usage = Some(UsageLimits {
        windows: vec![
            window(UsageCadence::Week, Some("Sonnet"), 19.6, None),
            window(UsageCadence::Week, None, 40.0, Some(4 * DAY + 17 * HOUR)),
            window(UsageCadence::Session, None, 99.6, Some(45 * 60_000)),
            window(UsageCadence::Other, None, 240.0, None),
        ],
        spend: Some(Box::new(UsageSpend {
            periods: vec![SpendLine {
                label: "Today".to_owned(),
                cost_usd: 1.5,
                tokens: 1200,
            }],
            models: Vec::new(),
        })),
        read_at: NOW - 5 * 60_000,
    });
    claude.accounts = vec![AccountStatus {
        id: AccountId::new("second".to_owned()),
        sign_in: signed_in("two@example.com"),
        usage: None,
        pooling: Pooling::Included,
    }];
    let codex = status(EngineId::Codex);

    let output = super::report(NOW, &[claude, codex], &[], 30);

    assert_eq!(
        output,
        "## Limits\n\n\
         ### Claude Code, one@example.com\n\n\
         Last checked 5 minutes ago.\n\n\
         - Session limit, all models: 0% left. It resets in 45 minutes.\n\
         - Weekly limit, all models: 60% left. It resets in 4 days and 17 hours.\n\
         - Weekly limit, Sonnet: 80% left.\n\
         - Spend, Today: $1.50 for 1200 tokens.\n\n\
         ### Claude Code, two@example.com\n\n\
         No limits reported.\n\n\
         ## Tokens, last 30 days (UTC)\n\n\
         No tokens used."
    );
    assert!(!output.contains("credits"), "{output}");
}

#[test]
fn token_history_is_summed_per_account_model_and_day_within_the_asked_days() {
    let today = NOW.div_euclid(DAY) * DAY;
    let mut cached = bucket(
        today + HOUR,
        EngineId::Claude,
        Some("One@Example.com"),
        Some("fable"),
    );
    cached.input = 100;
    cached.cached = 300;
    cached.output = 50;
    cached.reasoning = 999;
    cached.priced = 1;
    cached.cost_usd = Some(0.25);
    let mut reasoning = bucket(today - DAY + HOUR, EngineId::OpenCode, None, None);
    reasoning.pooled = Some(AccountId::new("spare".to_owned()));
    reasoning.runs = 2;
    reasoning.input = 10;
    reasoning.output = 5;
    reasoning.reasoning = 7;
    let mut too_old = bucket(
        today - 2 * DAY + HOUR,
        EngineId::Claude,
        Some("one@example.com"),
        Some("fable"),
    );
    too_old.input = 1_000_000;
    let mut other_harness = bucket(today + HOUR, EngineId::Codex, None, Some("gpt"));
    other_harness.input = 5_000_000;

    let output = super::report(
        NOW,
        &[status(EngineId::Claude), status(EngineId::OpenCode)],
        &[cached, reasoning, too_old, other_harness],
        2,
    );

    let today = super::date(today / DAY);
    let yesterday = super::date(NOW.div_euclid(DAY) - 1);
    assert_eq!(
        output,
        format!(
            "## Limits\n\n\
             No account limits reported.\n\n\
             ## Tokens, last 2 days (UTC)\n\n\
             Total: 472 tokens in 3 runs. 73.2% of the input came from cache. The harnesses priced 1 run at $0.25.\n\n\
             By harness and account:\n\
             - Claude Code, one@example.com: 450 tokens in 1 run\n\
             - OpenCode, added account spare: 22 tokens in 2 runs\n\n\
             By model:\n\
             - Claude Code, fable: 450 tokens in 1 run\n\
             - OpenCode, unspecified model: 22 tokens in 2 runs\n\n\
             By day:\n\
             - {today}: 450 tokens in 1 run\n\
             - {yesterday}: 22 tokens in 2 runs"
        )
    );
}
