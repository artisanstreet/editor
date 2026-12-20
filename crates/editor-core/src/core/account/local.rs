use super::{Account, AccountPhase};
#[cfg(not(target_arch = "wasm32"))]
use super::{AccountFile, EditorFiles, config_file};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LocalAccount {
    SettingUp,
    Active { marketplace: bool },
    Upgrading { marketplace: bool },
}

impl LocalAccount {
    pub(super) const fn standalone(self) -> bool {
        matches!(self, Self::SettingUp | Self::Active { .. })
    }
}

impl Account {
    #[must_use]
    pub fn is_local(&self) -> bool {
        super::HAS_LOCAL_FORGE
            && match self.local {
                Some(LocalAccount::SettingUp | LocalAccount::Active { .. }) => true,
                Some(LocalAccount::Upgrading { .. }) => !matches!(
                    self.phase,
                    AccountPhase::Authenticated { .. } | AccountPhase::Restoring
                ),
                None => false,
            }
    }

    #[must_use]
    pub fn upgrading(&self) -> bool {
        matches!(self.local, Some(LocalAccount::Upgrading { .. }))
    }

    #[must_use]
    pub fn marketplace_allowed(&self) -> bool {
        match self.local {
            Some(LocalAccount::Active { marketplace }) => marketplace,
            Some(LocalAccount::Upgrading { marketplace }) if self.is_local() => marketplace,
            Some(LocalAccount::SettingUp) => false,
            Some(LocalAccount::Upgrading { .. }) | None => self.profile().is_some(),
        }
    }

    pub fn allow_marketplace(&mut self, marketplace: bool) {
        if matches!(self.local, Some(LocalAccount::Active { .. })) {
            self.save_local(Some(LocalAccount::Active { marketplace }));
        }
    }

    pub fn use_local(&mut self) {
        if !cfg!(any(target_arch = "wasm32", target_os = "ios"))
            && self.session.is_none()
            && self.local.is_none()
            && matches!(self.phase, AccountPhase::SignedOut { .. })
        {
            self.save_local(Some(LocalAccount::SettingUp));
        }
    }

    pub fn cancel_local_setup(&mut self) {
        if self.local == Some(LocalAccount::SettingUp) {
            self.save_local(None);
        }
    }

    pub fn upgrade(&mut self) {
        if let Some(LocalAccount::Active { marketplace }) = self.local {
            self.save_local(Some(LocalAccount::Upgrading { marketplace }));
        }
    }

    pub(super) fn save_local(&mut self, next: Option<LocalAccount>) {
        let previous = self.local;
        self.local = next;
        if let Err(error) = self.persist() {
            self.local = previous;
            self.report(
                "Couldn't save your account choice on this computer.",
                &error,
            );
        } else {
            self.last_error = None;
            self.changed();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub(crate) fn saved_cloud_profile(
        files: &EditorFiles,
    ) -> Option<artisan_account::network::AccountProfile> {
        let path = files.dir.join("account.json");
        match config_file::read::<AccountFile>(&path) {
            Ok(saved)
                if saved.local.is_none()
                    && (saved.in_keychain || saved.session_token.is_some()) =>
            {
                saved.profile
            }
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(error = %::diagnostics::chain(&error), "cannot verify a saved account");
                None
            }
        }
    }
}
