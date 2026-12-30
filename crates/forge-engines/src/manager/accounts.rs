use super::Engines;
use crate::wsl::Host;
use crate::{Customisation, Launch};
use artisan_api::{EngineId, McpServer, SignInState, UsageLimits};
use std::time::Duration;
use tokio::sync::broadcast;

#[derive(Debug, thiserror::Error)]
#[error("{} is not installed", engine.display_name())]
pub struct NotInstalled {
    pub engine: EngineId,
}

pub(super) const USAGE_TTL: Duration = Duration::from_mins(5);

impl Engines {
    pub async fn refresh(&self, engine: EngineId) {
        let engines = self.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || {
            engines.reconcile_install(engine);
            engines.reconcile_pool(engine);
        })
        .await
        {
            tracing::warn!(%engine, %error, "reconciling an engine's install");
        }
        if self.binary(engine).is_none() {
            return;
        }
        self.check_sign_in(engine).await;
        if let Err(error) = self.refresh_models(engine).await {
            tracing::info!(%engine, error = diagnostics::chain(&error), "couldn't list models");
        }
        self.refresh_usage(engine, true).await;
        self.check_pooled(engine, true).await;
    }

    pub async fn refresh_all_usage(&self, engine: EngineId) {
        let host = Host::current();
        let primary = self
            .usage_readers(host)
            .filter(|reader| *reader == engine)
            .map(|engine| self.refresh_usage(engine, true));
        let pooled: Vec<_> = self.pooled_usage_readers(engine, host).collect();
        futures::join!(
            futures::future::join_all(primary),
            futures::future::join_all(
                pooled
                    .iter()
                    .map(|account| self.refresh_pooled_usage(engine, account, true)),
            ),
        );
    }

    fn usage_readers(&self, host: Host) -> impl Iterator<Item = EngineId> {
        EngineId::ALL.into_iter().filter(move |engine| {
            crate::has_usage_reader(*engine)
                && self.binary(*engine).is_some()
                && !self.slot(*engine).sign_in.signed_out_claude_on_wsl(host)
        })
    }

    fn usage_deadline(&self, host: Host) -> Option<tokio::time::Instant> {
        self.usage_readers(host)
            .map(|engine| self.inner.usage.due_at(engine))
            .chain(self.pooled_usage_due_at(host))
            .min()
    }

    async fn keep_usage_fresh(&self) {
        let _backfills: Vec<tokio_util::task::AbortOnDropHandle<()>> = EngineId::ALL
            .into_iter()
            .filter(|engine| crate::usage::Forecaster::backfills(*engine))
            .filter_map(|engine| {
                let forecaster = self.inner.forecaster.clone()?;
                let engines = self.clone();
                Some(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
                    async move {
                        let home = engines.home(engine);
                        if let Err(error) = tokio::task::spawn_blocking(move || {
                            forecaster.backfill(engine, &home);
                        })
                        .await
                        {
                            tracing::warn!(%engine, %error, "backfilling usage history");
                        }
                        let before = engines.inner.usage.cached(engine);
                        engines.forecast_usage(engine).await;
                        let after = engines.inner.usage.cached(engine);
                        if after != before {
                            engines.publish_usage(engine, after, true);
                        }
                    },
                )))
            })
            .collect();
        let host = Host::current();
        let mut changes = self.subscribe();
        loop {
            let next = self.usage_deadline(host);
            tokio::select! {
                () = until(next) => {}
                change = changes.recv() => match change {
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        unreachable!("invariant: engine statuses outlive the usage refresher that holds the engines")
                    }
                },
            }
            let now = tokio::time::Instant::now();
            let due = self
                .usage_readers(host)
                .filter(|engine| self.inner.usage.due_at(*engine) <= now)
                .map(|engine| self.refresh_usage(engine, false));
            futures::join!(
                futures::future::join_all(due),
                self.refresh_due_pooled_usage(host, now),
            );
        }
    }

    pub async fn keep_fresh(&self) {
        tokio::join!(self.keep_usage_fresh(), self.keep_models_discovered());
    }

    async fn keep_models_discovered(&self) {
        let mut changes = self.subscribe();
        loop {
            let next = EngineId::ALL
                .into_iter()
                .filter_map(|engine| self.discovery_retry_at(engine))
                .min();
            tokio::select! {
                () = until(next) => {}
                change = changes.recv() => match change {
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        unreachable!("invariant: engine statuses outlive the discovery retrier that holds the engines")
                    }
                },
            }
            let now = tokio::time::Instant::now();
            for engine in EngineId::ALL {
                if self.claim_due_discovery_retry(engine, now)
                    && let Err(error) = self.retry_models(engine, Host::current()).await
                {
                    tracing::info!(%engine, error = diagnostics::chain(&error), "retried model discovery failed");
                }
            }
        }
    }

    pub async fn check_sign_in(&self, engine: EngineId) -> SignInState {
        let sign_in = &self.slot(engine).sign_in;
        if let Some(lease) = self.lease(engine) {
            let before = self.sign_in_state(engine);
            sign_in.check(lease.path()).await;
            let after = self.sign_in_state(engine);
            if after != before {
                self.publish_sign_in(engine, after);
            }
        }
        sign_in.state()
    }

    pub fn login(&self, engine: EngineId) -> Result<(), NotInstalled> {
        let lease = self.lease(engine).ok_or(NotInstalled { engine })?;
        self.follow_sign_in(engine);
        self.invalidate_models(engine);
        self.slot(engine).sign_in.login_leased(lease);
        Ok(())
    }

    pub fn login_api_key(
        &self,
        engine: EngineId,
        key: artisan_api::Secret,
    ) -> Result<(), NotInstalled> {
        let lease = self.lease(engine).ok_or(NotInstalled { engine })?;
        self.follow_sign_in(engine);
        self.invalidate_models(engine);
        self.slot(engine).sign_in.api_key_leased(lease, key);
        Ok(())
    }

    pub async fn submit_login_code(
        &self,
        engine: EngineId,
        code: &str,
    ) -> Result<(), crate::account::SubmitCodeError> {
        self.slot(engine).sign_in.submit_code(code).await
    }

    pub fn cancel_login(&self, engine: EngineId) {
        self.follow_sign_in(engine);
        self.slot(engine).sign_in.cancel_login();
    }

    pub fn logout(&self, engine: EngineId) -> Result<(), NotInstalled> {
        let lease = self.lease(engine).ok_or(NotInstalled { engine })?;
        self.follow_sign_in(engine);
        self.invalidate_models(engine);
        self.slot(engine).sign_in.logout_leased(lease);
        self.inner.usage.invalidate(engine);
        Ok(())
    }

    pub async fn refresh_usage(&self, engine: EngineId, force: bool) -> Option<UsageLimits> {
        let Some(lease) = self.lease(engine) else {
            self.inner.usage.unreadable(engine);
            return None;
        };
        let before_usage = self.inner.usage.cached(engine);
        let before_sign_in = self.sign_in_state(engine);
        let usage = self
            .inner
            .usage
            .read(engine, lease.path(), &self.home(engine), force)
            .await;
        let after_sign_in = self.sign_in_state(engine);
        if after_sign_in != before_sign_in {
            self.publish_sign_in(engine, after_sign_in);
        }
        self.forecast_usage(engine).await;
        let after_usage = self.inner.usage.cached(engine);
        let changed = after_usage != before_usage;
        self.publish_usage(engine, after_usage, changed);
        usage
    }

    async fn forecast_usage(&self, engine: EngineId) {
        let (Some(forecaster), Some(limits)) = (
            self.inner.forecaster.clone(),
            self.inner.usage.cached(engine),
        ) else {
            return;
        };
        let home = self.home(engine);
        let read_at = limits.read_at;
        let forecasts = tokio::task::spawn_blocking(move || {
            if crate::usage::Forecaster::backfills(engine) {
                forecaster.try_backfill(engine, &home);
            }
            forecaster.forecast(engine, &limits, artisan_api::now())
        })
        .await;
        match forecasts {
            Ok(Ok(forecasts)) => self.inner.usage.set_forecasts(engine, read_at, forecasts),
            Ok(Err(error)) => {
                tracing::warn!(%engine, error = diagnostics::chain(&error), "forecasting usage");
            }
            Err(error) => tracing::warn!(%engine, %error, "forecasting usage"),
        }
    }

    pub fn materialize(
        &self,
        engine: EngineId,
        customisation: Customisation,
        offered: impl FnOnce(Vec<McpServer>) -> Vec<McpServer>,
    ) -> Result<Launch, crate::MaterializeError> {
        crate::materialize(engine, &self.home(engine), customisation, offered)
    }

    fn follow_sign_in(&self, engine: EngineId) {
        let mut owner = super::lock(&self.slot(engine).sign_in_follower);
        if owner.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let mut changes = self.slot(engine).sign_in.subscribe();
        let weak = std::sync::Arc::downgrade(&self.inner);
        *owner = Some(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
            async move {
                while changes.changed().await.is_ok() {
                    let state = changes.borrow_and_update().clone();
                    let Some(inner) = weak.upgrade() else { break };
                    let engines = Self { inner };
                    let settled = matches!(
                        state,
                        SignInState::SignedIn { .. }
                            | SignInState::SignedOut
                            | SignInState::Failed { .. }
                    );
                    if settled {
                        engines.inner.usage.invalidate(engine);
                    }
                    engines.publish_sign_in(engine, engines.sign_in_state(engine));
                    if !settled {
                        continue;
                    }
                    if matches!(state, SignInState::SignedIn { .. })
                        || (engine == EngineId::OpenCode && matches!(state, SignInState::SignedOut))
                    {
                        if let Err(error) = engines.refresh_models(engine).await {
                            tracing::info!(%engine, error = diagnostics::chain(&error), "couldn't refresh models after sign-in");
                        }
                        engines.refresh_usage(engine, true).await;
                    } else {
                        engines.invalidate_models(engine);
                        engines.publish(engine);
                    }
                }
            },
        )));
    }
}

async fn until(due: Option<tokio::time::Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[cfg(unix)]
#[path = "../../tests/manager/accounts.rs"]
mod tests;
