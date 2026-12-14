use artisan_api::{AccountId, EngineId, TokenBucket};
use chrono::{FixedOffset, TimeZone};
use editor_core::HostId;
use editor_sidebar::usage::history::{Account, Identity, Report};

fn sample(at: i64, engine: EngineId) -> TokenBucket {
    TokenBucket {
        at,
        engine,
        account: Some("Alex@example.com".into()),
        pooled: None,
        model: Some("shared".into()),
        runs: 1,
        threads_started: 1,
        input: 30,
        cached: 40,
        written: 10,
        output: 20,
        reasoning: 5,
        priced: 0,
        cost_usd: None,
    }
}

#[test]
fn combines_matching_accounts_across_machines_without_mixing_engines_or_anonymous_seats() {
    let now = chrono::DateTime::from_timestamp_millis(1_800_000_000_000).unwrap();
    let a = HostId("a".to_owned());
    let b = HostId("b".to_owned());
    let codex = sample(now.timestamp_millis(), EngineId::Codex);
    let mut pooled = codex.clone();
    pooled.account = Some(" alex@example.com ".into());
    pooled.pooled = Some(AccountId::new("pool-1".into()));
    let mut anonymous = codex.clone();
    anonymous.account = None;
    let left = [codex, anonymous.clone()];
    let right = [
        pooled,
        anonymous,
        sample(now.timestamp_millis(), EngineId::OpenCode),
    ];
    let sources = [(&a, left.as_slice()), (&b, right.as_slice())];
    let all = Report::collect(&now, None, sources.into_iter());
    assert_eq!(all.accounts.len(), 4);
    assert_eq!(all.totals.tokens(), 505);
    assert_eq!(all.models.len(), 2);
    let choice = Account {
        engine: EngineId::Codex,
        identity: Identity::Named("alex@example.com".into()),
    };
    let selected = Report::collect(&now, Some(EngineId::Codex), sources.into_iter());
    assert_eq!(selected.accounts[&choice].tokens(), 200);
    assert_eq!(selected.totals.tokens(), 400);
    assert_eq!(selected.days[0].tokens, 400);
    assert_eq!(selected.totals.runs, 4);
    assert_eq!(selected.models.len(), 1);
}

#[test]
fn counts_local_calendar_days_and_peak_hour_across_midnight_without_counting_future_runs() {
    let zone = FixedOffset::east_opt(19800).unwrap();
    let now = zone.with_ymd_and_hms(2026, 12, 13, 3, 30, 0).unwrap();
    let machine = HostId("a".to_owned());
    let mut rows =
        [(6, 0), (7, 3), (8, 3), (9, 3), (11, 12), (13, 3), (13, 4)].map(|(day, hour)| {
            let at = zone.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap();
            sample(at.timestamp_millis(), EngineId::Claude)
        });
    rows[4].runs = 25;
    rows[4].threads_started = 0;
    let report = Report::collect(&now, None, [(&machine, rows.as_slice())].into_iter());
    assert_eq!(report.hours[3], 4);
    assert_eq!(report.hours[12], 0);
    assert_eq!(report.weekdays, [1, 1, 1, 0, 25, 0, 2]);
    assert_eq!(report.streak(), 4);
    assert_eq!(report.totals.tokens(), 600);
    assert_eq!(report.date(0).to_string(), "2026-12-06");
}

#[test]
fn lifetime_includes_old_runs_and_keeps_daily_streaks_across_chart_intervals() {
    let now = chrono::DateTime::from_timestamp_millis(1_800_000_000_000).unwrap();
    let machine = HostId("a".into());
    let rows = [401, 398, 397, 0]
        .map(|age| sample(now.timestamp_millis() - age * 86_400_000, EngineId::Claude));
    let report = Report::collect(&now, None, [(&machine, rows.as_slice())].into_iter());
    assert_eq!(report.totals.tokens(), 400);
    assert_eq!(report.streak(), 2);
    assert_eq!(
        report.point_dates(0).0,
        now.date_naive() - chrono::Days::new(401)
    );
    assert_eq!(
        report.point_dates(report.points().len() - 1).1,
        now.date_naive()
    );
    assert_eq!(
        report
            .points()
            .next()
            .unwrap()
            .iter()
            .map(|d| d.tokens)
            .sum::<u64>(),
        200
    );
}

#[test]
fn resolves_native_names_before_gateway_aliases_and_formats_retired_models() {
    use editor_sidebar::usage::history::model_name;
    let catalog = [
        ("gateway/opus", "Gateway Opus"),
        ("opus", "Claude Opus"),
        ("lab/opus", "Opus Preview"),
    ]
    .map(|(id, name)| artisan_api::Model {
        id: id.into(),
        name: name.into(),
        ..Default::default()
    });
    assert_eq!(model_name("opus", &catalog), "Claude Opus");
    assert_eq!(model_name("opus", &catalog[..1]), "Gateway Opus");
    assert_eq!(model_name("opus", [&catalog[0], &catalog[2]]), "Opus");
    assert_eq!(model_name("openai/gpt-6-sol", &catalog), "GPT 6 Sol");
    assert_eq!(model_name("claude-opus", &catalog), "Claude Opus");
    assert_eq!(model_name("seaglass", &catalog), "Seaglass");
}

#[test]
fn cache_share_includes_writes_excludes_output_and_distinguishes_no_input_from_no_reuse() {
    use editor_sidebar::usage::history::Totals;
    let mut totals = Totals {
        output: 4000,
        ..Totals::default()
    };
    assert_eq!(totals.cached_input_percent(), None);
    totals.input = 300;
    assert_eq!(totals.cached_input_percent(), Some(0.0));
    totals.written = 101;
    totals.cached = 1599;
    assert_eq!(totals.cached_input_percent(), Some(80.0));
}

#[test]
fn identifies_favorites_across_harnesses_without_picking_a_winner_for_ties_or_incomplete_data() {
    use editor_sidebar::usage::history::{ModelMix, model_mix};
    assert_eq!(
        model_mix([(Some("Sol"), 30), (Some("Opus"), 40), (Some("Sol"), 30)]),
        ModelMix::Favorite {
            count: 2,
            name: "Sol"
        }
    );
    assert_eq!(
        model_mix([(Some("Sol"), 20), (Some("Opus"), 20), (Some("Terra"), 5)]),
        ModelMix::Tied {
            count: 3,
            leaders: 2
        }
    );
    assert_eq!(
        model_mix([
            (Some("Sol"), 30),
            (Some("Opus"), 25),
            (Some("Terra"), 25),
            (Some("Luna"), 20)
        ]),
        ModelMix::Varied {
            count: 4,
            name: "Sol"
        }
    );
    assert_eq!(
        model_mix([(Some("Sol"), 50), (Some("Opus"), 30), (Some("Terra"), 20)]),
        ModelMix::Leader {
            count: 3,
            name: "Sol"
        }
    );
    assert_eq!(
        model_mix([(Some("Sol"), 1), (Some("Opus"), 0)]),
        ModelMix::Only("Sol")
    );
    assert_eq!(
        model_mix([(Some("Sol"), 1), (None, 3)]),
        ModelMix::Partial { count: 1 }
    );
}
