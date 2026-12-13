use artisan_api::{AccountId, EngineId, TokenBucket};
use chrono::{FixedOffset, TimeZone};
use editor_core::HostId;
use editor_sidebar::usage::history::{Account, Identity, Period, Report};

fn sample(at: i64, engine: EngineId) -> TokenBucket {
    TokenBucket {
        at,
        engine,
        account: Some("Alex@example.com".into()),
        pooled: None,
        model: Some("shared".into()),
        runs: 1,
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
    let all = Report::collect(&now, Period::Week, None, sources.into_iter());
    assert_eq!(all.accounts.len(), 4);
    assert_eq!(all.totals.tokens(), 505);
    assert_eq!(all.models.len(), 2);
    let choice = Account {
        engine: EngineId::Codex,
        identity: Identity::Named("alex@example.com".into()),
    };
    let selected = Report::collect(&now, Period::Week, Some(&choice), sources.into_iter());
    assert_eq!(selected.totals.tokens(), 200);
    assert_eq!(selected.days[6].tokens, 200);
    assert_eq!(selected.totals.runs, 2);
    assert_eq!(selected.models.len(), 1);
}

#[test]
fn counts_local_calendar_days_and_peak_hour_across_midnight_without_counting_future_runs() {
    let zone = FixedOffset::east_opt(19800).unwrap();
    let now = zone.with_ymd_and_hms(2026, 12, 13, 3, 30, 0).unwrap();
    let machine = HostId("a".to_owned());
    let rows = [(6, 0), (7, 3), (8, 3), (9, 3), (11, 12), (13, 3), (13, 4)].map(|(day, hour)| {
        let at = zone.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap();
        sample(at.timestamp_millis(), EngineId::Claude)
    });
    let report = Report::collect(
        &now,
        Period::Week,
        None,
        [(&machine, rows.as_slice())].into_iter(),
    );
    assert_eq!(report.hours[3], 4);
    assert_eq!(report.weekdays, [1, 1, 1, 0, 1, 0, 1]);
    assert_eq!(report.streak(), 3);
    assert_eq!(report.totals.tokens(), 500);
    assert_eq!(report.date(0).to_string(), "2026-12-07");
}
