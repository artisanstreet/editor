mod account;
mod bundle;
mod editor;
mod engine;
mod firewall;
mod forge;
#[cfg(any(not(unix), test))]
mod health;
mod install;
mod legacy;
mod paths;
mod platform;
mod release;
mod report;
mod service;
mod status;
mod sys;
mod ui;
mod wsl;

use artisan_api::EngineId;
use artisan_paths::App;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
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
    #[arg(
        long,
        global = true,
        help = "Write one JSON result or error to stdout, without interactive prompts"
    )]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "What is installed: list it, install, update or remove it")]
    Services {
        #[command(subcommand)]
        command: Option<ServicesCommand>,
    },
    #[command(about = "Forge's engines: list them, install, update, sign in")]
    Engines {
        #[command(subcommand)]
        command: Option<EngineCommand>,
    },
    #[command(about = "Start, stop and check Forge")]
    Forge {
        #[command(subcommand)]
        command: ForgeCommand,
    },
    #[command(about = "Your Artisan account on this computer: see it, sign in, sign out")]
    Account(account::AccountArgs),
    #[command(about = "The devices paired with Forge: list them, or unpair one")]
    Devices {
        #[command(subcommand)]
        command: Option<DevicesCommand>,
    },
    #[command(about = "Generate shell completions for ae")]
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    #[command(hide = true)]
    Maintain,
    #[command(hide = true)]
    Install(Box<install::InstallArgs>),
    #[command(hide = true)]
    Update {
        #[arg(long, short)]
        yes: bool,
    },
    #[command(hide = true)]
    Uninstall(UninstallArgs),
    #[command(hide = true)]
    Status,
    #[command(hide = true, about = "Open the Editor, optionally on a folder")]
    Open { path: Option<PathBuf> },
    #[command(hide = true)]
    Engine {
        #[command(subcommand)]
        command: EngineCommand,
    },
    #[command(hide = true)]
    Pair {
        #[arg(long)]
        label: Option<String>,
        #[arg(long, short)]
        yes: bool,
        #[arg(long)]
        core: Option<String>,
        #[arg(
            long,
            help = "Print a one-time direct invite `{code, forge_certificate, forge_fingerprint, expires_at, address}` for the Editor on this machine"
        )]
        local: bool,
        #[arg(long, requires = "local", num_args = 0..=1, require_equals = true, default_missing_value = "invite")]
        standalone: Option<Standalone>,
    },
}

#[derive(clap::Args)]
struct UninstallArgs {
    #[arg(help = "Only these apps")]
    apps: Vec<AppArg>,
    #[arg(
        long,
        help = "Also delete their data: threads, settings, paired devices"
    )]
    purge: bool,
    #[arg(long, short, help = "Don't ask")]
    yes: bool,
}

#[derive(Subcommand)]
enum ServicesCommand {
    #[command(about = "Install or reinstall the Editor and Forge (asks where)")]
    Install(Box<install::InstallArgs>),
    #[command(about = "Remove apps (asks which); their data stays unless --purge")]
    Uninstall(UninstallArgs),
    #[command(about = "Update what is installed to the newest release")]
    Update {
        #[arg(long, short, help = "Don't ask to confirm")]
        yes: bool,
    },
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
    #[command(about = "Start Forge")]
    Start,
    #[command(about = "Stop Forge")]
    Stop,
    #[command(about = "Restart Forge")]
    Restart,
    #[command(about = "Whether Forge runs, its account and engines, and any problems")]
    Status,
    #[cfg(target_os = "macos")]
    #[command(
        about = "Install Artisan Screen and request screen and input permissions on this Mac",
        hide = true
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
    #[command(hide = true, about = "Every engine, its version and account")]
    List,
    #[command(about = "Install engines (asks which)")]
    Install { engines: Vec<EngineId> },
    #[command(
        about = "Update to the newest version and clear pins (all installed engines unless named)"
    )]
    Update { engines: Vec<EngineId> },
    #[command(about = "List published versions and show which ones are installed")]
    Versions { engine: EngineId },
    #[command(
        visible_alias = "use",
        about = "Install and pin an exact version until the next explicit update"
    )]
    Pin { engine: EngineId, version: String },
    #[command(about = "Switch back to the previous installed version and pin it")]
    Rollback { engine: EngineId },
    #[command(about = "Sign an engine in to its account (asks which)")]
    Login {
        engine: Option<EngineId>,
        #[arg(long, help = "Read an API key from standard input")]
        with_api_key: bool,
    },
    #[command(about = "Sign in to another Claude or ChatGPT account alongside the first")]
    AddAccount { engine: EngineId },
    #[command(about = "Sign an engine out of its account (asks which)")]
    Logout { engine: Option<EngineId> },
}

fn main() -> std::process::ExitCode {
    let cli = match report::parse() {
        Ok(cli) => cli,
        Err(exit) => return exit,
    };
    let json = cli.json;
    ui::configure(json);
    let recent = match diagnostics::subscribe("warn", std::io::stderr) {
        Ok(recent) => recent,
        Err(error) => {
            report::failure(json, report::Failure::Diagnostics, &error);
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
            report::failure(json, report::Failure::from(&error), &error);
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
    Login(#[from] account::LoginError),
    #[error(transparent)]
    Engine(#[from] engine::EngineError),
}

#[derive(Debug, thiserror::Error)]
enum ForgeServiceError {
    #[error(transparent)]
    Locate(#[from] paths::LocateError),
    #[error("check whether Forge is running")]
    Running(#[source] service::RunningError),
    #[error("Forge isn't installed here; run `ae services install`")]
    NotInstalled,
    #[error(transparent)]
    Address(#[from] service::AddressError),
    #[error(transparent)]
    Start(#[from] service::StartError),
    #[error(transparent)]
    Stop(#[from] service::StopError),
    #[error(transparent)]
    Restart(#[from] service::RestartError),
    #[cfg(target_os = "macos")]
    #[error("the Artisan Screen installer at {binary:?} exited with {status}")]
    ScreenExit {
        binary: PathBuf,
        status: std::process::ExitStatus,
    },
    #[cfg(target_os = "macos")]
    #[error("start the Artisan Screen installer with Forge at {}", binary.display())]
    InstallScreen {
        binary: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn run(cli: Cli) -> Result<std::process::ExitCode, AeError> {
    let forge_command = matches!(
        cli.command,
        Command::Forge { .. }
            | Command::Pair { .. }
            | Command::Devices { .. }
            | Command::Account(_)
            | Command::Engine { .. }
            | Command::Engines { .. }
    );
    if forge_command && let Some(distro) = wsl::forge_target(cli.distro.as_deref())? {
        return Ok(wsl::forward(&distro)?);
    }
    if forge_command {
        install::recover_interrupted()?;
    }
    let check = matches!(
        cli.command,
        Command::Status
            | Command::Services { command: None, .. }
            | Command::Forge {
                command: ForgeCommand::Status
            }
            | Command::Open { .. }
            | Command::Engine { .. }
            | Command::Engines { .. }
            | Command::Account(_)
            | Command::Devices { .. }
            | Command::Pair {
                standalone: None,
                ..
            }
    );
    let ran = execute(cli.command, cli.json);
    if check {
        artisan_updates::on_cli_exit();
    }
    let reply = ran?;
    if cli.json && matches!(reply, report::Reply::Complete) {
        report::complete();
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn execute(command: Command, json: bool) -> Result<report::Reply, AeError> {
    use report::Reply;
    let apps = |apps: Vec<AppArg>| -> Vec<App> { apps.into_iter().map(App::from).collect() };
    match command {
        Command::Services { command: None } => {
            install::recover_before("listing what is installed anyway");
            status::services(json);
            return Ok(Reply::Reported);
        }
        Command::Services {
            command: Some(ServicesCommand::Install(args)),
        }
        | Command::Install(args) => install::install(&args)?,
        Command::Services {
            command: Some(ServicesCommand::Uninstall(args)),
        }
        | Command::Uninstall(args) => install::uninstall(&apps(args.apps), args.purge, args.yes)?,
        Command::Services {
            command: Some(ServicesCommand::Update { yes }),
        }
        | Command::Update { yes } => install::update(yes)?,
        Command::Engines { command } => {
            return Ok(engine::run(command.unwrap_or(EngineCommand::List), json)?);
        }
        Command::Engine { command } => return Ok(engine::run(command, json)?),
        Command::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "ae", &mut script);
            let script = String::from_utf8(script)
                .expect("invariant: generated shell completions are UTF-8");
            if json {
                report::write(&serde_json::json!({ "shell": shell.to_string(), "script": script }));
            } else {
                ui::print(script.trim_end_matches('\n'));
            }
            return Ok(Reply::Reported);
        }
        Command::Maintain => install::automatic::check()?,
        Command::Status => {
            install::recover_before("showing the status anyway");
            status::status(json);
            return Ok(Reply::Reported);
        }
        Command::Open { path } => editor::open(path.as_deref())?,
        Command::Forge { command } => {
            forge_service(&command, json)?;
            if matches!(command, ForgeCommand::Status) {
                return Ok(Reply::Reported);
            }
        }
        Command::Pair {
            local: true,
            standalone,
            ..
        } => {
            forge::invite(standalone)?;
            if !matches!(standalone, Some(Standalone::Verify)) {
                return Ok(Reply::Reported);
            }
        }
        Command::Pair {
            label,
            yes,
            core,
            local: false,
            ..
        } => account::login(core.as_deref(), &account::LoginArgs::labelled(label, yes))?,
        Command::Devices { command: None } => {
            forge::devices(json)?;
            return Ok(Reply::Reported);
        }
        Command::Devices {
            command: Some(DevicesCommand::Revoke { id, yes }),
        } => forge::revoke(id.as_deref(), yes)?,
        Command::Account(args) => return Ok(account::run(&args, json)?),
    }
    Ok(Reply::Complete)
}

fn forge_service(command: &ForgeCommand, json: bool) -> Result<(), ForgeServiceError> {
    let binary = paths::binary(App::Forge)?;
    if !binary.is_file() {
        return Err(ForgeServiceError::NotInstalled);
    }
    let started = |address: std::net::SocketAddr, pid: Option<u32>| match pid {
        Some(pid) => format!("Forge is running on {address} (pid {pid})"),
        None => format!("Forge is running on {address}"),
    };
    match command {
        #[cfg(target_os = "macos")]
        ForgeCommand::InstallScreen => {
            use std::os::unix::process::CommandExt as _;
            let mut command = std::process::Command::new(&binary);
            command.arg("--install-screen");
            if json {
                let status = command
                    .stdout(std::process::Stdio::null())
                    .status()
                    .map_err(|source| ForgeServiceError::InstallScreen {
                        binary: binary.clone(),
                        source,
                    })?;
                if !status.success() {
                    return Err(ForgeServiceError::ScreenExit { binary, status });
                }
                return Ok(());
            }
            let source = command.exec();
            return Err(ForgeServiceError::InstallScreen { binary, source });
        }
        ForgeCommand::Status => status::forge_status(json),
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
            ui::success(started(service::address()?, pid));
        }
        ForgeCommand::Stop => {
            let was = ui::task("Stopping Forge", "Forge stopped", service::stop)?;
            if !was {
                ui::info("Forge wasn't running.");
            }
        }
        ForgeCommand::Restart => {
            let pid = ui::task("Restarting Forge", "Forge restarted", service::restart)?;
            ui::success(started(service::address()?, pid));
        }
    }
    Ok(())
}
