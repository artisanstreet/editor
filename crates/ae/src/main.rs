mod account;
mod bundle;
mod editor;
mod engine;
mod firewall;
mod forge;
mod install;
mod legacy;
mod paths;
mod platform;
mod release;
mod service;
mod status;
mod sys;
mod ui;
mod wsl;

use artisan_api::EngineId;
use artisan_paths::App;
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

pub const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("ARTISAN_COMMIT"),
    ", ",
    env!("ARTISAN_TARGET"),
    ")"
);

#[derive(Parser)]
#[command(name = "ae", version = LONG_VERSION, about = "Install and manage Artisan: Forge, the Editor and engines")]
struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "NAME",
        help = "The WSL distribution whose Forge to use (Windows, when several have one)"
    )]
    distro: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(hide = true)]
    Maintain,
    #[command(about = "Install or reinstall the Editor and Forge (asks where)")]
    Install(Box<install::InstallArgs>),
    #[command(about = "Update what is installed to the newest release")]
    Update {
        #[arg(long, short, help = "Don't ask to confirm")]
        yes: bool,
    },
    #[command(about = "Remove apps (asks which); their data stays unless --purge")]
    Uninstall {
        #[arg(help = "Only these apps")]
        apps: Vec<AppArg>,
        #[arg(
            long,
            help = "Also delete their data: threads, settings, paired devices"
        )]
        purge: bool,
        #[arg(long, short, help = "Don't ask")]
        yes: bool,
    },
    #[command(about = "What is installed, whether Forge runs, and problems")]
    Status {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Open the Editor, optionally on a folder")]
    Open { path: Option<PathBuf> },
    #[command(about = "Manage the installed Forge")]
    Forge {
        #[command(subcommand)]
        command: ForgeCommand,
    },
    #[command(
        about = "Put this machine on your Artisan account so your Editors can reach it from anywhere"
    )]
    Pair {
        #[arg(long, help = "Name it shows under Computers (default: hostname)")]
        label: Option<String>,
        #[arg(
            long,
            short,
            help = "Join the account that claims the code without asking"
        )]
        yes: bool,
        #[arg(
            long,
            help = "Pair again after this machine was removed from its account"
        )]
        replace: bool,
        #[arg(
            long,
            hide = true,
            help = "Core base URL (else `AST_CORE_BASE_URL`, else production default)"
        )]
        core: Option<String>,
        #[arg(
            long,
            hide = true,
            help = "Print a one-time direct invite `{code, forge_certificate, forge_fingerprint, expires_at, address}` for the Editor on this machine"
        )]
        local: bool,
        #[arg(long, hide = true, requires = "local", num_args = 0..=1, require_equals = true, default_missing_value = "invite")]
        standalone: Option<Standalone>,
    },
    #[command(about = "List the devices paired with Forge, or unpair one")]
    Devices {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        command: Option<DevicesCommand>,
    },
    #[command(
        hide = true,
        about = "The account steps behind `ae pair`, for the Editor"
    )]
    Account(account::AccountArgs),
    #[command(about = "Forge's engines: list, install, sign in")]
    Engine {
        #[command(subcommand)]
        command: EngineCommand,
    },
    #[command(
        about = "Let Editors on your private networks reach Forge directly instead of through ADR (Windows asks first)"
    )]
    Firewall,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Standalone {
    Invite,
    Verify,
}

#[derive(Clone, Copy, ValueEnum)]
enum AppArg {
    Ae,
    Forge,
    Editor,
}

impl From<AppArg> for App {
    fn from(app: AppArg) -> Self {
        match app {
            AppArg::Ae => Self::Ae,
            AppArg::Forge => Self::Forge,
            AppArg::Editor => Self::Editor,
        }
    }
}

#[derive(Subcommand)]
enum ForgeCommand {
    Start,
    Stop,
    Restart,
    #[cfg(unix)]
    #[command(
        about = "Install Artisan Screen and request screen and input permissions on this Mac",
        hide = !cfg!(all(target_os = "macos", target_arch = "aarch64"))
    )]
    InstallScreen,
}

#[derive(Subcommand)]
enum DevicesCommand {
    #[command(about = "Unpair a device (asks which); the id may be shortened")]
    Revoke {
        id: Option<String>,
        #[arg(long, short)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum EngineCommand {
    #[command(about = "Every engine, its version and account")]
    List {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Install engines, or update them to the newest version (asks which)")]
    Install { engines: Vec<EngineId> },
    #[command(about = "Sign an engine in to its account (asks which)")]
    Login {
        engine: Option<EngineId>,
        #[arg(long, help = "Read an API key from standard input")]
        with_api_key: bool,
    },
    #[command(about = "Sign an engine out of its account (asks which)")]
    Logout { engine: Option<EngineId> },
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let recent = match diagnostics::subscribe("warn", std::io::stderr) {
        Ok(recent) => recent,
        Err(error) => {
            ui::status(format_args!("error: {}", diagnostics::chain(&error)));
            return std::process::ExitCode::FAILURE;
        }
    };
    match App::Ae.paths() {
        Ok(paths) => {
            if let Err(error) = paths.migrate_diagnostics() {
                tracing::warn!(error = %diagnostics::chain(&error), "migrate ae's diagnostic files");
            }
            diagnostics::CrashReporter {
                app: App::Ae,
                version: LONG_VERSION,
                data: paths.state().to_owned(),
                recent,
            }
            .install();
        }
        Err(error) => tracing::warn!(
            "crash reports are off: find ae's state directory: {}",
            diagnostics::chain(&error)
        ),
    }
    match run(cli) {
        Ok(code) => code,
        Err(error) => {
            ui::status(format_args!("error: {}", diagnostics::chain(&error)));
            std::process::ExitCode::FAILURE
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum AeError {
    #[error(transparent)]
    Maintain(#[from] install::automatic::CheckError),
    #[error(transparent)]
    ForgeTarget(#[from] wsl::ForgeTargetError),
    #[error(transparent)]
    Forward(#[from] wsl::ForwardError),
    #[error(transparent)]
    Recover(#[from] install::RecoverError),
    #[error(transparent)]
    Install(#[from] install::InstallError),
    #[error(transparent)]
    Update(#[from] install::UpdateError),
    #[error(transparent)]
    Uninstall(#[from] install::UninstallError),
    #[error(transparent)]
    Open(#[from] editor::OpenError),
    #[error(transparent)]
    ForgeService(#[from] ForgeServiceError),
    #[error(transparent)]
    Pair(#[from] forge::PairError),
    #[error(transparent)]
    Devices(#[from] forge::ListDevicesError),
    #[error(transparent)]
    Unpair(#[from] forge::UnpairError),
    #[error(transparent)]
    Account(#[from] account::AccountError),
    #[error(transparent)]
    AccountPair(#[from] account::PairError),
    #[error(transparent)]
    Engine(#[from] engine::EngineError),
    #[error(transparent)]
    Firewall(#[from] firewall::FirewallError),
}

#[derive(Debug, thiserror::Error)]
enum ForgeServiceError {
    #[error(transparent)]
    Locate(#[from] paths::LocateError),
    #[error("check whether Forge is running")]
    Running(#[source] service::RunningError),
    #[error("Forge isn't installed here; run `ae install`")]
    NotInstalled,
    #[error(transparent)]
    Address(#[from] service::AddressError),
    #[error(transparent)]
    Start(#[from] service::StartError),
    #[error(transparent)]
    Stop(#[from] service::StopError),
    #[error(transparent)]
    Restart(#[from] service::RestartError),
    #[cfg(unix)]
    #[error("start the Artisan Screen installer with Forge at {}", binary.display())]
    InstallScreen {
        binary: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn run(cli: Cli) -> Result<std::process::ExitCode, AeError> {
    let apps = |apps: Vec<AppArg>| -> Vec<App> { apps.into_iter().map(App::from).collect() };
    let forge_command = matches!(
        cli.command,
        Command::Forge { .. }
            | Command::Pair { .. }
            | Command::Devices { .. }
            | Command::Account(_)
            | Command::Engine { .. }
    );
    if forge_command && let Some(distro) = wsl::forge_target(cli.distro.as_deref())? {
        return Ok(wsl::forward(&distro)?);
    }
    if forge_command {
        install::recover_interrupted()?;
    }
    let check = matches!(
        cli.command,
        Command::Status { .. }
            | Command::Open { .. }
            | Command::Engine { .. }
            | Command::Account(_)
            | Command::Devices { .. }
            | Command::Pair {
                standalone: None,
                ..
            }
    );
    let ran: Result<(), AeError> = match cli.command {
        Command::Maintain => Ok(install::automatic::check()?),
        Command::Install(args) => Ok(install::install(&args)?),
        Command::Update { yes } => Ok(install::update(yes)?),
        Command::Uninstall {
            apps: chosen,
            purge,
            yes,
        } => Ok(install::uninstall(&apps(chosen), purge, yes)?),
        Command::Status { json } => {
            install::recover_before("showing the status anyway");
            status::status(json);
            Ok(())
        }
        Command::Open { path } => Ok(editor::open(path.as_deref())?),
        Command::Forge { command } => Ok(forge_service(&command)?),
        Command::Pair {
            local: true,
            standalone,
            ..
        } => Ok(forge::invite(standalone)?),
        Command::Pair {
            label,
            yes,
            replace,
            core,
            local: false,
            ..
        } => Ok(account::pair(
            core.as_deref(),
            label.as_deref(),
            yes,
            replace,
        )?),
        Command::Devices { json, command } => match command {
            None => Ok(forge::devices(json)?),
            Some(DevicesCommand::Revoke { id, yes }) => Ok(forge::revoke(id.as_deref(), yes)?),
        },
        Command::Account(args) => Ok(account::run(&args)?),
        Command::Engine { command } => Ok(engine::run(command)?),
        Command::Firewall => Ok(firewall::run()?),
    };
    if check {
        artisan_updates::on_cli_exit();
    }
    ran.map(|()| std::process::ExitCode::SUCCESS)
}

fn forge_service(command: &ForgeCommand) -> Result<(), ForgeServiceError> {
    let binary = paths::binary(App::Forge)?;
    if !binary.is_file() {
        return Err(ForgeServiceError::NotInstalled);
    }
    let started = |address: std::net::SocketAddr, pid: Option<u32>| match pid {
        Some(pid) => format!("Forge is running on {address} (pid {pid})"),
        None => format!("Forge is running on {address}"),
    };
    match command {
        #[cfg(unix)]
        ForgeCommand::InstallScreen => {
            use std::os::unix::process::CommandExt as _;
            let source = std::process::Command::new(&binary)
                .arg("--install-screen")
                .exec();
            return Err(ForgeServiceError::InstallScreen { binary, source });
        }
        ForgeCommand::Start => {
            let address = service::address()?;
            if service::is_running().map_err(ForgeServiceError::Running)?
                && service::listening(address)
            {
                ui::success(format!("Forge is already running on {address}"));
                return Ok(());
            }
            let pid = ui::task("Starting Forge", "Forge started", || {
                service::start(service::Readiness::Recorded)
            })?;
            ui::success(started(address, pid));
        }
        ForgeCommand::Stop => {
            let was = ui::task("Stopping Forge", "Forge stopped", service::stop)?;
            if !was {
                ui::info("Forge wasn't running.");
            }
        }
        ForgeCommand::Restart => {
            let address = service::address()?;
            let pid = ui::task("Restarting Forge", "Forge restarted", service::restart)?;
            ui::success(started(address, pid));
        }
    }
    Ok(())
}
