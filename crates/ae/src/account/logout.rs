use super::membership::{machine_client, refused_as_removed};
use super::{AccountFileError, account_path, forget_account, load_account, runtime};
use crate::paths::LocateError;
use crate::ui::{self, AskError};
use artisan_account::network::NetworkError;

#[derive(Debug, thiserror::Error)]
pub(crate) enum LogoutError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    File(#[from] AccountFileError),
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error("build the Core client")]
    Client(#[source] NetworkError),
    #[error("take machine {machine_id} off account {account_id}; it is still paired")]
    Leave {
        machine_id: String,
        account_id: String,
        #[source]
        source: Box<NetworkError>,
    },
    #[error("check whether Forge is running")]
    Running(#[source] crate::service::RunningError),
    #[error("restart Forge without its account")]
    Restart(#[source] crate::service::RestartError),
}

pub(super) fn logout(core: Option<&str>, yes: bool) -> Result<(), LogoutError> {
    let path = account_path()?;
    let account = load_account(&path)?;
    let Some(client) = machine_client(core, &account).map_err(LogoutError::Client)? else {
        ui::info("This computer isn't paired.");
        return Ok(());
    };
    if !yes {
        if !ui::interactive() {
            return Err(ui::needs_flag("whether to unpair this computer", "--yes").into());
        }
        let go = cliclack::confirm(
            "Take this computer off your account? Other computers won't reach it anymore.",
        )
        .initial_value(true)
        .interact()
        .map_err(ui::prompt_error)?;
        if !go {
            ui::outro("Nothing changed.");
            return Ok(());
        }
    }
    let left = runtime()
        .map_err(LogoutError::Runtime)?
        .block_on(client.leave_account());
    match left {
        Ok(()) => {}
        Err(error) if refused_as_removed(&error) => {
            ui::info("The account had already removed this computer.");
        }
        Err(source) => {
            return Err(LogoutError::Leave {
                machine_id: client.machine_id().to_owned(),
                account_id: client.account_id().to_owned(),
                source: Box::new(source),
            });
        }
    }
    forget_account(&path)?;
    if crate::service::is_running().map_err(LogoutError::Running)? {
        crate::service::restart().map_err(LogoutError::Restart)?;
    }
    ui::success("This computer is off your account.");
    Ok(())
}
