use artisan_api::{
    AccountId, AccountStatus, EngineId, EngineStatus, Plan, PlanReading, Pooling, SignInState,
    SpendLine, TokenBucket, UsageCadence, UsageLimits, UsageSpend, UsageWindow,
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
         Credits compare how much plans can do in a week: the smallest paid plan has 20, and one with 400 can do 20 times as much.\n\n\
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
             Credits compare how much plans can do in a week: the smallest paid plan has 20, and one with 400 can do 20 times as much.\n\n\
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

fn on_plan(engine: EngineId, plan: Plan, windows: Vec<UsageWindow>) -> EngineStatus {
    let mut status = status(engine);
    status.sign_in = SignInState::SignedIn {
        account: Some("one@example.com".to_owned()),
        plan: Some(PlanReading::Known { plan }),
    };
    status.usage = Some(UsageLimits {
        windows,
        spend: None,
        read_at: NOW,
    });
    status
}

fn small_plan() -> EngineStatus {
    on_plan(
        EngineId::Antigravity,
        Plan::GooglePro,
        vec![
            window(UsageCadence::Session, Some("Gemini Models"), 74.0, None),
            window(UsageCadence::Week, Some("Gemini Models"), 19.0, None),
            window(
                UsageCadence::Week,
                Some("Claude and GPT models"),
                50.0,
                None,
            ),
        ],
    )
}

#[test]
fn a_small_plan_reads_as_few_credits_beside_a_large_one() {
    let large = on_plan(
        EngineId::Claude,
        Plan::ClaudeUltra,
        vec![
            window(UsageCadence::Week, None, 81.0, None),
            window(UsageCadence::Week, Some("Fable"), 0.0, None),
        ],
    );
    let unsized_plan = on_plan(EngineId::Codex, Plan::ChatgptPro500, Vec::new());
    let statuses = [large, unsized_plan, small_plan()];

    let report = super::report(NOW, &statuses, &[], 30);
    for line in [
        "Plan: Claude Ultra, 400 credits a week.",
        "- Weekly limit, all models: 19% left, about 76 of 400 credits.",
        "- Weekly limit, Fable: 100% left.\n",
        "Plan: ChatGPT Pro 500. Its size in credits is unknown.",
        "Plan: Google AI Pro, 20 credits a week.",
        "- Session limit, Gemini Models: 26% left.\n",
        "- Weekly limit, Gemini Models: 81% left, about 16 of 20 credits.",
    ] {
        assert!(report.contains(line), "{line}\n\n{report}");
    }
    let sizes = super::plan_sizes(&statuses).unwrap();
    assert!(
        sizes.contains("Plans here: Claude Code 400, Antigravity 20."),
        "{sizes}"
    );
    assert_eq!(super::plan_sizes(&[status(EngineId::Claude)]), None);
}

#[test]
fn a_new_agent_hears_what_its_harness_has_left_over_every_included_account() {
    assert_eq!(
        super::shared_credits(&small_plan()).as_deref(),
        Some(
            "All agents on Antigravity share 20 credits a week. Left: about 16 for Gemini Models, 10 for Claude and GPT models."
        )
    );

    let second = on_plan(
        EngineId::Claude,
        Plan::ClaudePro,
        vec![window(UsageCadence::Week, None, 50.0, None)],
    );
    let mut pooled = on_plan(
        EngineId::Claude,
        Plan::ClaudeUltra,
        vec![window(UsageCadence::Week, None, 75.0, None)],
    );
    pooled.accounts = vec![AccountStatus {
        id: AccountId::new("second".to_owned()),
        sign_in: second.sign_in,
        usage: second.usage,
        pooling: Pooling::Included,
    }];
    assert_eq!(
        super::shared_credits(&pooled).as_deref(),
        Some("All agents on Claude Code share 420 credits a week. Left: about 110.")
    );

    pooled.accounts[0].usage = None;
    assert_eq!(
        super::shared_credits(&pooled).as_deref(),
        Some("All agents on Claude Code share 420 credits a week."),
        "an account without a reading leaves the remainder unknown"
    );

    pooled.accounts[0].pooling = Pooling::Excluded;
    assert_eq!(
        super::shared_credits(&pooled).as_deref(),
        Some("All agents on Claude Code share 400 credits a week. Left: about 100.")
    );
}
