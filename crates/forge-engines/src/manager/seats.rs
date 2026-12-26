use super::{Engines, lock};
use crate::pool::schedule::{Candidate, Week};
use artisan_api::{
    Capacity, EngineId, PlanReading, Seat, SignInState, Timestamp, UsageCadence, UsageLimits,
};
use std::path::{Path, PathBuf};

fn week(usage: Option<&UsageLimits>) -> Week {
    usage
        .into_iter()
        .flat_map(|usage| &usage.windows)
        .filter(|window| window.scope.is_none() && window.cadence == UsageCadence::Week)
        .find_map(|window| {
            window.resets_at.map(|resets_at| Week::Running {
                used: window.used_percent,
                resets_at,
            })
        })
        .unwrap_or(Week::Unstarted)
}

fn session_used(usage: Option<&UsageLimits>) -> f64 {
    usage
        .into_iter()
        .flat_map(|usage| &usage.windows)
        .filter(|window| window.scope.is_none() && window.cadence == UsageCadence::Session)
        .map(|window| window.used_percent)
        .fold(0.0, f64::max)
}

const fn pooled_plan(sign_in: &SignInState) -> bool {
    matches!(
        sign_in,
        SignInState::SignedIn {
            plan: Some(PlanReading::Known { plan }),
            ..
        } if matches!(plan.capacity(), Capacity::Credits(_))
    )
}

impl Engines {
    #[must_use]
    pub fn candidates(&self, engine: EngineId) -> Vec<Candidate> {
        let resting = lock(&self.slot(engine).resting).clone();
        let candidate = |seat: Seat, usage: Option<UsageLimits>| {
            let resting_until = resting.get(&seat).copied();
            Candidate {
                seat,
                week: week(usage.as_ref()),
                session_used: session_used(usage.as_ref()),
                resting_until,
            }
        };
        let primary = matches!(self.sign_in_state(engine), SignInState::SignedIn { .. })
            .then(|| candidate(Seat::Primary, self.usage_limits(engine)));
        let pooled = self
            .pooled_accounts(engine)
            .into_iter()
            .filter(|pooled| {
                pooled_plan(&super::with_plan(
                    pooled.sign_in.state(),
                    pooled.usage.plan(engine),
                ))
            })
            .map(|pooled| {
                candidate(
                    Seat::Pooled {
                        account: pooled.id.clone(),
                    },
                    pooled.usage.cached(engine),
                )
            });
        primary
            .into_iter()
            .chain(pooled)
            .filter(|candidate| {
                self.pooling_marker(engine, &candidate.seat)
                    .is_ok_and(|marker| crate::pool::pooling(&marker).is_included())
            })
            .collect()
    }

    pub fn rest(&self, engine: EngineId, seat: Seat, until: Timestamp) {
        lock(&self.slot(engine).resting).insert(seat, until);
    }

    #[must_use]
    pub fn seat_account(&self, engine: EngineId, seat: &Seat) -> Option<String> {
        let slot = self.slot(engine);
        let state = match seat {
            Seat::Primary => slot.sign_in.state(),
            Seat::Pooled { account } => {
                let pooled = lock(&slot.pooled)
                    .iter()
                    .find(|pooled| pooled.id == *account)
                    .cloned()?;
                pooled.sign_in.state()
            }
        };
        match state {
            SignInState::SignedIn { account, .. } => account,
            SignInState::SignedOut
            | SignInState::Failed { .. }
            | SignInState::LoggingIn { .. }
            | SignInState::Unknown => None,
        }
    }

    #[must_use]
    pub fn has_seat(&self, engine: EngineId, seat: &Seat) -> bool {
        match seat {
            Seat::Primary => true,
            Seat::Pooled { account } => self
                .pooled_accounts(engine)
                .iter()
                .any(|pooled| pooled.id == *account),
        }
    }

    pub fn seat_home(
        &self,
        engine: EngineId,
        seat: &Seat,
    ) -> Result<PathBuf, super::UnknownAccount> {
        match seat {
            Seat::Primary => Ok(self.home(engine)),
            Seat::Pooled { account } => {
                let pooled = self
                    .pooled_accounts(engine)
                    .into_iter()
                    .find(|pooled| pooled.id == *account)
                    .ok_or_else(|| super::UnknownAccount {
                        engine,
                        account: account.clone(),
                    })?;
                if let Err(error) =
                    crate::pool::sync_overlay(engine, &self.home(engine), &pooled.home)
                {
                    tracing::warn!(%engine, %account, error = %diagnostics::chain(&error), "couldn't link a pooled account to the shared configuration");
                }
                Ok(pooled.home.clone())
            }
        }
    }

    #[must_use]
    pub fn launch_env(engine: EngineId, binary: &Path, home: &Path) -> Vec<(String, String)> {
        crate::engines::environment(engine, Some(binary), home)
    }

    pub async fn refresh_seat_usage(&self, engine: EngineId, seat: &Seat) -> Option<UsageLimits> {
        match seat {
            Seat::Primary => self.refresh_usage(engine, true).await,
            Seat::Pooled { account } => {
                let pooled = self
                    .pooled_accounts(engine)
                    .into_iter()
                    .find(|pooled| pooled.id == *account)?;
                self.refresh_pooled_usage(engine, &pooled, true).await;
                pooled.usage.cached(engine)
            }
        }
    }
}
