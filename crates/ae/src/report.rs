use crate::{AeError, Cli, ForgeServiceError, engine::EngineError, ui};
use artisan_api::{EngineId, EngineStatus, InstallState, SignInState};
use clap::Parser;
use serde::Serialize;
use std::process::ExitCode;

pub(crate) enum Reply {
    Reported,
    Complete,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    InvalidArguments,
    Diagnostics,
    Maintenance,
    ForgeTarget,
    Forward,
    Recovery,
    Install,
    Update,
    Uninstall,
    Open,
    ForgeNotInstalled,
    ForgeService,
    Pair,
    Devices,
    RevokeDevice,
    Account,
    Computers,
    Login,
    Logout,
    Enroll,
    AccountStatus,
    Confirm,
    Sync,
    EngineNotInstalled,
    EngineInstall,
    EngineVersions,
    EngineVersion,
    NoPreviousVersion,
    EngineLogin,
    UnsupportedPool,
    CreateAccount,
    Engine,
    DesktopOnWindows,
    DesktopNotCarried,
    DesktopNotInstalled,
    DesktopNotApproved,
    Desktop,
}

impl From<&AeError> for Failure {
    fn from(error: &AeError) -> Self {
        match error {
            AeError::Maintain(_) => Self::Maintenance,
            AeError::ForgeTarget(_) => Self::ForgeTarget,
            AeError::Forward(_) => Self::Forward,
            AeError::Recover(_) => Self::Recovery,
            AeError::Install(_) => Self::Install,
            AeError::Update(_) => Self::Update,
            AeError::Uninstall(_) => Self::Uninstall,
            AeError::Open(_) => Self::Open,
            AeError::ForgeService(ForgeServiceError::NotInstalled)
            | AeError::Engine(EngineError::ForgeNotInstalled)
            | AeError::Desktop(crate::desktop::DesktopError::NoForge) => Self::ForgeNotInstalled,
            AeError::ForgeService(_) => Self::ForgeService,
            AeError::Pair(_) => Self::Pair,
            AeError::Devices(_) => Self::Devices,
            AeError::Unpair(_) => Self::RevokeDevice,
            AeError::Account(crate::account::AccountError::Computers(_)) => Self::Computers,
            AeError::Account(crate::account::AccountError::Show(_)) => Self::Account,
            AeError::Login(_) | AeError::Account(crate::account::AccountError::Login(_)) => {
                Self::Login
            }
            AeError::Account(crate::account::AccountError::Logout(_)) => Self::Logout,
            AeError::Account(crate::account::AccountError::Enroll(_)) => Self::Enroll,
            AeError::Account(crate::account::AccountError::Status(_)) => Self::AccountStatus,
            AeError::Account(crate::account::AccountError::Confirm(_)) => Self::Confirm,
            AeError::Account(crate::account::AccountError::Sync(_)) => Self::Sync,
            AeError::Engine(EngineError::AddAccount(
                forge_engines::AddAccountError::Unpooled { .. },
            )) => Self::UnsupportedPool,
            AeError::Engine(EngineError::AddAccount(forge_engines::AddAccountError::Create(_))) => {
                Self::CreateAccount
            }
            AeError::Engine(
                EngineError::AddAccount(forge_engines::AddAccountError::NotInstalled(_))
                | EngineError::NotInstalled(_),
            ) => Self::EngineNotInstalled,
            AeError::Engine(EngineError::Versions { .. }) => Self::EngineVersions,
            AeError::Engine(EngineError::Select(forge_engines::InstallError::NoPrevious {
                ..
            })) => Self::NoPreviousVersion,
            AeError::Engine(EngineError::Select(forge_engines::InstallError::Version(_))) => {
                Self::EngineVersion
            }
            AeError::Engine(EngineError::Select(_) | EngineError::Install { .. }) => {
                Self::EngineInstall
            }
            AeError::Engine(EngineError::Login(_)) => Self::EngineLogin,
            AeError::Engine(_) => Self::Engine,
            AeError::Desktop(crate::desktop::DesktopError::InsideWsl) => Self::DesktopOnWindows,
            AeError::Desktop(crate::desktop::DesktopError::NotCarried) => Self::DesktopNotCarried,
            AeError::Desktop(crate::desktop::DesktopError::NotInstalled) => {
                Self::DesktopNotInstalled
            }
            AeError::Desktop(crate::desktop::DesktopError::Elevate(
                crate::desktop::elevation::ElevateError::Unfinished { .. },
            )) => Self::DesktopNotApproved,
            AeError::Desktop(_) => Self::Desktop,
        }
    }
}

pub(crate) fn parse() -> Result<Cli, ExitCode> {
    let error = match Cli::try_parse() {
        Ok(cli) => return Ok(cli),
        Err(error) => error,
    };
    let json = std::env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json");
    if !json {
        error.exit();
    }
    if error.kind() == clap::error::ErrorKind::DisplayHelp {
        write(&serde_json::json!({ "help": error.render().to_string() }));
        Err(ExitCode::SUCCESS)
    } else if error.kind() == clap::error::ErrorKind::DisplayVersion {
        write(&serde_json::json!({ "version": crate::LONG_VERSION }));
        Err(ExitCode::SUCCESS)
    } else {
        rejected(
            Failure::InvalidArguments,
            "Invalid arguments. Use --help for usage.",
        );
        Err(ExitCode::from(2))
    }
}

pub(crate) fn write(value: &impl Serialize) {
    ui::print(
        serde_json::to_string(value).expect("invariant: ae reports contain valid JSON values"),
    );
}

pub(crate) fn complete() {
    write(&serde_json::json!({ "ok": true }));
}

fn rejected(code: Failure, message: &str) {
    write(&serde_json::json!({ "ok": false, "error": {"code": code, "message": message} }));
}

pub(crate) fn failure(json: bool, code: Failure, error: &dyn std::error::Error) {
    if json {
        let message = if matches!(code, Failure::EngineLogin) {
            "Engine authentication failed.".to_owned()
        } else {
            error.to_string()
        };
        rejected(code, &message);
    } else {
        ui::status(format_args!("error: {}", diagnostics::chain(error)));
    }
}

#[derive(Serialize)]
struct EngineReport {
    engine: EngineId,
    install: InstallState,
    account: SignInState,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    accounts: Vec<AdditionalAccount>,
}

#[derive(Serialize)]
struct AdditionalAccount {
    id: artisan_api::AccountId,
    sign_in: SignInState,
    pooling: artisan_api::Pooling,
}

pub(crate) fn engines(statuses: Vec<EngineStatus>) {
    let reports: Vec<_> = statuses
        .into_iter()
        .map(|status| EngineReport {
            engine: status.engine,
            install: status.install,
            account: public_state(status.sign_in),
            accounts: status
                .accounts
                .into_iter()
                .map(|account| AdditionalAccount {
                    id: account.id,
                    sign_in: public_state(account.sign_in),
                    pooling: account.pooling,
                })
                .collect(),
        })
        .collect();
    write(&reports);
}

fn public_state(state: SignInState) -> SignInState {
    match state {
        SignInState::LoggingIn { accepts_code, .. } => SignInState::LoggingIn {
            url: None,
            code: None,
            accepts_code,
        },
        SignInState::Failed { .. } => SignInState::Failed {
            message: "Could not check sign-in.".to_owned(),
        },
        state @ (SignInState::Unknown | SignInState::SignedOut | SignInState::SignedIn { .. }) => {
            state
        }
    }
}
