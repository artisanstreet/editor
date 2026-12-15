use super::{Engines, lock};
use crate::vault::Credential;
use artisan_api::{EngineId, SignInState, VaultStatus};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Managed {
    Inactive(InactiveVault),
    Saved {
        vault: String,
        credential: Credential,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InactiveVault {
    Unavailable,
    Empty,
    Waiting,
    Paused,
    Blocked,
}

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error("read this computer's vault preference for {engine}")]
    Read {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error("save this computer's vault preference")]
    Write(#[from] crate::home::WriteError),
    #[error("remove this computer's vault preference")]
    Remove(#[from] crate::home::RemoveError),
    #[error("invalid vault credential for {0}")]
    Invalid(EngineId),
}

const PAUSE: &str = "vault-paused";

impl Engines {
    pub async fn vault_sync_guard(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.inner.vault_sync.lock().await
    }

    #[must_use]
    pub fn vault_status(&self, engine: EngineId) -> Option<VaultStatus> {
        match &*lock(&self.slot(engine).managed) {
            Managed::Inactive(InactiveVault::Unavailable) => None,
            Managed::Inactive(InactiveVault::Waiting) => Some(VaultStatus::Waiting),
            Managed::Inactive(InactiveVault::Blocked) => Some(VaultStatus::Blocked),
            Managed::Inactive(InactiveVault::Paused) => Some(VaultStatus::Paused),
            Managed::Inactive(InactiveVault::Empty) => Some(VaultStatus::Empty),
            Managed::Saved { .. } => Some(VaultStatus::Saved),
        }
    }

    pub fn resume_vault(&self, engine: EngineId) -> Result<(), AccessError> {
        crate::home::remove(
            &crate::home::forge_records(&self.home(engine)),
            Path::new(PAUSE),
        )?;
        Ok(())
    }

    pub fn pause_vault(&self, engine: EngineId) -> Result<bool, AccessError> {
        let vault = match &*lock(&self.slot(engine).managed) {
            Managed::Saved { vault, .. } => vault.clone(),
            Managed::Inactive(_) => return Ok(false),
        };
        let home = crate::home::forge_records(&self.home(engine));
        crate::home::write(&home, Path::new(PAUSE), vault.as_bytes(), 0o600)?;
        let active = self.vault_credential(engine).is_some();
        self.clear_vault(engine, InactiveVault::Paused);
        Ok(active)
    }

    pub fn clear_vault(&self, engine: EngineId, state: InactiveVault) {
        let previous = std::mem::replace(
            &mut *lock(&self.slot(engine).managed),
            Managed::Inactive(state),
        );
        match previous {
            Managed::Inactive(before) if before == state => return,
            Managed::Saved { .. }
                if matches!(self.slot(engine).sign_in.state(), SignInState::SignedOut) =>
            {
                self.invalidate_models(engine);
                self.inner.usage.invalidate(engine);
            }
            Managed::Inactive(_) | Managed::Saved { .. } => {}
        }
        self.publish(engine);
    }

    pub async fn supply_vault(
        &self,
        vault: &str,
        credential: Credential,
    ) -> Result<(), AccessError> {
        let engine = credential.engine();
        if !credential.valid() {
            return Err(AccessError::Invalid(engine));
        }
        let home = crate::home::forge_records(&self.home(engine));
        let paused = crate::home::read(&home, Path::new(PAUSE))
            .map_err(|source| AccessError::Read { engine, source })?;
        if paused.as_deref() == Some(vault.as_bytes()) {
            self.clear_vault(engine, InactiveVault::Paused);
            return Ok(());
        }
        let probing = self.binary(engine).is_some()
            && matches!(self.slot(engine).sign_in.state(), SignInState::Unknown);
        if probing {
            self.reconcile_install(engine);
            self.check_sign_in(engine).await;
        }
        let next = Managed::Saved {
            vault: vault.to_owned(),
            credential,
        };
        if *lock(&self.slot(engine).managed) == next {
            if probing && self.vault_credential(engine).is_some() {
                self.models_changed(engine);
                self.publish(engine);
            }
            return Ok(());
        }
        if engine == EngineId::Antigravity {
            crate::home::write(
                &home,
                Path::new("vault/.gemini/antigravity-cli/settings.json"),
                br#"{"modelProvider":"gemini"}"#,
                0o600,
            )?;
        }
        *lock(&self.slot(engine).managed) = next;
        if self.vault_credential(engine).is_some() {
            self.inner.usage.invalidate(engine);
            self.models_changed(engine);
        }
        self.publish(engine);
        Ok(())
    }

    #[must_use]
    pub fn vault_credential(&self, engine: EngineId) -> Option<Credential> {
        let slot = self.slot(engine);
        if !matches!(slot.sign_in.state(), SignInState::SignedOut) {
            return None;
        }
        match &*lock(&slot.managed) {
            Managed::Saved { credential, .. } => Some(credential.clone()),
            Managed::Inactive(_) => None,
        }
    }

    pub(super) fn primary_sign_in(&self, engine: EngineId) -> SignInState {
        let slot = self.slot(engine);
        match slot.sign_in.state() {
            SignInState::SignedOut if self.vault_status(engine) == Some(VaultStatus::Saved) => {
                SignInState::SignedIn {
                    account: Some("Artisan Editor vault".to_owned()),
                    plan: None,
                }
            }
            state @ (SignInState::Unknown
            | SignInState::SignedOut
            | SignInState::LoggingIn { .. }
            | SignInState::SignedIn { .. }
            | SignInState::Failed { .. }) => super::with_plan(state, self.inner.usage.plan(engine)),
        }
    }
}
