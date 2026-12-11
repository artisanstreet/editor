use crate::ui::hint_card::Phrase;
use artisan_api::{
    Capacity, EngineId, EngineStatus, ForecastBasis, ForecastLatest, PlanReading, SignInState,
    SpendLine, Timestamp, UsageCadence, UsageForecast, UsageLimits, UsageWindow,
};

const HOUR_MS: i64 = 3_600_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub label: String,
    pub cadence: UsageCadence,
    pub scope: Option<String>,
    pub used_percent: f64,
    pub resets_at: Option<Timestamp>,
    pub forecast: Option<UsageForecast>,
    pub accounts: Accounts,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Accounts {
    One,
    Pooled(Pool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub counted: usize,
    pub uncounted: usize,
    pub used_credits: f64,
    pub total_credits: u32,
    pub refills: Vec<Refill>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Refill {
    pub at: Timestamp,
    pub percent: f64,
}

impl Pool {
    #[must_use]
    pub fn used_percent(&self) -> f64 {
        self.used_credits / f64::from(self.total_credits) * 100.0
    }
}

fn weekly(usage: &UsageLimits) -> Option<&UsageWindow> {
    usage.windows.iter().find(|window| {
        window.scope.is_none()
            && window.cadence == UsageCadence::Week
            && (0.0..=100.0).contains(&window.used_percent)
    })
}

const fn credits(sign_in: &SignInState) -> Option<u32> {
    match sign_in {
        SignInState::SignedIn {
            plan: Some(PlanReading::Known { plan }),
            ..
        } => match plan.capacity() {
            Capacity::Credits(credits) => Some(credits),
            Capacity::Unpooled => None,
        },
        SignInState::SignedIn { .. }
        | SignInState::Unknown
        | SignInState::SignedOut
        | SignInState::LoggingIn { .. }
        | SignInState::Failed { .. } => None,
    }
}

#[must_use]
pub fn pool<'a>(
    accounts: impl IntoIterator<Item = (&'a SignInState, Option<&'a UsageLimits>)>,
) -> Option<Pool> {
    let signed_in: Vec<_> = accounts
        .into_iter()
        .filter(|(sign_in, _)| matches!(sign_in, SignInState::SignedIn { .. }))
        .collect();
    let shares: Vec<(u32, &UsageWindow)> = signed_in
        .iter()
        .filter_map(|(sign_in, usage)| Some((credits(sign_in)?, weekly((*usage)?)?)))
        .collect();
    if shares.len() < 2 {
        return None;
    }
    let total_credits: u32 = shares.iter().map(|(credits, _)| credits).sum();
    let spent =
        |(credits, window): &(u32, &UsageWindow)| window.used_percent / 100.0 * f64::from(*credits);
    let mut refills: Vec<Refill> = shares
        .iter()
        .filter_map(|share| {
            share.1.resets_at.map(|at| Refill {
                at,
                percent: spent(share) / f64::from(total_credits) * 100.0,
            })
        })
        .collect();
    refills.sort_by_key(|refill| refill.at);
    Some(Pool {
        counted: shares.len(),
        uncounted: signed_in.len() - shares.len(),
        used_credits: shares.iter().map(spent).sum(),
        total_credits,
        refills,
    })
}

fn pooled_limit(pool: Pool) -> Limit {
    Limit {
        label: "Accumulated weekly".to_owned(),
        cadence: UsageCadence::Week,
        scope: None,
        used_percent: pool.used_percent(),
        resets_at: pool.refills.first().map(|refill| refill.at),
        forecast: None,
        accounts: Accounts::Pooled(pool),
    }
}

#[must_use]
pub fn account_view<'a>(statuses: impl IntoIterator<Item = &'a EngineStatus>) -> Vec<EngineLimits> {
    let mut quotas: Vec<EngineLimits> =
        statuses
            .into_iter()
            .filter_map(|status| {
                let accounts =
                    std::iter::once((
                        status.primary_pooling,
                        (&status.sign_in, status.usage.as_ref()),
                    ))
                    .chain(status.accounts.iter().map(|account| {
                        (account.pooling, (&account.sign_in, account.usage.as_ref()))
                    }))
                    .filter(|(pooling, _)| pooling.is_included())
                    .map(|(_, account)| account);
                match pool(accounts) {
                    Some(pool) => Some(EngineLimits {
                        engine: status.engine,
                        gauge: Gauge::Meters(vec![pooled_limit(pool)]),
                    }),
                    None => quick_limit(status.engine, status.usage.as_ref()?),
                }
            })
            .collect();
    quotas.sort_by_key(|entry| engine_order(entry.engine));
    quotas
}

const fn engine_order(engine: EngineId) -> u8 {
    match engine {
        EngineId::Claude => 0,
        EngineId::Codex => 1,
        EngineId::Antigravity => 2,
        EngineId::OpenCode => 3,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outlook {
    RunsOut {
        basis: ForecastBasis,
        likely: Timestamp,
        earliest: Timestamp,
        latest: ForecastLatest,
    },
    Lasts {
        basis: ForecastBasis,
        resets_at: Timestamp,
    },
    Resets(Timestamp),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EngineLimits {
    pub engine: EngineId,
    pub gauge: Gauge,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gauge {
    Meters(Vec<Limit>),
    Spend {
        headline: SpendLine,
        periods: Vec<SpendLine>,
    },
}

#[must_use]
pub fn quick_view<'a>(
    reports: impl IntoIterator<Item = (EngineId, &'a UsageLimits)>,
) -> Vec<EngineLimits> {
    let mut quotas = reports
        .into_iter()
        .filter_map(|(engine, usage)| quick_limit(engine, usage))
        .collect::<Vec<_>>();
    quotas.sort_by_key(|entry| engine_order(entry.engine));
    quotas
}

fn quick_limit(engine: EngineId, usage: &UsageLimits) -> Option<EngineLimits> {
    let window = usage
        .windows
        .iter()
        .filter(|window| (0.0..=100.0).contains(&window.used_percent))
        .filter(|window| match engine {
            EngineId::Claude | EngineId::Codex => {
                window.scope.is_none()
                    && matches!(window.cadence, UsageCadence::Week | UsageCadence::Session)
            }
            EngineId::Antigravity => window
                .scope
                .as_deref()
                .is_some_and(|scope| scope.to_ascii_lowercase().contains("gemini")),
            EngineId::OpenCode => window.cadence == UsageCadence::Session,
        })
        .min_by_key(|window| (window.cadence != UsageCadence::Week, rank(window.cadence)))?;
    let label = match engine {
        EngineId::Antigravity => "Gemini",
        EngineId::Claude | EngineId::Codex | EngineId::OpenCode => cadence_label(window.cadence),
    };
    Some(EngineLimits {
        engine,
        gauge: Gauge::Meters(vec![Limit {
            label: label.to_owned(),
            ..limit(window)
        }]),
    })
}

#[must_use]
pub fn resolve<'a>(
    reports: impl IntoIterator<Item = (EngineId, &'a UsageLimits)>,
) -> Vec<EngineLimits> {
    reports
        .into_iter()
        .filter_map(|(engine, usage)| {
            let meters = essentials(engine, usage);
            let gauge = if meters.is_empty() {
                let periods = usage.spend.as_ref()?.periods.clone();
                Gauge::Spend {
                    headline: periods.last()?.clone(),
                    periods,
                }
            } else {
                Gauge::Meters(meters)
            };
            Some(EngineLimits { engine, gauge })
        })
        .collect()
}

#[must_use]
fn dollars(cost_usd: f64) -> String {
    format!("${cost_usd:.2}")
}

#[must_use]
pub fn spend_explanation(periods: &[SpendLine]) -> Vec<Phrase> {
    periods
        .iter()
        .enumerate()
        .flat_map(|(index, period)| {
            let lead = if index == 0 { "" } else { " · " };
            [
                Phrase::Muted(format!("{lead}{} ", period.label)),
                Phrase::Strong(dollars(period.cost_usd)),
            ]
        })
        .collect()
}

#[must_use]
pub fn essentials(engine: EngineId, usage: &UsageLimits) -> Vec<Limit> {
    let readable: Vec<&UsageWindow> = usage
        .windows
        .iter()
        .filter(|window| (0.0..=100.0).contains(&window.used_percent))
        .collect();
    let headline = readable
        .iter()
        .enumerate()
        .min_by_key(|(index, window)| (rank(window.cadence), window.scope.is_some(), *index))
        .map(|(_, window)| *window);
    let mut pools: Vec<&UsageWindow> = Vec::new();
    for window in readable
        .iter()
        .copied()
        .filter(|_| matches!(engine, EngineId::Claude | EngineId::Antigravity))
        .filter(|window| headline.is_none_or(|headline| headline.scope != window.scope))
    {
        match pools.iter_mut().find(|pool| pool.scope == window.scope) {
            Some(pool) if rank(window.cadence) < rank(pool.cadence) => *pool = window,
            Some(_) => {}
            None => pools.push(window),
        }
    }
    let models = pools.into_iter().filter_map(|window| {
        window.scope.clone().map(|label| Limit {
            label,
            ..limit(window)
        })
    });
    headline
        .into_iter()
        .map(|window| Limit {
            label: cadence_label(window.cadence).to_owned(),
            ..limit(window)
        })
        .chain(models)
        .collect()
}

const fn rank(cadence: UsageCadence) -> u8 {
    match cadence {
        UsageCadence::Session => 0,
        UsageCadence::Week => 1,
        UsageCadence::Month => 2,
        UsageCadence::Other => 3,
    }
}

const fn cadence_label(cadence: UsageCadence) -> &'static str {
    match cadence {
        UsageCadence::Session => "Session",
        UsageCadence::Week => "Weekly",
        UsageCadence::Month => "Monthly",
        UsageCadence::Other => "Usage",
    }
}

fn limit(window: &UsageWindow) -> Limit {
    Limit {
        label: String::new(),
        cadence: window.cadence,
        scope: window.scope.clone(),
        used_percent: window.used_percent,
        resets_at: window.resets_at,
        forecast: window.forecast,
        accounts: Accounts::One,
    }
}

#[must_use]
pub fn outlook(limit: &Limit, now: Timestamp) -> Outlook {
    let Some(reset) = limit.resets_at.filter(|reset| *reset > now) else {
        return Outlook::Unknown;
    };
    if limit.used_percent.round() >= 100.0 {
        return Outlook::Resets(reset);
    }
    match limit.forecast {
        Some(UsageForecast::RunsOut {
            basis,
            likely,
            earliest,
            latest,
        }) if likely < reset => {
            let likely = likely.max(now);
            Outlook::RunsOut {
                basis,
                likely,
                earliest: earliest.clamp(now, likely),
                latest: match latest {
                    ForecastLatest::RunsOut(at) if at < reset => {
                        ForecastLatest::RunsOut(at.max(likely))
                    }
                    ForecastLatest::RunsOut(_) | ForecastLatest::MayLast => ForecastLatest::MayLast,
                },
            }
        }
        Some(UsageForecast::RunsOut { basis, .. } | UsageForecast::Lasts { basis }) => {
            Outlook::Lasts {
                basis,
                resets_at: reset,
            }
        }
        None => Outlook::Resets(reset),
    }
}

#[must_use]
pub(crate) fn title(engine: EngineId, limit: &Limit) -> String {
    match &limit.accounts {
        Accounts::One => format!("{} usage for {}", limit.label, engine.display_name()),
        Accounts::Pooled(pool) => format!("{} usage for {} accounts", limit.label, pool.counted),
    }
}

#[must_use]
pub(crate) fn pool_explanation(pool: &Pool, when: impl Fn(Timestamp) -> String) -> Vec<Phrase> {
    let muted = |words: String| Phrase::Muted(words);
    let mut phrases = vec![
        muted("You have used up ".to_owned()),
        Phrase::Strong(format!(
            "{:.0}%",
            pool.used_percent().round().clamp(0.0, 100.0)
        )),
        muted(format!(
            " of the weekly usage pooled across {} accounts: ",
            pool.counted
        )),
        Phrase::Strong(format!(
            "{:.0} of {} credits",
            pool.used_credits.round(),
            pool.total_credits
        )),
        muted(".".to_owned()),
    ];
    if let Some(next) = pool.refills.first() {
        phrases.extend([
            muted(" The next account resets ".to_owned()),
            Phrase::Strong(when(next.at)),
            muted(" and gives back ".to_owned()),
            Phrase::Strong(format!("{:.0}%", next.percent.round())),
            muted(".".to_owned()),
        ]);
    }
    match pool.uncounted {
        0 => {}
        1 => phrases.push(muted(
            " One account isn't counted because its plan or weekly usage is unknown.".to_owned(),
        )),
        uncounted => phrases.push(muted(format!(
            " {uncounted} accounts aren't counted because their plan or weekly usage is unknown."
        ))),
    }
    phrases
}

#[must_use]
pub fn explanation(
    limit: &Limit,
    outlook: Outlook,
    when: impl Fn(Timestamp) -> String,
) -> Vec<Phrase> {
    let allowance = match (limit.cadence, &limit.scope) {
        (UsageCadence::Other, None) => "usage".to_owned(),
        (UsageCadence::Other, Some(scope)) => format!("{scope} usage"),
        (cadence, None) => format!("{} usage", cadence_word(cadence)),
        (cadence, Some(scope)) => format!("{} {scope} usage", cadence_word(cadence)),
    };
    let percent = limit.used_percent.round().clamp(0.0, 100.0);
    let strong = |at: Timestamp| Phrase::Strong(when(at));
    let muted = |words: &str| Phrase::Muted(words.to_owned());
    let forecast = match outlook {
        Outlook::RunsOut {
            basis,
            likely,
            earliest,
            latest,
        } => {
            let lead = match basis {
                ForecastBasis::Pattern => " Going by how you usually work, you'll likely run out ",
                ForecastBasis::Pace => " At your current pace you'll run out ",
            };
            let spread = |at: Timestamp| at - earliest >= HOUR_MS;
            let range = match latest {
                ForecastLatest::RunsOut(latest) if spread(latest) => vec![
                    muted(" (earliest "),
                    strong(earliest),
                    muted(", latest "),
                    strong(latest),
                    muted(")"),
                ],
                ForecastLatest::RunsOut(_) => Vec::new(),
                ForecastLatest::MayLast if spread(likely) => vec![
                    muted(" (earliest "),
                    strong(earliest),
                    muted("). A lighter week could last until it resets"),
                ],
                ForecastLatest::MayLast => {
                    vec![muted(". A lighter week could last until it resets")]
                }
            };
            [muted(lead), strong(likely)]
                .into_iter()
                .chain(range)
                .collect()
        }
        Outlook::Lasts { basis, resets_at } => {
            let lead = match basis {
                ForecastBasis::Pattern => {
                    " Going by how you usually work, it should last until it resets "
                }
                ForecastBasis::Pace => " At your current pace it will last until it resets ",
            };
            vec![muted(lead), strong(resets_at)]
        }
        Outlook::Resets(at) => vec![muted(" It resets "), strong(at)],
        Outlook::Unknown => Vec::new(),
    };
    let closes = !forecast.is_empty();
    [
        muted("You have used up "),
        Phrase::Strong(format!("{percent:.0}%")),
        Phrase::Muted(format!(" of your {allowance}.")),
    ]
    .into_iter()
    .chain(forecast)
    .chain(closes.then(|| muted(".")))
    .collect()
}

const fn cadence_word(cadence: UsageCadence) -> &'static str {
    match cadence {
        UsageCadence::Session => "session",
        UsageCadence::Week => "weekly",
        UsageCadence::Month => "monthly",
        UsageCadence::Other => "",
    }
}
