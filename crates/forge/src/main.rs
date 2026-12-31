#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(unix))]
mod restart;

use artisan_paths::App;
use clap::Parser;
#[cfg(unix)]
use diagnostics::Destination;
use std::net::SocketAddr;
use std::path::PathBuf;

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("ARTISAN_COMMIT"),
    ", ",
    env!("ARTISAN_TARGET"),
    ")"
);

const LOG_LIMIT: diagnostics::Limit = diagnostics::Limit {
    bytes: 16 * 1024 * 1024,
    archives: 4,
};

#[derive(Parser)]
#[command(name = "forge", version = LONG_VERSION, about = "Artisan Forge")]
struct Cli {
    #[arg(
        long,
        value_name = "DIR",
        help = "The data folder (default: Forge's folder under Artisan Street)"
    )]
    data: Option<PathBuf>,
    #[arg(
        long,
        value_name = "ADDRESS",
        help = "Where to listen (default: `listen` in Forge's config.json, else 127.0.0.1:47900, or 127.0.0.1:27900 when that is taken)"
    )]
    listen: Option<SocketAddr>,
    #[arg(
        long,
        value_name = "FILE",
        help = "Append the log to this file instead of the terminal"
    )]
    log: Option<PathBuf>,
    #[arg(long, hide = true)]
    schema_version: bool,
    #[cfg(not(unix))]
    #[arg(long, hide = true, value_name = "PID")]
    restart_after: Option<u32>,
    #[cfg(unix)]
    #[arg(long, hide = true)]
    backend: bool,
    #[cfg(unix)]
    #[arg(long, hide = true)]
    ready_file: Option<PathBuf>,
    #[cfg(unix)]
    #[arg(long, hide = true)]
    public: Option<SocketAddr>,
    #[cfg(unix)]
    #[arg(long, hide = true)]
    handoff: Option<PathBuf>,
}

fn main() -> std::process::ExitCode {
    artisan_api::tls::use_hybrid_key_exchange_by_default();
    let mut cli = Cli::parse();
    if cli.schema_version {
        use std::io::Write as _;
        let version = serde_json::to_string(&forge_store::admin::StorageVersion::this_forge())
            .expect("invariant: the storage version encodes as JSON");
        return match writeln!(std::io::stdout(), "{version}") {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                report(format_args!("print the storage version: {error}"));
                std::process::ExitCode::FAILURE
            }
        };
    }
    let paths = match cli
        .data
        .as_deref()
        .map_or_else(|| App::Forge.paths(), |data| App::Forge.paths_for(data))
    {
        Ok(paths) => paths,
        Err(error) => {
            report(format_args!("{}", diagnostics::chain(&error)));
            return std::process::ExitCode::FAILURE;
        }
    };
    if cfg!(windows) && cli.log.is_none() {
        cli.log = Some(paths.state().join("forge.log"));
    }
    #[cfg(not(unix))]
    if let Some(forge) = cli.restart_after {
        return restart_after_a_crash(forge, &cli, &paths);
    }
    let recent = match init_tracing(cli.log.as_deref()) {
        Ok(recent) => recent,
        Err(error) => {
            report(format_args!("{}", diagnostics::chain(&error)));
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(error) = paths.migrate_diagnostics() {
        tracing::warn!(error = %diagnostics::chain(&error), "migrate Forge's diagnostic files");
    }
    diagnostics::CrashReporter {
        app: App::Forge,
        version: LONG_VERSION,
        data: paths.state().to_owned(),
        recent,
    }
    .install();
    match run(&cli, &paths) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let chain = diagnostics::chain(&error);
            tracing::error!(error = chain, "Forge stopped");
            report(format_args!("{chain}"));
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn restart_options(cli: &Cli) -> restart::Options {
    restart::Options {
        data: cli.data.clone(),
        listen: cli.listen,
        log: cli.log.clone(),
    }
}

#[cfg(not(unix))]
fn failed(error: &impl std::error::Error) -> std::process::ExitCode {
    report(format_args!("{}", diagnostics::chain(error)));
    std::process::ExitCode::FAILURE
}

#[cfg(not(unix))]
fn restart_after_a_crash(
    forge: u32,
    cli: &Cli,
    paths: &artisan_paths::Paths,
) -> std::process::ExitCode {
    let decision = restart::ended(forge, paths.data());
    if matches!(decision, Ok(restart::Verdict::Leave)) {
        return std::process::ExitCode::SUCCESS;
    }
    if let Err(error) = init_tracing(cli.log.as_deref()) {
        if let Err(cause) = decision {
            report(format_args!("{}", diagnostics::chain(&cause)));
        }
        return failed(&error);
    }
    if let Err(error) = decision {
        tracing::error!(
            forge,
            error = diagnostics::chain(&error),
            "check whether to restart Forge"
        );
        return failed(&error);
    }
    tracing::warn!(
        forge,
        "Forge stopped unexpectedly; starting it again in {} seconds",
        restart::DELAY.as_secs()
    );
    match restart::restart(forge, paths.data(), &restart_options(cli)) {
        Ok(restart::Verdict::Restart) => std::process::ExitCode::SUCCESS,
        Ok(restart::Verdict::Leave) => {
            tracing::info!(forge, "Forge was started or stopped meanwhile; leaving it");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!(error = diagnostics::chain(&error), "restart Forge");
            failed(&error)
        }
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the Forge command reports why it could not run on stderr"
)]
fn report(error: std::fmt::Arguments<'_>) {
    eprintln!("error: {error}");
}

#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error(transparent)]
    Listen(#[from] artisan_paths::ForgeListenError),
    #[error("start the async runtime")]
    Runtime(#[source] std::io::Error),
    #[cfg(feature = "dhat-heap")]
    #[error("create Forge's profiling directory {}", path.display())]
    ProfileDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Start(#[from] forge_http::StartError),
    #[error(transparent)]
    Platform(#[from] PlatformError),
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
enum PlatformError {
    #[error("open the runtime registry in {}", data.display())]
    Registry {
        data: PathBuf,
        #[source]
        source: forge_runs::runtime::RegistryFileError,
    },
    #[error("a backend Forge needs --ready-file")]
    NoReadyFile,
    #[error("write the readiness file {}", path.display())]
    Ready {
        path: PathBuf,
        #[source]
        source: forge_runs::runtime::RegistryFileError,
    },
    #[error("find this Forge executable")]
    Executable(#[source] std::io::Error),
    #[error(transparent)]
    Gateway(#[from] forge_http::upgrade::ServeError),
}

#[cfg(not(unix))]
#[derive(Debug, thiserror::Error)]
enum PlatformError {
    #[error("create the data folder {}", path.display())]
    DataFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("wait for the previous Forge to stop")]
    Previous(#[from] forge_store::WaitForDataError),
    #[error("read the address Forge listens on")]
    Address(#[source] std::io::Error),
    #[error(transparent)]
    Record(#[from] artisan_paths::RecordError),
    #[error("remove {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write {}", path.display())]
    WritePid {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("watch {} for a stop request", path.display())]
    WatchStop {
        path: PathBuf,
        #[source]
        source: notify::Error,
    },
}

#[derive(Debug, thiserror::Error)]
enum TracingError {
    #[error(transparent)]
    Open(#[from] diagnostics::OpenLogError),
    #[error(transparent)]
    Subscribe(#[from] diagnostics::SubscribeError),
}

#[expect(clippy::too_many_lines, reason = "top-level Forge startup sequence")]
fn run(cli: &Cli, paths: &artisan_paths::Paths) -> Result<(), RunError> {
    let data_dir = paths.data().to_owned();
    let listen = match cli.listen {
        Some(listen) => listen.into(),
        None => artisan_paths::forge_listen(&data_dir)?,
    };
    tracing::info!(version = LONG_VERSION, data = %data_dir.display(), %listen, "starting Forge");
    for outcome in forge_isolation::protect_forge() {
        match outcome {
            forge_isolation::Outcome::Applied(measure) => tracing::info!("isolation: {measure}"),
            forge_isolation::Outcome::Skipped { measure, reason } => {
                tracing::warn!("isolation unavailable: {measure}: {reason}");
            }
        }
    }
    #[cfg(feature = "dhat-heap")]
    let profiler = {
        #[cfg(unix)]
        let enabled = cli.backend;
        #[cfg(not(unix))]
        let enabled = true;
        if enabled {
            artisan_paths::private::create_directories(paths.state()).map_err(|source| {
                RunError::ProfileDirectory {
                    path: paths.state().to_owned(),
                    source,
                }
            })?;
        }
        enabled.then(|| {
            let path = paths
                .state()
                .join(format!("dhat-heap-{}.json", std::process::id()));
            tracing::info!(
                "heap profile: writing {} when asked to stop",
                path.display()
            );
            dhat::Profiler::builder()
                .file_name(path)
                .trim_backtraces(Some(32))
                .build()
        })
    };
    let stop = async move {
        stop_requested().await;
        #[cfg(feature = "dhat-heap")]
        drop(profiler);
    };
    let runtime = tokio::runtime::Runtime::new().map_err(RunError::Runtime)?;
    #[cfg(unix)]
    let gateway = !cli.backend;
    #[cfg(not(unix))]
    let gateway = true;
    if gateway {
        match App::Forge.data() {
            Ok(installed) if installed == data_dir => {
                runtime.spawn(artisan_updates::watch(App::Forge));
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "cannot locate the installed Forge for automatic updates");
            }
        }
    }
    let config = forge_http::ServeConfig { data_dir, listen };
    #[cfg(unix)]
    {
        runtime.block_on(async move {
            if cli.backend {
                let registry =
                    forge_runs::runtime::Registry::open(&config.data_dir).map_err(|source| {
                        PlatformError::Registry {
                            data: config.data_dir.clone(),
                            source,
                        }
                    })?;
                let public = match cli.public {
                    Some(public) => public,
                    None => artisan_paths::forge_listen(&config.data_dir)?.expected(),
                };
                let server = forge_http::start_generation(config, registry, public).await?;
                let ready = cli
                    .ready_file
                    .as_deref()
                    .ok_or(PlatformError::NoReadyFile)?;
                forge_http::upgrade::write(
                    ready,
                    &server
                        .hub()
                        .generation()
                        .expect("invariant: a backend Forge runs as a generation")
                        .member(),
                )
                .map_err(|source| PlatformError::Ready {
                    path: ready.to_owned(),
                    source,
                })?;
                server.maintain_engines();
                server.run_until(stop).await;
            } else {
                let log = cli
                    .log
                    .clone()
                    .map_or(Destination::Stderr, Destination::File);
                let binary = std::env::current_exe()
                    .and_then(|binary| binary.canonicalize())
                    .map_err(PlatformError::Executable)?;
                let ended =
                    forge_http::upgrade::serve(config, binary, cli.handoff.clone(), log, stop)
                        .await
                        .map_err(PlatformError::from)?;
                tracing::info!(?ended, "the gateway stopped");
                #[cfg(target_os = "linux")]
                match ended {
                    forge_http::upgrade::Ended::Forge => end_leftover_workers(),
                    forge_http::upgrade::Ended::GatewayOnly => {}
                }
            }
            Ok(())
        })
    }
    #[cfg(not(unix))]
    {
        runtime.block_on(serve_recorded(config, stop, &restart_options(cli)))
    }
}

#[cfg(target_os = "linux")]
fn end_leftover_workers() {
    if let Err(error) = forge_isolation::end_engines(forge_http::upgrade::LEFTOVERS_DEADLINE) {
        tracing::warn!(
            error = diagnostics::chain(&error),
            "end the workers the engines left running"
        );
    }
}

#[cfg(not(unix))]
const PREVIOUS_FORGE_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(not(unix))]
fn wait_for_the_previous_forge(data: &std::path::Path) -> Result<(), PlatformError> {
    std::fs::create_dir_all(data).map_err(|source| PlatformError::DataFolder {
        path: data.to_owned(),
        source,
    })?;
    let patience = forge_store::Patience::system(PREVIOUS_FORGE_GRACE);
    let lock = forge_store::DataLock::acquire_waiting(data, &patience, || {
        tracing::info!(
            grace = ?PREVIOUS_FORGE_GRACE,
            "the previous Forge is still stopping; waiting for it"
        );
    })?;
    drop(lock);
    Ok(())
}

#[cfg(not(unix))]
async fn serve_recorded(
    config: forge_http::ServeConfig,
    stop: impl Future<Output = ()>,
    restart: &restart::Options,
) -> Result<(), RunError> {
    let stop_file = config.data_dir.join("forge.stop");
    let pid_file = config.data_dir.join("forge.pid");
    let own = std::process::id();
    wait_for_the_previous_forge(&config.data_dir)?;
    let forge = forge_http::start(config).await?;
    let stop_watch = StopWatch::start(&stop_file)?;
    let watcher = match restart::watch(own, restart) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::warn!(
                error = diagnostics::chain(&error),
                "Forge won't start again by itself if it crashes"
            );
            None
        }
    };
    artisan_paths::Listening {
        pid: own,
        address: forge.local_addr().map_err(PlatformError::Address)?,
    }
    .record(
        stop_file
            .parent()
            .expect("invariant: the stop file is in the data folder"),
    )
    .map_err(PlatformError::Record)?;
    std::fs::write(&pid_file, own.to_string()).map_err(|source| PlatformError::WritePid {
        path: pid_file.clone(),
        source,
    })?;
    forge.maintain_engines();
    forge
        .run_until(async {
            tokio::select! {
                () = stop => {},
                () = stop_watch.requested(&stop_file, own) => tracing::info!("asked to stop by {}", stop_file.display()),
            }
        })
        .await;
    remove_if_present(&pid_file)?;
    remove_if_present(&stop_file)?;
    drop(watcher);
    Ok(())
}

#[cfg(not(unix))]
fn remove_if_present(path: &std::path::Path) -> Result<(), PlatformError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(PlatformError::Remove {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(not(unix))]
struct StopWatch {
    _watcher: notify::RecommendedWatcher,
    changes: tokio::sync::watch::Receiver<()>,
}

#[cfg(not(unix))]
impl StopWatch {
    fn start(path: &std::path::Path) -> Result<Self, PlatformError> {
        use notify::Watcher as _;
        let watching = |source| PlatformError::WatchStop {
            path: path.to_owned(),
            source,
        };
        let (signal, changes) = tokio::sync::watch::channel(());
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if let Err(error) = event {
                    tracing::warn!(%error, "watching for a stop request");
                }
                signal.send_replace(());
            })
            .map_err(watching)?;
        let folder = path.parent().unwrap_or(path);
        watcher
            .watch(folder, notify::RecursiveMode::NonRecursive)
            .map_err(watching)?;
        Ok(Self {
            _watcher: watcher,
            changes,
        })
    }

    async fn requested(mut self, path: &std::path::Path, own: u32) {
        while !names(path, own) {
            if self.changes.changed().await.is_err() {
                unreachable!("invariant: the stop watch outlives its own sender");
            }
        }
    }
}

#[cfg(not(unix))]
fn names(path: &std::path::Path, own: u32) -> bool {
    match std::fs::read_to_string(path) {
        Ok(text) => match text.trim().parse::<u32>() {
            Ok(pid) => pid == own,
            Err(error) => {
                tracing::debug!(%error, "waiting for a whole stop request");
                false
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "read the stop request");
            false
        }
    }
}

async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = terminate.recv() => {},
                    _ = tokio::signal::ctrl_c() => {},
                }
            }
            Err(error) => {
                tracing::warn!("listen for SIGTERM: {error}");
                if let Err(error) = tokio::signal::ctrl_c().await {
                    tracing::warn!("listen for Ctrl+C: {error}");
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!("listen for Ctrl+C: {error}");
        }
    }
    tracing::info!("asked to stop");
}

fn init_tracing(log: Option<&std::path::Path>) -> Result<diagnostics::RecentLines, TracingError> {
    match log {
        Some(path) => {
            let file = diagnostics::log_file::open(path, LOG_LIMIT)?;
            Ok(diagnostics::subscribe("info", std::sync::Mutex::new(file))?)
        }
        None => Ok(diagnostics::subscribe("info", std::io::stderr)?),
    }
}
