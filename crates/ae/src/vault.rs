use crate::paths::{self, LocateError};
use crate::ui;
use artisan_api::{EngineId, Secret};
use artisan_paths::App;
use clap::Subcommand;
use forge_engines::{Engines, VaultAccessError, vault::Credential};
use forge_http::vault::{Client, State, SyncError};
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use zeroize::Zeroizing;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    #[command(about = "List saved engine credentials without displaying their values")]
    List,
    #[command(
        about = "Save or replace a key for your enrolled computers. Input is hidden or read from stdin"
    )]
    Set {
        engine: EngineId,
        #[arg(long, help = "Use a token created by claude setup-token")]
        setup_token: bool,
    },
    #[command(about = "Remove a credential from the vault and stop using it on synced computers")]
    Remove { engine: EngineId },
    #[command(about = "Resume using a vault key on this computer after signing out")]
    Resume { engine: EngineId },
    #[command(about = "Sync keys and grant access to newly enrolled computers")]
    Sync,
    #[command(
        subcommand,
        about = "Manage an offline recovery key for this account’s Editor vault"
    )]
    Recovery(Recovery),
}

#[derive(Debug, Subcommand)]
pub(crate) enum Recovery {
    #[command(
        about = "Write a new private recovery file. Keep it offline and separate from your computers"
    )]
    Create {
        path: PathBuf,
        #[arg(long, help = "Replace the previous recovery key with a new one")]
        replace: bool,
    },
    #[command(about = "Restore missing engine credentials with an offline recovery key")]
    Restore { path: PathBuf },
    #[command(about = "Withdraw the recovery key and encrypt saved credentials again")]
    Revoke,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("start the async runtime")]
    Runtime(#[source] std::io::Error),
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Recovery(#[from] forge_http::vault::RecoveryError),
    #[error(transparent)]
    Access(#[from] VaultAccessError),
    #[error("read the credential")]
    Input(#[source] std::io::Error),
    #[error("enter one key without spaces, up to 16384 characters")]
    Invalid,
    #[error("--setup-token works with Claude only")]
    Token,
}

fn read(engine: EngineId, setup_token: bool) -> Result<Credential, Error> {
    if setup_token && engine != EngineId::Claude {
        return Err(Error::Token);
    }
    let input = if std::io::stdin().is_terminal() {
        ui::status(format!(
            "Enter the {} credential to share with your enrolled computers",
            engine.display_name()
        ));
        Zeroizing::new(
            console::Term::stderr()
                .read_secure_line()
                .map_err(Error::Input)?,
        )
    } else {
        let mut text = Zeroizing::new(String::new());
        std::io::stdin()
            .lock()
            .take(16387)
            .read_to_string(&mut text)
            .map_err(Error::Input)?;
        text
    };
    let secret = Secret::from(input.trim_end_matches(['\r', '\n']));
    if input.len() > 16386 {
        return Err(Error::Invalid);
    }
    Credential::from_key(engine, secret, setup_token).ok_or(Error::Invalid)
}

pub(crate) fn run(command: Command) -> Result<(), Error> {
    let data = paths::data(App::Forge)?;
    let client = Client::load(&data)?;
    let engines = Engines::new(&data);
    let runtime = tokio::runtime::Runtime::new().map_err(Error::Runtime)?;
    runtime.block_on(async {
        match command {
            Command::Set {
                engine,
                setup_token,
            } => {
                let credential = read(engine, setup_token)?;
                client.save(&credential).await?;
                engines.resume_vault(engine)?;
                ui::success(format!(
                    "{} saved in the Artisan Editor vault",
                    engine.display_name()
                ));
            }
            Command::Remove { engine } => {
                client.remove(engine).await?;
                ui::success(format!(
                    "{} removed from the Artisan Editor vault",
                    engine.display_name()
                ));
            }
            Command::Resume { engine } => engines.resume_vault(engine)?,
            Command::Recovery(Recovery::Create { path, replace }) => {
                client.create_recovery(&path, replace).await?;
            }
            Command::Recovery(Recovery::Restore { path }) => client.recover(&path).await?,
            Command::Recovery(Recovery::Revoke) => client.revoke_recovery().await?,
            Command::List | Command::Sync => {}
        }
        let report = client.sync(&engines).await?;
        let computers = ui::count(report.computers as u64, "computer", "computers");
        let passwords = if report.passwords {
            " · Passwords connected"
        } else {
            ""
        };
        let recovery = if report.recovery {
            " · Offline recovery key enabled"
        } else {
            ""
        };
        ui::print(format!("Artisan Editor · {computers}{passwords}{recovery}"));
        for (engine, state) in report.credentials {
            let detail = match state {
                State::Empty => "no saved credential",
                State::Waiting if report.recovery => {
                    "waiting for another computer, Passwords or ae vault recovery restore"
                }
                State::Waiting => {
                    "waiting for a computer with this credential or an unlocked Passwords device"
                }
                State::Saved
                    if engines.vault_status(engine) == Some(artisan_api::VaultStatus::Paused) =>
                {
                    "paused here, use ae vault resume"
                }
                State::Saved if engines.binary(engine).is_none() => "saved, ready for installation",
                State::Saved if engines.vault_credential(engine).is_some() => {
                    "using vault credential"
                }
                State::Saved => "saved, using local settings",
            };
            ui::print(format!("{} · {detail}", engine.display_name()));
        }
        Ok(())
    })
}

pub(crate) async fn apply(data: &std::path::Path, engines: &Engines) {
    let sync = async {
        let client = Client::load(data)?;
        client.sync(engines).await
    };
    match tokio::time::timeout(std::time::Duration::from_secs(8), sync).await {
        Ok(Ok(_) | Err(SyncError::Unenrolled | SyncError::Blocked)) => {}
        Ok(Err(error)) => ui::warning(format!("Editor vault sync failed. {error}")),
        Err(_elapsed) => {
            ui::warning("Editor vault sync timed out. Forge will retry in the background.");
        }
    }
}
