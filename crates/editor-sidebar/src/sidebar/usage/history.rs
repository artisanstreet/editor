use artisan_api::{AccountId, EngineId, TokenBucket};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike};
use editor_core::HostId;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Period {
    Week,
    Month,
    Quarter,
}

impl Period {
    pub const fn days(self) -> usize {
        match self {
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Identity {
    Named(String),
    Seat(HostId, Option<AccountId>),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Account {
    pub engine: EngineId,
    pub identity: Identity,
}

impl Account {
    fn of(host: &HostId, row: &TokenBucket) -> Self {
        let identity = match row.account.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => Identity::Named(name.to_lowercase()),
            Some(_) | None => Identity::Seat(host.clone(), row.pooled.clone()),
        };
        Self {
            engine: row.engine,
            identity,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Totals {
    pub input: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
    pub runs: u64,
    pub priced: u64,
    pub cost: f64,
}

impl Totals {
    pub const fn tokens(&self) -> u64 {
        self.input + self.cached + self.written + self.output
    }

    fn add(&mut self, row: &TokenBucket) {
        self.runs += row.runs;
        self.input += row.input;
        self.cached += row.cached;
        self.written += row.written;
        self.output += row.output;
        self.output += match row.engine {
            EngineId::OpenCode | EngineId::Antigravity => row.reasoning,
            EngineId::Claude | EngineId::Codex => 0,
        };
        self.priced += row.priced;
        if let Some(cost) = row.cost_usd {
            self.cost += cost;
        }
    }
}

#[derive(Debug, Default)]
pub struct Day {
    pub tokens: u64,
    pub runs: u64,
    pub split: BTreeMap<Account, u64>,
}

#[derive(Debug)]
pub struct Report {
    pub days: Vec<Day>,
    pub accounts: BTreeMap<Account, Totals>,
    pub models: BTreeMap<(EngineId, String), u64>,
    pub totals: Totals,
    pub hours: [u64; 24],
    pub weekdays: [u64; 7],
    pub today: NaiveDate,
    pub selected: Option<Account>,
}

impl Report {
    pub fn collect<'a, Z: TimeZone>(
        now: &DateTime<Z>,
        period: Period,
        selected: Option<&Account>,
        sources: impl Iterator<Item = (&'a HostId, &'a [TokenBucket])>,
    ) -> Self {
        let today = now.date_naive();
        let mut report = Self {
            days: (0..period.days()).map(|_| Day::default()).collect(),
            accounts: BTreeMap::new(),
            models: BTreeMap::new(),
            totals: Totals::default(),
            hours: [0; 24],
            weekdays: [0; 7],
            today,
            selected: None,
        };
        let mut samples = Vec::new();
        for (host, rows) in sources {
            for row in rows {
                let Some(at) = DateTime::from_timestamp_millis(row.at) else {
                    tracing::warn!(at=row.at, host=%host.0, "invalid usage timestamp");
                    continue;
                };
                let local = at.with_timezone(&now.timezone());
                let age = (today - local.date_naive()).num_days();
                if age < 0 || row.at > now.timestamp_millis() {
                    continue;
                }
                let age =
                    usize::try_from(age).expect("invariant: nonnegative date span fits usize");
                if age >= period.days() {
                    continue;
                }
                let account = Account::of(host, row);
                let total = report.accounts.entry(account.clone()).or_default();
                let before = total.tokens();
                total.add(row);
                let tokens = total.tokens() - before;
                samples.push((
                    account,
                    row,
                    age,
                    local.hour() as usize,
                    local.weekday().num_days_from_monday() as usize,
                    tokens,
                ));
            }
        }
        report.selected = selected
            .filter(|account| report.accounts.contains_key(*account))
            .cloned();
        for (account, row, age, hour, weekday, tokens) in samples {
            let day = &mut report.days[period.days() - 1 - age];
            let included = report
                .selected
                .as_ref()
                .is_none_or(|choice| choice == &account);
            *day.split.entry(account).or_default() += tokens;
            if !included {
                continue;
            }
            day.tokens += tokens;
            day.runs += row.runs;
            report.hours[hour] += row.runs;
            report.weekdays[weekday] += row.runs;
            report.totals.add(row);
            let model = row.model.as_deref().unwrap_or("Unspecified model");
            *report
                .models
                .entry((row.engine, model.to_owned()))
                .or_default() += tokens;
        }
        report
    }

    pub fn date(&self, index: usize) -> NaiveDate {
        self.today - chrono::Days::new((self.days.len() - 1 - index) as u64)
    }

    pub fn streak(&self) -> usize {
        self.days
            .split(|day| day.runs == 0)
            .map(<[Day]>::len)
            .max()
            .unwrap_or(0)
    }
}
