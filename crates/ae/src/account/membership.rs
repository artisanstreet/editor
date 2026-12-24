use super::{Account, AccountFileError, account_path, load_account, runtime};
use crate::paths::LocateError;
use artisan_account::network::NetworkError;
use artisan_account::{AccountProfile, CoreMachineClient, MachineCredential};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum AccountReport {
    NotPaired,
    Paired {
        machine_id: String,
        account_id: String,
        email: Option<String>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadAccountError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    File(#[from] AccountFileError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ShowError {
    #[error(transparent)]
    Read(#[from] ReadAccountError),
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error("build the Core client")]
    Client(#[source] NetworkError),
}

impl AccountReport {
    pub(crate) fn read() -> Result<Self, ReadAccountError> {
        Ok(Self::of(load_account(&account_path()?)?))
    }

    fn of(account: Account) -> Self {
        match account {
            Account::Unkeyed | Account::Keyed { .. } | Account::Pending { .. } => Self::NotPaired,
            Account::Enrolled {
                machine_id,
                account_id,
                email,
                ..
            } => Self::Paired {
                machine_id,
                account_id,
                email,
            },
        }
    }
}

impl std::fmt::Display for AccountReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPaired => f.write_str("not paired"),
            Self::Paired {
                account_id, email, ..
            } => write!(f, "paired with {}", email.as_deref().unwrap_or(account_id)),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Membership {
    Unpaired,
    Member { label: String },
    Removed,
    Elsewhere { email: Option<String> },
}

pub(super) fn membership(local: &Account, profile: &AccountProfile) -> Membership {
    match AccountReport::of(local.clone()) {
        AccountReport::NotPaired => Membership::Unpaired,
        AccountReport::Paired {
            account_id, email, ..
        } if account_id != profile.account_id => Membership::Elsewhere { email },
        AccountReport::Paired { machine_id, .. } => profile
            .machines
            .iter()
            .find(|machine| machine.id == machine_id && machine.revoked_at.is_none())
            .map_or(Membership::Removed, |machine| Membership::Member {
                label: machine.label.clone(),
            }),
    }
}

pub(super) fn machine_client(
    core: Option<&str>,
    account: &Account,
) -> Result<Option<CoreMachineClient>, NetworkError> {
    let Account::Enrolled {
        key,
        machine_id,
        account_id,
        ..
    } = account
    else {
        return Ok(None);
    };
    CoreMachineClient::new(
        &forge_http::core::core_base_url(core),
        MachineCredential::new(account_id.clone(), machine_id.clone(), *key.secret()),
    )
    .map(Some)
}

pub(super) fn refused_as_removed(error: &NetworkError) -> bool {
    error.core_code() == Some("unauthorized")
}

pub(super) fn show(core: Option<&str>, json: bool) -> Result<(), ShowError> {
    let account = load_account(&account_path().map_err(ReadAccountError::from)?)
        .map_err(ReadAccountError::from)?;
    let report = AccountReport::of(account.clone());
    let Some(client) = machine_client(core, &account).map_err(ShowError::Client)? else {
        if json {
            crate::report::write(&report);
            return Ok(());
        }
        crate::ui::print("This computer isn't paired. Run `ae account login` to pair it.");
        return Ok(());
    };
    let listed = runtime()
        .map_err(ShowError::Runtime)?
        .block_on(client.reachable_machines());
    match listed {
        Ok(machines) => {
            let label = machines
                .into_iter()
                .find(|machine| machine.id == client.machine_id())
                .map_or_else(|| client.machine_id().to_owned(), |machine| machine.label);
            if json {
                crate::report::write(&report);
            } else {
                crate::ui::print(format_args!("{label} is {report}."));
            }
        }
        Err(error) if refused_as_removed(&error) && json => {
            crate::report::write(&serde_json::json!({"state": "removed"}));
        }
        Err(error) if refused_as_removed(&error) => crate::ui::print(
            "This computer was removed from its account. Run `ae account login` to pair it again.",
        ),
        Err(error) => {
            if json {
                crate::report::write(&serde_json::json!({"state": "unverified", "local": report}));
            } else {
                crate::ui::print(format_args!("This computer is {report}."));
            }
            crate::ui::warning(format_args!(
                "Couldn't check that with the account: {}",
                diagnostics::chain(&error)
            ));
        }
    }
    Ok(())
}
