use super::{Engines, lock};
use crate::pool::{self, CreateAccountError, RetireAccountError};
use crate::wsl::Host;
use artisan_api::{AccountId, AccountStatus, EngineId, SignInState};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_util::task::AbortOnDropHandle;

#[derive(Debug)]
pub(super) struct Pooled {
    pub(super) id: AccountId,
    pub(super) home: PathBuf,
    pub(super) sign_in: Arc<crate::SignIn>,
    pub(super) usage: crate::UsageCache,
    follower: Mutex<Option<AbortOnDropHandle<()>>>,
}

impl Pooled {
    pub(super) fn new(engine: EngineId, id: AccountId, home: PathBuf) -> Arc<Self> {
        let sign_in = crate::SignIn::new(engine, home.clone());
        Arc::new(Self {
            id,
            home,
            sign_in,
            usage: crate::UsageCache::new(super::accounts::USAGE_TTL),
            follower: Mutex::new(None),
        })
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        self.sign_in.stop_owner();
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AddAccountError {
    #[error("{} doesn't pool accounts", engine.display_name())]
    Unpooled { engine: EngineId },
    #[error(transparent)]
    NotInstalled(super::NotInstalled),
    #[error(transparent)]
    Create(CreateAccountError),
}

#[derive(Debug, thiserror::Error)]
#[error("{} has no account {account}", engine.display_name())]
pub struct UnknownAccount {
    pub engine: EngineId,
    pub account: AccountId,
}

#[derive(Debug, thiserror::Error)]
pub enum PooledLoginCodeError {
    #[error(transparent)]
    Unknown(UnknownAccount),
    #[error("submit the sign-in code for {} account {account}", engine.display_name())]
    Submit {
        engine: EngineId,
        account: AccountId,
        #[source]
        source: crate::account::SubmitCodeError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SetPoolingError {
    #[error(transparent)]
    Unknown(UnknownAccount),
    #[error(transparent)]
    Mark(pool::MarkPoolingError),
}

#[derive(Debug, thiserror::Error)]
pub enum RemoveAccountError {
    #[error(transparent)]
    Unknown(UnknownAccount),
    #[error(transparent)]
    Retire(RetireAccountError),
    #[error(transparent)]
    Key(super::credentials::AccessError),
}

pub(super) fn load(layout: &crate::install::Layout, engine: EngineId) -> Vec<Arc<Pooled>> {
    if !engine.pools_accounts() {
        return Vec::new();
    }
    let folder = layout.pooled_accounts(engine);
    let ids = pool::list(&folder).unwrap_or_else(|error| {
        tracing::warn!(%engine, error = %diagnostics::chain(&error), "couldn't list pooled accounts");
        Vec::new()
    });
    ids.into_iter()
        .map(|id| {
            let home = folder.join(id.as_str());
            if let Err(error) = pool::sync_overlay(engine, &layout.home(engine), &home) {
                tracing::warn!(%engine, account = %id, error = %diagnostics::chain(&error), "couldn't link a pooled account to the shared configuration");
            }
            Pooled::new(engine, id, home)
        })
        .collect()
}

impl Engines {
    pub(super) fn pooled_accounts(&self, engine: EngineId) -> Vec<Arc<Pooled>> {
        lock(&self.slot(engine).pooled).clone()
    }

    #[must_use]
    pub fn pooled_account_ids(&self, engine: EngineId) -> Vec<AccountId> {
        lock(&self.slot(engine).pooled)
            .iter()
            .map(|account| account.id.clone())
            .collect()
    }

    pub(super) fn pooled_account(
        &self,
        engine: EngineId,
        account: &AccountId,
    ) -> Result<Arc<Pooled>, UnknownAccount> {
        lock(&self.slot(engine).pooled)
            .iter()
            .find(|pooled| pooled.id == *account)
            .cloned()
            .ok_or_else(|| UnknownAccount {
                engine,
                account: account.clone(),
            })
    }

    #[must_use]
    pub fn pooled_sign_ins(&self, engine: EngineId) -> Vec<(AccountId, SignInState)> {
        self.pooled_accounts(engine)
            .iter()
            .map(|account| {
                let sign_in = super::with_plan(account.sign_in.state(), account.usage.plan(engine));
                (account.id.clone(), sign_in)
            })
            .collect()
    }

    pub(super) fn pooled_statuses(&self, engine: EngineId) -> Vec<AccountStatus> {
        self.pooled_accounts(engine)
            .iter()
            .map(|pooled| AccountStatus {
                pooling: pool::pooling(&pool::pooled_marker(&pooled.home)),
                id: pooled.id.clone(),
                sign_in: super::with_plan(pooled.sign_in.state(), pooled.usage.plan(engine)),
                usage: pooled.usage.cached(engine),
            })
            .collect()
    }

    pub fn add_account(&self, engine: EngineId) -> Result<AccountId, AddAccountError> {
        if !engine.pools_accounts() {
            return Err(AddAccountError::Unpooled { engine });
        }
        let lease =
            self.lease(engine)
                .ok_or(AddAccountError::NotInstalled(super::NotInstalled {
                    engine,
                }))?;
        let mut accounts = lock(&self.slot(engine).pooled);
        let (id, home) = pool::create(
            engine,
            &self.inner.layout.pooled_accounts(engine),
            &self.home(engine),
        )
        .map_err(AddAccountError::Create)?;
        let pooled = Pooled::new(engine, id.clone(), home);
        accounts.push(Arc::clone(&pooled));
        drop(accounts);
        self.follow_pooled(engine, &pooled);
        pooled.sign_in.login_leased(lease);
        self.publish(engine);
        Ok(id)
    }

    pub async fn pooled_login_code(
        &self,
        engine: EngineId,
        account: &AccountId,
        code: &str,
    ) -> Result<(), PooledLoginCodeError> {
        let pooled = self
            .pooled_account(engine, account)
            .map_err(PooledLoginCodeError::Unknown)?;
        pooled
            .sign_in
            .submit_code(code)
            .await
            .map_err(|source| PooledLoginCodeError::Submit {
                engine,
                account: account.clone(),
                source,
            })
    }

    pub fn cancel_pooled_login(
        &self,
        engine: EngineId,
        account: &AccountId,
    ) -> Result<(), UnknownAccount> {
        let pooled = self.pooled_account(engine, account)?;
        self.follow_pooled(engine, &pooled);
        pooled.sign_in.cancel_login();
        Ok(())
    }

    pub fn remove_account(
        &self,
        engine: EngineId,
        account: &AccountId,
    ) -> Result<(), RemoveAccountError> {
        let pooled = self
            .pooled_account(engine, account)
            .map_err(RemoveAccountError::Unknown)?;
        pooled.sign_in.cancel_login();
        if engine == EngineId::Claude {
            super::credentials::remove_key(engine, &pooled.home)
                .map_err(RemoveAccountError::Key)?;
        }
        pool::retire(engine, account, &pooled.home).map_err(RemoveAccountError::Retire)?;
        lock(&self.slot(engine).pooled).retain(|kept| kept.id != *account);
        self.publish(engine);
        Ok(())
    }

    pub(super) fn pooling_marker(
        &self,
        engine: EngineId,
        seat: &artisan_api::Seat,
    ) -> Result<PathBuf, UnknownAccount> {
        match seat {
            artisan_api::Seat::Primary => Ok(pool::primary_marker(
                &self.inner.layout.pooled_accounts(engine),
            )),
            artisan_api::Seat::Pooled { account } => self
                .pooled_account(engine, account)
                .map(|pooled| pool::pooled_marker(&pooled.home)),
        }
    }

    pub fn set_pooling(
        &self,
        engine: EngineId,
        seat: &artisan_api::Seat,
        pooling: artisan_api::Pooling,
    ) -> Result<(), SetPoolingError> {
        let marker = self
            .pooling_marker(engine, seat)
            .map_err(SetPoolingError::Unknown)?;
        pool::mark(&marker, pooling).map_err(SetPoolingError::Mark)?;
        self.publish(engine);
        Ok(())
    }

    pub(super) fn reconcile_pool(&self, engine: EngineId) {
        if !engine.pools_accounts() {
            return;
        }
        let folder = self.inner.layout.pooled_accounts(engine);
        let mut accounts = lock(&self.slot(engine).pooled);
        let ids = match pool::list(&folder) {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(%engine, error = %diagnostics::chain(&error), "couldn't refresh pooled accounts");
                return;
            }
        };
        let before = accounts.len();
        accounts.retain(|account| ids.binary_search(&account.id).is_ok());
        let mut changed = accounts.len() != before;
        for id in ids {
            if !accounts.iter().any(|account| account.id == id) {
                let home = folder.join(id.as_str());
                accounts.push(Pooled::new(engine, id, home));
                changed = true;
            }
        }
        drop(accounts);
        if changed {
            self.publish(engine);
        }
    }

    pub async fn check_accounts(&self, engine: EngineId) {
        self.check_sign_in(engine).await;
        self.check_pooled(engine, false).await;
    }

    pub(super) async fn check_pooled(&self, engine: EngineId, with_usage: bool) {
        for pooled in self.pooled_accounts(engine) {
            let Some(lease) = self.lease(engine) else {
                return;
            };
            if let Err(error) = pool::sync_overlay(engine, &self.home(engine), &pooled.home) {
                tracing::warn!(%engine, account = %pooled.id, error = %diagnostics::chain(&error), "couldn't link a pooled account to the shared configuration");
            }
            let before = pooled.sign_in.state();
            pooled.sign_in.check(lease.path()).await;
            if pooled.sign_in.state() != before {
                self.publish(engine);
            }
            if with_usage {
                self.refresh_pooled_usage(engine, &pooled, true).await;
            }
        }
    }

    pub(super) async fn refresh_pooled_usage(
        &self,
        engine: EngineId,
        pooled: &Pooled,
        force: bool,
    ) {
        let Some(lease) = self.lease(engine) else {
            pooled.usage.unreadable(engine);
            return;
        };
        let before = (pooled.usage.cached(engine), pooled.usage.plan(engine));
        pooled
            .usage
            .read(engine, lease.path(), &pooled.home, force)
            .await;
        if (pooled.usage.cached(engine), pooled.usage.plan(engine)) != before {
            self.publish(engine);
        }
    }

    pub(super) fn pooled_usage_readers(
        &self,
        engine: EngineId,
        host: Host,
    ) -> impl Iterator<Item = Arc<Pooled>> {
        self.pooled_accounts(engine)
            .into_iter()
            .filter(move |account| !account.sign_in.signed_out_claude_on_wsl(host))
    }

    pub(super) fn pooled_usage_due_at(&self, host: Host) -> Option<tokio::time::Instant> {
        EngineId::ALL
            .into_iter()
            .filter(|engine| self.binary(*engine).is_some())
            .flat_map(|engine| {
                self.pooled_usage_readers(engine, host)
                    .map(move |pooled| pooled.usage.due_at(engine))
            })
            .min()
    }

    pub(super) async fn refresh_due_pooled_usage(&self, host: Host, now: tokio::time::Instant) {
        let due = EngineId::ALL
            .into_iter()
            .filter(|engine| self.binary(*engine).is_some())
            .flat_map(|engine| {
                self.pooled_usage_readers(engine, host)
                    .filter(move |pooled| pooled.usage.due_at(engine) <= now)
                    .map(move |pooled| async move {
                        self.refresh_pooled_usage(engine, &pooled, false).await;
                    })
            });
        futures::future::join_all(due).await;
    }

    fn follow_pooled(&self, engine: EngineId, pooled: &Arc<Pooled>) {
        let mut owner = lock(&pooled.follower);
        if owner.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let mut changes = pooled.sign_in.subscribe();
        let weak_engines = Arc::downgrade(&self.inner);
        let weak_pooled = Arc::downgrade(pooled);
        *owner = Some(AbortOnDropHandle::new(tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let state = changes.borrow_and_update().clone();
                let (Some(inner), Some(pooled)) = (weak_engines.upgrade(), weak_pooled.upgrade())
                else {
                    break;
                };
                let engines = Self { inner };
                let settled = matches!(
                    state,
                    SignInState::SignedIn { .. }
                        | SignInState::SignedOut
                        | SignInState::Failed { .. }
                );
                if settled {
                    pooled.usage.invalidate(engine);
                }
                engines.publish(engine);
                if matches!(state, SignInState::SignedIn { .. }) {
                    engines.refresh_pooled_usage(engine, &pooled, true).await;
                }
            }
        })));
    }
}
