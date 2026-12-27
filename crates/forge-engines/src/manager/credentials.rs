mod files;
mod login;
mod opencode;
mod renewal;
mod slot;

pub use login::Login;
pub use renewal::{RenewError, Renewal};
pub use slot::{InvalidSlot, Slot};

use super::{Engines, lock, pooled::Pooled};
use artisan_api::{EngineId, Plan, PlanReading, Seat, Secret, SignInState};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error("inspect the engine login at {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("leave linked or special file {} alone", path.display())]
    Linked { path: PathBuf },
    #[error("the {engine} login is too large to sync")]
    TooLarge { engine: EngineId },
    #[error("decode the {engine} login")]
    Decode {
        engine: EngineId,
        #[source]
        source: serde_json::Error,
    },
    #[error("encode the {engine} login")]
    Encode {
        engine: EngineId,
        #[source]
        source: serde_json::Error,
    },
    #[error("the {engine} login is local to this computer")]
    Unsupported { engine: EngineId },
    #[error(transparent)]
    Write(#[from] artisan_paths::private::PrivateFileError),
    #[error("remove the engine login at {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("run the OpenCode credential {operation} command")]
    Command {
        operation: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("OpenCode refused credential {operation}")]
    Refused { operation: &'static str },
    #[error("import the OpenCode login")]
    Import(#[source] io::Error),
    #[error("start OpenCode credential import")]
    Start(#[source] crate::process::SpawnError),
    #[error("OpenCode credential import timed out")]
    Timeout(#[source] tokio::time::error::Elapsed),
    #[error("generate an OpenCode credential id")]
    Generate(#[source] getrandom::Error),
    #[error("the account changed while syncing {engine}")]
    Changed { engine: EngineId },
    #[error("{engine} is not installed")]
    Missing { engine: EngineId },
    #[error("link shared settings for {engine}")]
    Settings {
        engine: EngineId,
        #[source]
        source: crate::pool::OverlayError,
    },
    #[error("remove the pooled {engine} login")]
    Retire {
        engine: EngineId,
        #[source]
        source: crate::pool::RetireAccountError,
    },
    #[error("the {engine} login was not accepted")]
    Rejected { engine: EngineId },
    #[error("access the Keychain item {service}")]
    Keychain {
        service: String,
        #[source]
        source: io::Error,
    },
    #[error("the Keychain refused the item {service} with {status}")]
    KeychainRefused {
        service: String,
        status: std::process::ExitStatus,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stored {
    Absent,
    Revoked,
    Present(Login),
}

impl Stored {
    #[must_use]
    pub const fn login(&self) -> Option<&Login> {
        match self {
            Self::Present(login) => Some(login),
            Self::Absent | Self::Revoked => None,
        }
    }
}

impl From<Option<Login>> for Stored {
    fn from(login: Option<Login>) -> Self {
        login.map_or(Self::Absent, Self::Present)
    }
}

pub(crate) fn key(engine: EngineId, home: &Path) -> Option<Login> {
    if !matches!(engine, EngineId::Claude | EngineId::Antigravity) {
        return None;
    }
    match files::load_key(engine, home) {
        Ok(key) => key,
        Err(error) => {
            tracing::warn!(%engine, %error, "cannot read the engine API key");
            None
        }
    }
}

pub(crate) fn attach(command: &mut tokio::process::Command, engine: EngineId, home: &Path) {
    if let Some(login) = key(engine, home) {
        let variable = match engine {
            EngineId::Claude => {
                command
                    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
                    .env_remove("ANTHROPIC_AUTH_TOKEN");
                "ANTHROPIC_API_KEY"
            }
            EngineId::Antigravity => "GEMINI_API_KEY",
            EngineId::Codex | EngineId::OpenCode => {
                unreachable!("only Claude and Gemini use environment keys")
            }
        };
        command.env(variable, login.contents().expose());
    }
}

pub(crate) fn key_status() -> SignInState {
    SignInState::SignedIn {
        account: Some("API Key".into()),
        plan: Some(PlanReading::Known { plan: Plan::ApiKey }),
    }
}

pub(crate) fn remove_key(engine: EngineId, home: &Path) -> Result<(), AccessError> {
    files::remove_key(home, engine)
}

pub(crate) async fn set_key(
    engine: EngineId,
    binary: &Path,
    home: &Path,
    key: Secret,
) -> Result<(), AccessError> {
    match engine {
        EngineId::Claude | EngineId::Antigravity => {
            files::save(home, &Login::api_key(engine, key)?)
        }
        EngineId::OpenCode => opencode::set_key(binary, home, &key).await,
        EngineId::Codex => unreachable!("ChatGPT reads the API key from standard input"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Duplicate {
    pub kept: Slot,
    pub extra: Slot,
}

impl Engines {
    pub async fn duplicate_accounts(
        &self,
        engine: EngineId,
    ) -> Result<Vec<Duplicate>, AccessError> {
        let accounts = self.pooled_account_ids(engine);
        if accounts.is_empty() {
            return Ok(Vec::new());
        }
        let primary = Slot::primary(engine);
        let mut kept: Vec<(Slot, Login)> = Vec::new();
        if let Stored::Present(login) = self.credential(&primary).await? {
            kept.push((primary, login));
        }
        let mut duplicates = Vec::new();
        for account in accounts {
            let slot = match Slot::pooled(engine, account.clone()) {
                Ok(slot) => slot,
                Err(error) => {
                    tracing::debug!(%engine, %account, %error, "an account that never syncs is not merged");
                    continue;
                }
            };
            let Stored::Present(login) = self.credential(&slot).await? else {
                continue;
            };
            match kept
                .iter()
                .find(|(_, first)| first.same_subscription(&login))
            {
                Some((first, _)) => duplicates.push(Duplicate {
                    kept: first.clone(),
                    extra: slot,
                }),
                None => kept.push((slot, login)),
            }
        }
        Ok(duplicates)
    }

    pub async fn merge_duplicate(&self, duplicate: &Duplicate) -> Result<(), AccessError> {
        let kept = self.credential(&duplicate.kept).await?;
        let extra = self.credential(&duplicate.extra).await?;
        if let (Some(first), Some(second)) = (kept.login(), extra.login())
            && first.age_against(second) == Some(std::cmp::Ordering::Less)
        {
            self.replace_credential(&duplicate.kept, Some(first), Some(second))
                .await?;
        }
        self.replace_credential(&duplicate.extra, extra.login(), None)
            .await
    }

    fn login_home(&self, slot: &Slot) -> PathBuf {
        match slot.seat() {
            Seat::Primary => self.home(slot.engine()),
            Seat::Pooled { account } => self
                .inner
                .layout
                .pooled_accounts(slot.engine())
                .join(account.as_str()),
        }
    }

    fn login_target(&self, slot: &Slot) -> Option<Arc<crate::SignIn>> {
        match slot.seat() {
            Seat::Primary => Some(Arc::clone(&self.slot(slot.engine()).sign_in)),
            Seat::Pooled { account } => self
                .pooled_accounts(slot.engine())
                .into_iter()
                .find(|pooled| pooled.id == *account)
                .map(|pooled| Arc::clone(&pooled.sign_in)),
        }
    }

    pub async fn seat_credential(
        &self,
        engine: EngineId,
        seat: &Seat,
    ) -> Result<Stored, AccessError> {
        self.credential(&Slot::seated(engine, seat.clone())).await
    }

    pub async fn credential(&self, slot: &Slot) -> Result<Stored, AccessError> {
        let engine = slot.engine();
        if self
            .login_target(slot)
            .is_some_and(|target| matches!(target.state(), SignInState::LoggingIn { .. }))
        {
            return Err(AccessError::Changed { engine });
        }
        let home = self.login_home(slot);
        if engine == EngineId::OpenCode {
            let folder = files::check(&home, "data/opencode")?;
            match folder.try_exists() {
                Ok(false) => return Ok(Stored::Absent),
                Ok(true) => {}
                Err(source) => {
                    return Err(AccessError::Read {
                        path: folder,
                        source,
                    });
                }
            }
            let lease = self.lease(engine).ok_or(AccessError::Missing { engine })?;
            opencode::load(lease.path(), &home).await.map(Stored::from)
        } else {
            files::load(engine, &home)
        }
    }

    pub async fn verify_login(&self, slot: &Slot) -> Result<SignInState, AccessError> {
        let engine = slot.engine();
        let lease = self.lease(engine).ok_or(AccessError::Missing { engine })?;
        match self.login_target(slot) {
            Some(target) if matches!(target.state(), SignInState::LoggingIn { .. }) => {
                Err(AccessError::Changed { engine })
            }
            Some(target) => {
                let before = target.state();
                target.check(lease.path()).await;
                let after = target.state();
                if after != before {
                    self.publish(engine);
                }
                Ok(after)
            }
            None => Ok(SignInState::SignedOut),
        }
    }

    fn register_login(&self, slot: &Slot, home: &Path) -> Result<(), AccessError> {
        if let Seat::Pooled { account } = slot.seat() {
            let engine = slot.engine();
            crate::pool::sync_overlay(engine, &self.home(engine), home)
                .map_err(|source| AccessError::Settings { engine, source })?;
            files::remove_file(files::check(home, crate::pool::RETIRED_MARKER)?)?;
            let mut accounts = lock(&self.slot(engine).pooled);
            if !accounts.iter().any(|pooled| pooled.id == *account) {
                accounts.push(Pooled::new(engine, account.clone(), home.to_path_buf()));
            }
        }
        Ok(())
    }

    pub fn reconcile_login(&self, slot: &Slot) -> Result<(), AccessError> {
        let Seat::Pooled { account } = slot.seat() else {
            return Ok(());
        };
        let engine = slot.engine();
        let home = self.login_home(slot);
        let marker = files::check(&home, crate::pool::RETIRED_MARKER)?;
        if marker.try_exists().map_err(|source| AccessError::Read {
            path: marker,
            source,
        })? {
            lock(&self.slot(engine).pooled).retain(|kept| kept.id != *account);
        } else if self.login_target(slot).is_none() && files::load(engine, &home)? != Stored::Absent
        {
            self.register_login(slot, &home)?;
        }
        Ok(())
    }

    async fn update_login(
        &self,
        slot: &Slot,
        binary: &Path,
        expected: Option<&Login>,
        next: Option<&Login>,
    ) -> Result<(), AccessError> {
        let engine = slot.engine();
        let home = self.login_home(slot);
        if self.credential(slot).await?.login() != expected {
            return Err(AccessError::Changed { engine });
        }
        if engine == EngineId::OpenCode {
            opencode::replace(binary, &home, expected, next).await?;
        } else if let Some(login) = next {
            self.register_login(slot, &home)?;
            files::save(&home, login)?;
        } else {
            files::remove(&home, engine)?;
        }
        self.inner.usage.invalidate(engine);
        self.invalidate_models(engine);
        Ok(())
    }

    async fn check_update(&self, slot: &Slot, removed: bool) -> Result<SignInState, AccessError> {
        let engine = slot.engine();
        let status = self.verify_login(slot).await?;
        if removed
            && matches!(status, SignInState::SignedOut)
            && let Seat::Pooled { account } = slot.seat()
        {
            crate::pool::mark_retired(engine, account, &self.login_home(slot))
                .map_err(|source| AccessError::Retire { engine, source })?;
            lock(&self.slot(engine).pooled).retain(|kept| kept.id != *account);
        }
        self.publish(engine);
        Ok(status)
    }

    pub async fn replace_credential(
        &self,
        slot: &Slot,
        expected: Option<&Login>,
        next: Option<&Login>,
    ) -> Result<(), AccessError> {
        let engine = slot.engine();
        let lease = self.lease(engine).ok_or(AccessError::Missing { engine })?;
        if next.is_some_and(|login| login.engine() != engine) {
            return Err(AccessError::Unsupported { engine });
        }
        if expected.is_none()
            && next.is_some()
            && !matches!(self.verify_login(slot).await?, SignInState::SignedOut)
        {
            return Err(AccessError::Changed { engine });
        }
        self.update_login(slot, lease.path(), expected, next)
            .await?;
        let status = self.check_update(slot, next.is_none()).await?;
        if next.is_some() && !matches!(status, SignInState::SignedIn { .. }) {
            self.update_login(slot, lease.path(), next, expected)
                .await?;
            self.check_update(slot, expected.is_none()).await?;
            return Err(AccessError::Rejected { engine });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/manager/credentials.rs"]
mod tests;
