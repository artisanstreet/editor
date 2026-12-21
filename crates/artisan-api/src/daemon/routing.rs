use super::board::{Allowance, Cooldown};
use super::{Assignment, Choice};
use crate::{
    EngineConfig, EngineId, EngineStatus, InstallState, Model, Plan, PlanReading, Seat,
    SignInState, Timestamp, UsageLimits, UsageWindow,
};

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Availability {
    #[error("Choose an installed model in Settings → Models.")]
    Missing,
    #[error("Sign in under Settings → {engine}.")]
    SignedOut { engine: EngineId },
    #[error("This message needs a model with image support.")]
    Images,
    #[error("Paid API calls are paused. Check the budget and last charge in Settings → Models.")]
    Metered,
    #[error("The remaining allowance is reserved for conversation.")]
    Reserved,
    #[error("This model has reached its usage limit.")]
    Exhausted,
    #[error("This model is cooling down after a provider failure.")]
    CoolingDown,
    #[error("Today's limit for this work has been reached.")]
    DailyLimit,
    #[error("Background work is paused.")]
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub config: EngineConfig,
    pub seat: Seat,
    pub metered: bool,
    pub fallback: Option<Availability>,
    pub limit: Option<UsageWindow>,
}

#[derive(Debug)]
pub struct Catalog<'a> {
    pub engines: Vec<&'a EngineStatus>,
    pub resting: &'a [Allowance],
    pub cooling: &'a [Cooldown],
    pub now: Timestamp,
    pub reserve: u8,
    pub images: bool,
    pub metered: bool,
}

impl Choice {
    #[must_use]
    pub fn of(engine: EngineId, model: &Model) -> Self {
        Self {
            engine,
            model: model.id.clone(),
            reasoning: None,
        }
    }

    #[must_use]
    pub fn from_config(config: &EngineConfig) -> Option<Self> {
        Some(Self {
            engine: config.engine,
            model: config.model.clone()?,
            reasoning: config.effort.clone().or_else(|| config.variant.clone()),
        })
    }

    #[must_use]
    pub fn same_model(&self, other: &Self) -> bool {
        self.engine == other.engine && self.model == other.model
    }

    #[must_use]
    pub fn shares_allowance(&self, other: &Self) -> bool {
        self.engine == other.engine
            && match (
                Allowance::provider(self.engine, &self.model),
                Allowance::provider(other.engine, &other.model),
            ) {
                (Some(first), Some(second)) => first == second,
                _ => true,
            }
    }

    #[must_use]
    pub fn config(&self, model: &Model) -> EngineConfig {
        let mut config = EngineConfig::new(self.engine);
        config.model = Some(self.model.clone());
        if self.engine == EngineId::OpenCode {
            config.variant = model.variant_for(self.reasoning.as_deref());
        } else {
            config.effort = self
                .reasoning
                .clone()
                .filter(|value| model.efforts.contains(value))
                .or_else(|| model.default_effort.clone());
        }
        config
    }
}

impl<'a> Catalog<'a> {
    #[must_use]
    pub fn for_request(
        engines: Vec<&'a EngineStatus>,
        board: &'a super::board::Board,
        profile: &super::Profile,
        now: Timestamp,
        background: bool,
        images: bool,
    ) -> Self {
        Self {
            engines,
            resting: &board.resting,
            cooling: &board.cooling,
            now,
            reserve: if background { profile.reserve } else { 0 },
            images,
            metered: board.ledger.permits_metered(profile, now),
        }
    }

    #[must_use]
    pub fn primary(
        &self,
        assignment: &Assignment,
        default: Option<&EngineConfig>,
    ) -> Option<Choice> {
        if let Some(choice) = assignment
            .preferred
            .clone()
            .or_else(|| default.and_then(Choice::from_config))
        {
            return Some(choice);
        }
        let options = self
            .engines
            .iter()
            .flat_map(|status| {
                let preferred = status
                    .models
                    .iter()
                    .find(|model| Some(&model.id) == status.default_model.as_ref());
                preferred
                    .into_iter()
                    .chain(
                        status
                            .models
                            .iter()
                            .filter(|model| Some(&model.id) != status.default_model.as_ref()),
                    )
                    .map(|model| (*status, model))
            })
            .map(|(status, model)| {
                let choice = Choice::of(status.engine, model);
                let (blocked, metered) = match self.select_model(&choice, status, model) {
                    Ok(selected) => (false, selected.metered),
                    Err(why) => (true, why == Availability::Metered),
                };
                let different = default.is_some_and(|config| config.engine != choice.engine);
                ((blocked, metered, different), choice)
            });
        options
            .min_by_key(|(priority, _)| *priority)
            .map(|(_, choice)| choice)
    }

    pub fn choose(
        &self,
        assignment: &Assignment,
        default: Option<&EngineConfig>,
    ) -> Result<Selection, Availability> {
        let first = self.primary(assignment, default);
        let mut failure = None;
        for choice in first.iter().chain(&assignment.fallbacks) {
            let result = self.select(choice);
            match result {
                Ok(mut selection) => {
                    selection.fallback = failure;
                    return Ok(selection);
                }
                Err(error) => {
                    if matches!(failure, None | Some(Availability::Missing))
                        || matches!(failure, Some(Availability::SignedOut { .. }))
                            && !matches!(
                                error,
                                Availability::Missing | Availability::SignedOut { .. }
                            )
                    {
                        failure = Some(error);
                    }
                }
            }
        }
        Err(failure.unwrap_or(Availability::Missing))
    }

    pub fn select(&self, choice: &Choice) -> Result<Selection, Availability> {
        let engine = choice.engine;
        let status = self
            .engines
            .iter()
            .find(|status| status.engine == engine)
            .ok_or(Availability::Missing)?;
        if status.models.is_empty()
            && engine != EngineId::OpenCode
            && matches!(status.install, InstallState::Installed { .. })
            && matches!(status.sign_in, SignInState::SignedOut)
            && !status.accounts.iter().any(|account| {
                account.pooling.is_included()
                    && matches!(account.sign_in, SignInState::SignedIn { .. })
            })
        {
            return Err(Availability::SignedOut { engine });
        }
        let model = status
            .models
            .iter()
            .find(|model| model.id == choice.model)
            .ok_or(Availability::Missing)?;
        self.select_model(choice, status, model)
    }

    fn select_model(
        &self,
        choice: &Choice,
        status: &EngineStatus,
        model: &Model,
    ) -> Result<Selection, Availability> {
        let engine = status.engine;
        if !matches!(status.install, InstallState::Installed { .. }) {
            return Err(Availability::Missing);
        }
        if self
            .cooling
            .iter()
            .any(|entry| entry.choice.same_model(choice) && entry.until > self.now)
        {
            return Err(Availability::CoolingDown);
        }
        if self.images && !model.supports_images {
            return Err(Availability::Images);
        }
        let mut problem = Availability::SignedOut { engine };
        let primary = status.primary_pooling.is_included().then_some((
            Seat::Primary,
            &status.sign_in,
            status.usage.as_ref(),
        ));
        let accounts = status
            .accounts
            .iter()
            .filter(|account| account.pooling.is_included())
            .map(|account| {
                (
                    Seat::Pooled {
                        account: account.id.clone(),
                    },
                    &account.sign_in,
                    account.usage.as_ref(),
                )
            });
        let mut candidate = None;
        for (seat, sign_in, usage) in primary.into_iter().chain(accounts) {
            if !(matches!(sign_in, SignInState::SignedIn { .. })
                || engine == EngineId::OpenCode
                    && matches!(sign_in, SignInState::Unknown | SignInState::SignedOut))
            {
                continue;
            }
            if self
                .resting
                .iter()
                .any(|entry| entry.includes(choice, &seat) && entry.until > self.now)
            {
                problem = Availability::CoolingDown;
                continue;
            }
            let metered = metered(sign_in, choice);
            if metered && !self.metered {
                problem = Availability::Metered;
                continue;
            }
            let limit = match self.capacity(usage, model) {
                Ok(limit) => limit,
                Err(error) => {
                    problem = error;
                    continue;
                }
            };
            let selection = Selection {
                config: choice.config(model),
                seat,
                metered,
                fallback: None,
                limit: limit.cloned(),
            };
            if !metered {
                return Ok(selection);
            }
            candidate.get_or_insert(selection);
        }
        candidate.ok_or(problem)
    }

    fn capacity<'u>(
        &self,
        usage: Option<&'u UsageLimits>,
        model: &Model,
    ) -> Result<Option<&'u UsageWindow>, Availability> {
        let limit = usage.and_then(|reading| {
            reading
                .windows
                .iter()
                .filter(|window| window.resets_at.is_none_or(|at| at > self.now))
                .filter(|window| {
                    window
                        .scope
                        .as_deref()
                        .is_none_or(|scope| applies(scope, model))
                })
                .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
        });
        let used = limit.map_or(0.0, |window| window.used_percent);
        if used >= 100.0 {
            Err(Availability::Exhausted)
        } else if used >= 100.0 - f64::from(self.reserve) {
            Err(Availability::Reserved)
        } else {
            Ok(limit)
        }
    }

    #[must_use]
    pub fn suggestions(&self, assignment: &Assignment) -> Vec<Choice> {
        let mut choices = Vec::new();
        for status in &self.engines {
            for model in status.models.iter() {
                let choice = Choice::of(status.engine, model);
                if assignment
                    .preferred
                    .iter()
                    .chain(&assignment.fallbacks)
                    .any(|item| item.same_model(&choice))
                {
                    continue;
                }
                if let Ok(selection) = self.select_model(&choice, status, model) {
                    let shared = assignment
                        .preferred
                        .iter()
                        .chain(&assignment.fallbacks)
                        .any(|item| item.shares_allowance(&choice));
                    choices.push(((selection.metered, shared), choice));
                }
            }
        }
        choices.sort_by_key(|(priority, _)| *priority);
        choices.into_iter().map(|(_, choice)| choice).collect()
    }
}

fn metered(sign_in: &SignInState, choice: &Choice) -> bool {
    if choice.engine == EngineId::OpenCode
        && (choice.model.starts_with("ollama/")
            || choice.model.starts_with("lmstudio/")
            || choice.model.starts_with("opencode/") && choice.model.ends_with("-free"))
    {
        return false;
    }
    if matches!(
        sign_in,
        SignInState::SignedIn {
            plan: Some(PlanReading::Known {
                plan: Plan::ApiKey | Plan::OpencodeZen
            }),
            ..
        }
    ) {
        return true;
    }
    choice.engine == EngineId::OpenCode && !choice.model.starts_with("opencode-go/")
}

fn applies(scope: &str, model: &Model) -> bool {
    if scope.eq_ignore_ascii_case("OpenCode Go") {
        return model.id.starts_with("opencode-go/");
    }
    let scope = scope.to_ascii_lowercase();
    let label = format!("{} {}", model.id, model.name).to_ascii_lowercase();
    for family in ["opus", "sonnet", "haiku", "spark", "gemini", "flash"] {
        if scope.contains(family) {
            return label.contains(family);
        }
    }
    true
}
