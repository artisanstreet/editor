use artisan_api::{AccountId, EngineId, TokenBucket};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike};
use editor_core::HostId;
use std::collections::BTreeMap;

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

    pub fn cached_input_percent(&self) -> Option<f64> {
        let cached = u128::from(self.cached);
        let input = u128::from(self.input) + u128::from(self.written) + cached;
        if input == 0 {
            return None;
        }
        let tenths = (cached * 1000 + input / 2) / input;
        Some(
            f64::from(
                u16::try_from(tenths).expect("invariant: cached input cannot exceed all input"),
            ) / 10.0,
        )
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
    pub models: BTreeMap<(EngineId, Option<String>), u64>,
    pub totals: Totals,
    pub hours: [u64; 24],
    pub weekdays: [u64; 7],
    pub today: NaiveDate,
    pub selected: Option<EngineId>,
}

impl Report {
    pub fn collect<'a, Z: TimeZone>(
        now: &DateTime<Z>,
        selected: Option<EngineId>,
        sources: impl Iterator<Item = (&'a HostId, &'a [TokenBucket])>,
    ) -> Self {
        let today = now.date_naive();
        let mut report = Self {
            days: Vec::new(),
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
                if row.at < 0 || row.at > now.timestamp_millis() {
                    continue;
                }
                let age =
                    usize::try_from(age).expect("invariant: nonnegative date span fits usize");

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
        let span = samples.iter().map(|sample| sample.2 + 1).max().unwrap_or(1);
        report.days.resize_with(span, Day::default);
        report.selected = selected.filter(|engine| {
            report
                .accounts
                .keys()
                .any(|account| account.engine == *engine)
        });
        for (account, row, age, hour, weekday, tokens) in samples {
            let day = &mut report.days[span - 1 - age];
            let included = report
                .selected
                .as_ref()
                .is_none_or(|choice| *choice == account.engine);
            *day.split.entry(account).or_default() += tokens;
            if !included {
                continue;
            }
            day.tokens += tokens;
            day.runs += row.runs;
            report.hours[hour] += row.threads_started;
            report.weekdays[weekday] += row.runs;
            report.totals.add(row);
            let model = row
                .model
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty());
            *report
                .models
                .entry((row.engine, model.map(str::to_owned)))
                .or_default() += tokens;
        }
        report
    }

    pub fn interval(&self) -> usize {
        self.days.len().div_ceil(120).max(1)
    }

    pub fn points(&self) -> std::slice::Chunks<'_, Day> {
        self.days.chunks(self.interval())
    }

    pub fn point_dates(&self, index: usize) -> (NaiveDate, NaiveDate) {
        let first = index * self.interval();
        let end = (first + self.interval()).min(self.days.len());
        (self.date(first), self.date(end - 1))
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

pub fn model_name<'a>(
    id: &str,
    models: impl IntoIterator<Item = &'a artisan_api::Model>,
) -> String {
    let id = id.trim();
    let native = id
        .rsplit('/')
        .next()
        .expect("invariant: splitting a model id yields a component");
    let mut alias = None;
    let mut ambiguous = false;
    for model in models {
        let name = model.name.trim();
        if name.is_empty() || name == model.id {
            continue;
        }
        if model.id == id {
            return name.to_owned();
        }
        if (native == id && model.id.rsplit('/').next() == Some(native)) || model.id == native {
            ambiguous |= alias.is_some_and(|previous| previous != name);
            alias = Some(name);
        }
    }
    if let Some(name) = alias.filter(|_| !ambiguous) {
        return name.to_owned();
    }
    if native.is_empty() {
        return "Unspecified model".into();
    }
    if native.contains(' ') {
        return native.to_owned();
    }
    native
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| match part {
            "gpt" | "oss" | "ai" => part.to_ascii_uppercase(),
            _ => {
                let mut chars = part.chars();
                let first = chars
                    .next()
                    .expect("invariant: empty model components are filtered");
                format!("{}{}", first.to_uppercase(), chars.as_str())
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelMix<'a> {
    Unknown,
    Partial { count: usize },
    Only(&'a str),
    Tied { count: usize, leaders: usize },
    Favorite { count: usize, name: &'a str },
    Varied { count: usize, name: &'a str },
    Leader { count: usize, name: &'a str },
}

pub fn model_mix<'a>(usage: impl IntoIterator<Item = (Option<&'a str>, u64)>) -> ModelMix<'a> {
    let mut totals = BTreeMap::new();
    let mut unknown = false;
    for (name, tokens) in usage {
        if tokens == 0 {
            continue;
        }
        if let Some(name) = name {
            *totals.entry(name).or_insert(0_u128) += u128::from(tokens);
        } else {
            unknown = true;
        }
    }
    let Some((&name, &top)) = totals.iter().max_by_key(|(_, tokens)| *tokens) else {
        return ModelMix::Unknown;
    };
    let count = totals.len();
    let leaders = totals.values().filter(|&&tokens| tokens == top).count();
    let total: u128 = totals.values().sum();
    match count {
        _ if unknown => ModelMix::Partial { count },
        1 => ModelMix::Only(name),
        _ if leaders > 1 => ModelMix::Tied { count, leaders },
        _ if top * 2 > total => ModelMix::Favorite { count, name },
        4.. if top * 5 < total * 2 => ModelMix::Varied { count, name },
        _ => ModelMix::Leader { count, name },
    }
}
