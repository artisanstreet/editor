use crate::server::Tool;
use crate::tools::{CallToolError, args, forge, harness};
use artisan_api::{
    EngineId, EngineStatus, PlanReading, SignInState, SpendLine, Timestamp, TokenBucket,
    UsageCadence, UsageLimits, UsageReset, UsageWindow,
};
use forge_runs::Hub;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;

type Result<T, E = CallToolError> = std::result::Result<T, E>;

const STRING_WRITE: &str = "invariant: writing to a String cannot fail";
const DEFAULT_DAYS: u32 = 30;
const MAX_DAYS: u32 = 365;
const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
const CREDITS: &str = "Credits compare how much plans can do in a week: the smallest paid plan has 20, and one with 400 can do 20 times as much.";

pub(crate) fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "get_usage",
        description: "Usage on this machine: each signed-in account's plan size in credits, limits (how much is left and when they reset) and spend, then the tokens used per harness, account, model and day.",
        properties: || {
            json!({
                "days": { "type": "integer", "minimum": 1, "maximum": MAX_DAYS, "description": "How many days of token history, counted in UTC (default 30)." },
                "harness": { "type": "string", "description": "Only this harness: claude, codex, opencode or antigravity." },
                "refresh": { "type": "boolean", "description": "Read the limits again from each harness first (slower; default false)." },
            })
        },
        required: &[],
        output_schema: None,
        read_only: true,
        destructive: false,
    }]
}

#[derive(Deserialize)]
struct Usage {
    days: Option<u32>,
    harness: Option<String>,
    #[serde(default)]
    refresh: bool,
}

pub(crate) async fn call(hub: &Hub, name: &str, arguments: &mut Value) -> Result<Option<String>> {
    if name != "get_usage" {
        return Ok(None);
    }
    let usage: Usage = args(arguments.take())?;
    let only = usage.harness.as_deref().map(harness).transpose()?;
    let engines: Vec<EngineId> = EngineId::ALL
        .into_iter()
        .filter(|engine| only.is_none_or(|only| only == *engine))
        .collect();
    if usage.refresh {
        for engine in &engines {
            let status = hub.engines().status(*engine);
            if reports_limits(&status) {
                hub.engines().refresh(*engine).await;
            }
        }
    }
    let statuses: Vec<EngineStatus> = engines
        .iter()
        .map(|engine| hub.engines().status(*engine))
        .collect();
    let history = hub
        .store()
        .token_history()
        .await
        .map_err(forge("read the token history"))?;
    Ok(Some(report(
        hub.store().now(),
        &statuses,
        &history,
        usage.days.unwrap_or(DEFAULT_DAYS).clamp(1, MAX_DAYS),
    )))
}

fn reports_limits(status: &EngineStatus) -> bool {
    matches!(status.sign_in, SignInState::SignedIn { .. })
        || status.usage.is_some()
        || !status.accounts.is_empty()
}

pub(crate) fn report(
    now: Timestamp,
    statuses: &[EngineStatus],
    history: &[TokenBucket],
    days: u32,
) -> String {
    let mut out = format!("## Limits\n\n{CREDITS}\n\n");
    let mut seats = 0;
    for status in statuses {
        let listed = std::iter::once((&status.sign_in, status.usage.as_ref())).chain(
            status
                .accounts
                .iter()
                .map(|seat| (&seat.sign_in, seat.usage.as_ref())),
        );
        for (sign_in, limits) in listed {
            if matches!(sign_in, SignInState::SignedIn { .. }) || limits.is_some() {
                seat(&mut out, now, status.engine, sign_in, limits);
                seats += 1;
            }
        }
    }
    if seats == 0 {
        out.push_str("No account limits reported.\n\n");
    }
    let shown: Vec<EngineId> = statuses.iter().map(|status| status.engine).collect();
    tokens(&mut out, now, &shown, history, days);
    out.trim_end().to_owned()
}

fn seat(
    out: &mut String,
    now: Timestamp,
    engine: EngineId,
    sign_in: &SignInState,
    limits: Option<&UsageLimits>,
) {
    let account = match sign_in {
        SignInState::SignedIn {
            account: Some(account),
            ..
        } => format!(", {account}"),
        SignInState::Unknown
        | SignInState::SignedOut
        | SignInState::LoggingIn { .. }
        | SignInState::SignedIn { .. }
        | SignInState::Failed { .. } => String::new(),
    };
    writeln!(out, "### {}{account}\n", engine.display_name()).expect(STRING_WRITE);
    if let Some(plan) = plan_size(sign_in) {
        writeln!(out, "{plan}\n").expect(STRING_WRITE);
    }
    let Some(limits) = limits else {
        out.push_str("No limits reported.\n\n");
        return;
    };
    writeln!(out, "Last checked {}.\n", checked(limits.read_at, now)).expect(STRING_WRITE);
    let mut windows: Vec<(usize, &UsageWindow)> = limits
        .windows
        .iter()
        .enumerate()
        .filter(|(_, window)| (0.0..=100.0).contains(&window.used_percent))
        .collect();
    windows.sort_by_key(|(index, window)| {
        (cadence_rank(window.cadence), window.scope.is_some(), *index)
    });
    for (_, window) in windows {
        let resets = window
            .resets_at
            .map_or_default(|at| match UsageReset::at(at, now) {
                UsageReset::Ahead { .. } => {
                    span(at - now).map_or_default(|span| format!(" It resets in {span}."))
                }
                UsageReset::AboutNow => " It resets right about now.".to_owned(),
                UsageReset::Passed => " It has reset since the last check.".to_owned(),
            });
        let credits = sign_in
            .credits()
            .filter(|_| spends_the_plan(limits, window))
            .map_or_default(|credits| {
                format!(
                    ", about {} of {credits} credits",
                    credits_left(credits, window)
                )
            });
        writeln!(
            out,
            "- {} limit, {}: {}% left{credits}.{resets}",
            cadence_title(window.cadence),
            window.scope.as_deref().unwrap_or("all models"),
            remaining_percent(window.used_percent),
        )
        .expect(STRING_WRITE);
    }
    if let Some(spend) = &limits.spend {
        spend_lines(out, "Spend", &spend.periods);
        spend_lines(out, "Spend by model", &spend.models);
    }
    out.push('\n');
}

fn plan_size(sign_in: &SignInState) -> Option<String> {
    let SignInState::SignedIn {
        plan: Some(plan), ..
    } = sign_in
    else {
        return None;
    };
    let name = match plan {
        PlanReading::Known { .. } => plan.label()?,
        PlanReading::Unrecognised { raw } => raw,
    };
    Some(sign_in.credits().map_or_else(
        || format!("Plan: {name}. Its size in credits is unknown."),
        |credits| format!("Plan: {name}, {credits} credits a week."),
    ))
}

fn is_weekly(window: &UsageWindow) -> bool {
    window.cadence == UsageCadence::Week && (0.0..=100.0).contains(&window.used_percent)
}

fn spends_the_plan(limits: &UsageLimits, window: &UsageWindow) -> bool {
    is_weekly(window)
        && (window.scope.is_none()
            || !limits
                .windows
                .iter()
                .any(|other| is_weekly(other) && other.scope.is_none()))
}

fn credits_left(credits: u32, window: &UsageWindow) -> u32 {
    (credits * u32::from(remaining_percent(window.used_percent)) + 50) / 100
}

type Left<'a> = (Option<&'a str>, u32);

struct Allowance<'a> {
    credits: u32,
    left: Vec<Left<'a>>,
}

fn allowance(status: &EngineStatus) -> Option<Allowance<'_>> {
    let sized: Vec<(u32, Option<&UsageLimits>)> = std::iter::once((
        status.primary_pooling,
        &status.sign_in,
        status.usage.as_ref(),
    ))
    .chain(
        status
            .accounts
            .iter()
            .map(|seat| (seat.pooling, &seat.sign_in, seat.usage.as_ref())),
    )
    .filter(|(pooling, _, _)| pooling.is_included())
    .filter_map(|(_, sign_in, limits)| Some((sign_in.credits()?, limits)))
    .collect();
    if sized.is_empty() {
        return None;
    }
    let readings: Option<Vec<Vec<Left<'_>>>> = sized
        .iter()
        .map(|(credits, limits)| {
            let limits = (*limits)?;
            let left: Vec<_> = limits
                .windows
                .iter()
                .filter(|window| spends_the_plan(limits, window))
                .map(|window| (window.scope.as_deref(), credits_left(*credits, window)))
                .collect();
            (!left.is_empty()).then_some(left)
        })
        .collect();
    let mut left: Vec<Left<'_>> = Vec::new();
    for (scope, credits) in readings.into_iter().flatten().flatten() {
        match left.iter_mut().find(|(known, _)| *known == scope) {
            Some((_, sum)) => *sum += credits,
            None => left.push((scope, credits)),
        }
    }
    Some(Allowance {
        credits: sized.iter().map(|(credits, _)| credits).sum(),
        left,
    })
}

pub(crate) fn plan_sizes(statuses: &[EngineStatus]) -> Option<String> {
    let sizes: Vec<String> = statuses
        .iter()
        .filter_map(|status| {
            let allowance = allowance(status)?;
            Some(format!(
                "{} {}",
                status.engine.display_name(),
                allowance.credits
            ))
        })
        .collect();
    (!sizes.is_empty()).then(|| {
        format!(
            " {CREDITS} Plans here: {}. All agents on a harness share its credits. \
Before starting agents, match how many you start, and their model and effort, to the size of the plan they run on. \
With 20 credits, start one or two at a time. get_usage shows what is left.",
            sizes.join(", ")
        )
    })
}

pub(crate) fn shared_credits(status: &EngineStatus) -> Option<String> {
    let Allowance { credits, left } = allowance(status)?;
    let mut out = format!(
        "All agents on {} share {credits} credits a week.",
        status.engine.display_name()
    );
    if !left.is_empty() {
        let left: Vec<String> = left
            .into_iter()
            .map(|(scope, credits)| {
                scope.map_or_else(
                    || credits.to_string(),
                    |scope| format!("{credits} for {scope}"),
                )
            })
            .collect();
        write!(out, " Left: about {}.", left.join(", ")).expect(STRING_WRITE);
    }
    Some(out)
}

fn spend_lines(out: &mut String, title: &str, lines: &[SpendLine]) {
    for line in lines {
        writeln!(
            out,
            "- {title}, {}: ${:.2} for {} tokens.",
            line.label, line.cost_usd, line.tokens
        )
        .expect(STRING_WRITE);
    }
}

const fn cadence_rank(cadence: UsageCadence) -> u8 {
    match cadence {
        UsageCadence::Session => 0,
        UsageCadence::Week => 1,
        UsageCadence::Month => 2,
        UsageCadence::Other => 3,
    }
}

const fn cadence_title(cadence: UsageCadence) -> &'static str {
    match cadence {
        UsageCadence::Session => "Session",
        UsageCadence::Week => "Weekly",
        UsageCadence::Month => "Monthly",
        UsageCadence::Other => "Usage",
    }
}

fn remaining_percent(used_percent: f64) -> u8 {
    (0..=100_u8)
        .rev()
        .find(|&left| f64::from(left) <= 100.0 - used_percent.round())
        .unwrap_or(0)
}

fn count(amount: i64, one: &str, many: &str) -> String {
    if amount == 1 {
        format!("1 {one}")
    } else {
        format!("{amount} {many}")
    }
}

fn joined(larger: (i64, &str, &str), smaller: (i64, &str, &str)) -> String {
    let larger_words = count(larger.0, larger.1, larger.2);
    if smaller.0 == 0 {
        larger_words
    } else {
        format!(
            "{larger_words} and {}",
            count(smaller.0, smaller.1, smaller.2)
        )
    }
}

pub(crate) fn span(millis: i64) -> Option<String> {
    if millis <= 0 {
        return None;
    }
    let minutes = millis.saturating_add(MINUTE - 1) / MINUTE;
    Some(if minutes < 60 {
        count(minutes, "minute", "minutes")
    } else if minutes < 24 * 60 {
        joined(
            (minutes / 60, "hour", "hours"),
            (minutes % 60, "minute", "minutes"),
        )
    } else {
        let hours = (minutes + 59) / 60;
        joined((hours / 24, "day", "days"), (hours % 24, "hour", "hours"))
    })
}

fn checked(read_at: Timestamp, now: Timestamp) -> String {
    let minutes = now.saturating_sub(read_at) / MINUTE;
    if minutes < 1 {
        return "just now".to_owned();
    }
    let ago = if minutes < 60 {
        count(minutes, "minute", "minutes")
    } else if minutes < 24 * 60 {
        count(minutes / 60, "hour", "hours")
    } else {
        count(minutes / (24 * 60), "day", "days")
    };
    format!("{ago} ago")
}

#[derive(Clone, Copy, Default)]
struct Totals {
    input: u64,
    cached: u64,
    written: u64,
    output: u64,
    runs: u64,
    priced: u64,
    cost: f64,
}

impl Totals {
    const fn tokens(&self) -> u64 {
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

    fn cached_input_tenths(&self) -> Option<u128> {
        let cached = u128::from(self.cached);
        let input = u128::from(self.input) + u128::from(self.written) + cached;
        (input > 0).then(|| (cached * 1000 + input / 2) / input)
    }

    fn summary(&self) -> String {
        format!(
            "{} tokens in {}",
            self.tokens(),
            if self.runs == 1 {
                "1 run".to_owned()
            } else {
                format!("{} runs", self.runs)
            }
        )
    }
}

fn account_name(row: &TokenBucket) -> String {
    match (
        row.account
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty()),
        &row.pooled,
    ) {
        (Some(name), _) => name.to_lowercase(),
        (None, Some(pooled)) => format!("added account {}", pooled.as_str()),
        (None, None) => "unnamed account".to_owned(),
    }
}

fn date(day: i64) -> String {
    chrono::DateTime::from_timestamp_millis(day * DAY)
        .expect("invariant: a day no later than now is a representable date")
        .format("%Y-%m-%d")
        .to_string()
}

fn tokens(
    out: &mut String,
    now: Timestamp,
    shown: &[EngineId],
    history: &[TokenBucket],
    days: u32,
) {
    let today = now.div_euclid(DAY);
    let first = today - i64::from(days) + 1;
    let mut total = Totals::default();
    let mut accounts: BTreeMap<(EngineId, String), Totals> = BTreeMap::new();
    let mut models: BTreeMap<(EngineId, String), Totals> = BTreeMap::new();
    let mut by_day: BTreeMap<i64, Totals> = BTreeMap::new();
    for row in history {
        let day = row.at.div_euclid(DAY);
        if row.at > now || day < first || !shown.contains(&row.engine) {
            continue;
        }
        total.add(row);
        accounts
            .entry((row.engine, account_name(row)))
            .or_default()
            .add(row);
        let model = row
            .model
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or("unspecified model");
        models
            .entry((row.engine, model.to_owned()))
            .or_default()
            .add(row);
        by_day.entry(day).or_default().add(row);
    }
    writeln!(
        out,
        "## Tokens, last {} (UTC)\n",
        count(i64::from(days), "day", "days")
    )
    .expect(STRING_WRITE);
    if total.tokens() == 0 {
        out.push_str("No tokens used.\n");
        return;
    }
    write!(out, "Total: {}.", total.summary()).expect(STRING_WRITE);
    if let Some(tenths) = total.cached_input_tenths() {
        write!(
            out,
            " {}.{}% of the input came from cache.",
            tenths / 10,
            tenths % 10
        )
        .expect(STRING_WRITE);
    }
    if total.priced > 0 {
        write!(
            out,
            " The harnesses priced {} at ${:.2}.",
            if total.priced == 1 {
                "1 run".to_owned()
            } else {
                format!("{} runs", total.priced)
            },
            total.cost
        )
        .expect(STRING_WRITE);
    }
    out.push_str("\n\nBy harness and account:\n");
    for ((engine, account), totals) in &accounts {
        writeln!(
            out,
            "- {}, {account}: {}",
            engine.display_name(),
            totals.summary()
        )
        .expect(STRING_WRITE);
    }
    out.push_str("\nBy model:\n");
    for ((engine, model), totals) in &models {
        writeln!(
            out,
            "- {}, {model}: {}",
            engine.display_name(),
            totals.summary()
        )
        .expect(STRING_WRITE);
    }
    out.push_str("\nBy day:\n");
    for (day, totals) in by_day.iter().rev() {
        writeln!(out, "- {}: {}", date(*day), totals.summary()).expect(STRING_WRITE);
    }
}

#[cfg(test)]
#[path = "../tests/usage/unit.rs"]
mod tests;
