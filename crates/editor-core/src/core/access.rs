use std::path::{Path, PathBuf};

use artisan_account::network::AccountProfile;

use crate::core::account::{AccountMachine, AccountPhase};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryGate {
    Restoring,
    SignedOut,
    Local,
    Ready { account_id: String },
}

impl EntryGate {
    #[must_use]
    pub const fn open(&self) -> bool {
        matches!(self, Self::Local | Self::Ready { .. })
    }
}

pub(crate) fn live_machines(profile: &AccountProfile) -> impl Iterator<Item = &AccountMachine> {
    profile
        .machines
        .iter()
        .filter(|machine| machine.revoked_at.is_none())
}

pub(crate) fn live_machine<'a>(
    profile: &'a AccountProfile,
    machine_id: &str,
) -> Option<&'a AccountMachine> {
    live_machines(profile).find(|machine| machine.id == machine_id)
}

pub(crate) fn entry_gate(phase: &AccountPhase) -> EntryGate {
    match phase {
        AccountPhase::Restoring => EntryGate::Restoring,
        AccountPhase::Authenticated { profile, .. } => EntryGate::Ready {
            account_id: profile.account_id.clone(),
        },
        AccountPhase::SignedOut { .. }
        | AccountPhase::Requesting
        | AccountPhase::Browser { .. }
        | AccountPhase::DeviceApproval { .. }
        | AccountPhase::Passkey
        | AccountPhase::Pending { .. }
        | AccountPhase::EmailApproved { .. }
        | AccountPhase::Finalizing { .. }
        | AccountPhase::Error { .. } => EntryGate::SignedOut,
    }
}

pub(crate) fn account_path(data_dir: &Path, base_url: &str, account_id: &str) -> PathBuf {
    use base64::Engine as _;
    let origin = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(base_url.as_bytes());
    data_dir
        .join("accounts")
        .join(format!("{origin}-{account_id}.json"))
}
