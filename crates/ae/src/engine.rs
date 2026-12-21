use crate::EngineCommand;
use crate::paths::{self, LocateError};
use crate::ui::{self, AskError};
use artisan_api::{AccountId, EngineId, EngineStatus, InstallState, Seat, SignInState};
use artisan_paths::App;
use forge_engines::{EngineChange, Engines, NotInstalled, SubmitCodeError};
use std::io::IsTerminal;
use tokio::sync::broadcast::error::RecvError;

#[derive(Debug, thiserror::Error)]
pub(crate) enum EngineError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("Forge isn't installed here; run `ae services install`")]
    ForgeNotInstalled,
    #[error("start the async runtime")]
    Runtime(#[source] std::io::Error),
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error("list published versions of {engine}")]
    Versions {
        engine: EngineId,
        #[source]
        source: forge_engines::ListVersionsError,
    },
    #[error(transparent)]
    Select(#[from] forge_engines::InstallError),
    #[error("install {}", engine.display_name())]
    Install {
        engine: EngineId,
        #[source]
        source: forge_engines::InstallError,
    },
    #[error(transparent)]
    NotInstalled(#[from] NotInstalled),
    #[error(transparent)]
    Login(#[from] LoginError),
    #[error(transparent)]
    AddAccount(#[from] forge_engines::AddAccountError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum LoginError {
    #[error(transparent)]
    NotInstalled(#[from] NotInstalled),
    #[error("the sign-in to {} stopped reporting", engine.display_name())]
    StoppedReporting { engine: EngineId },
    #[error("{} is still signed out", engine.display_name())]
    SignedOut { engine: EngineId },
    #[error("sign-in to {} failed: {message}", engine.display_name())]
    Failed { engine: EngineId, message: String },
    #[error("read the code")]
    ReadCode(#[source] std::io::Error),
    #[error("hand the code to {}", engine.display_name())]
    SubmitCode {
        engine: EngineId,
        #[source]
        source: SubmitCodeError,
    },
    #[error("pipe an API key to standard input")]
    KeyRequired,
    #[error("read the API key from standard input")]
    ReadKey(#[source] std::io::Error),
    #[error("could not sign out of {engine}")]
    Logout { engine: EngineId },
    #[error(transparent)]
    Missing(#[from] forge_engines::UnknownAccount),
    #[error(transparent)]
    PooledCode(#[from] forge_engines::PooledLoginCodeError),
    #[error("clean up the unfinished {engine} account {account} after {reason}")]
    Cleanup {
        engine: EngineId,
        account: AccountId,
        reason: Box<Self>,
        #[source]
        source: Box<forge_engines::RemoveAccountError>,
    },
    #[error("register the interrupt handler for {engine}")]
    Interrupt {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error("the sign-in to {engine} timed out")]
    Timeout { engine: EngineId },
    #[error("sign-in cancelled")]
    Cancelled,
}

pub(crate) fn run(command: EngineCommand, json: bool) -> Result<crate::report::Reply, EngineError> {
    let data = paths::data(App::Forge)?;
    if !paths::binary(App::Forge)?.is_file() && !data.exists() {
        return Err(EngineError::ForgeNotInstalled);
    }
    let runtime = tokio::runtime::Runtime::new().map_err(EngineError::Runtime)?;
    let engines = Engines::new(&data);
    runtime.block_on(async move {
        match command {
            EngineCommand::List => {
                forge_http::credentials::apply(&data, &engines, None).await;
                list(&engines, json).await?;
                return Ok(crate::report::Reply::Reported);
            }
            EngineCommand::Versions { engine } => {
                versions(&engines, engine, json).await?;
                return Ok(crate::report::Reply::Reported);
            }
            EngineCommand::Pin { engine, version } => {
                with_progress(&engines, engine, engines.use_version(engine, &version)).await?;
                forge_http::credentials::apply(&data, &engines, None).await;
                return Ok(selected(engine, &version, json));
            }
            EngineCommand::Rollback { engine } => {
                let version = with_progress(&engines, engine, engines.rollback(engine)).await?;
                return Ok(selected(engine, &version, json));
            }
            EngineCommand::Install { engines: chosen } => {
                let chosen = if chosen.is_empty() {
                    pick_engines(&engines)?
                } else {
                    chosen
                };
                install(&engines, chosen).await?;
                forge_http::credentials::apply(&data, &engines, None).await;
            }
            EngineCommand::Update { engines: chosen } => {
                let installed = |engine: &EngineId| {
                    matches!(
                        engines.status(*engine).install,
                        InstallState::Installed { .. }
                    )
                };
                if let Some(engine) = chosen.iter().copied().find(|engine| !installed(engine)) {
                    return Err(NotInstalled { engine }.into());
                }
                let chosen: Vec<EngineId> = if chosen.is_empty() {
                    EngineId::ALL.into_iter().filter(installed).collect()
                } else {
                    chosen
                };
                if chosen.is_empty() {
                    ui::info("No engines are installed; run `ae engines install`.");
                }
                install(&engines, chosen).await?;
            }
            EngineCommand::Login {
                engine,
                with_api_key,
            } => {
                let engine =
                    pick_engine(&engines, engine, "Sign in to", "which engine to sign in to")?;
                primary_login(&engines, engine, with_api_key).await?;
                forge_http::credentials::apply(&data, &engines, None).await;
            }
            EngineCommand::AddAccount { engine } => {
                let account = add_account(&engines, engine).await?;
                forge_http::credentials::apply(&data, &engines, None).await;
                if json {
                    crate::report::write(&serde_json::json!({
                        "engine": engine,
                        "account": account
                    }));
                }
                return Ok(crate::report::Reply::Reported);
            }
            EngineCommand::Logout { engine } => {
                let engine = pick_engine(
                    &engines,
                    engine,
                    "Sign out of",
                    "which engine to sign out of",
                )?;
                if matches!(
                    engines.check_sign_in(engine).await,
                    SignInState::SignedIn { .. }
                ) {
                    let slot = forge_engines::credentials::Slot::primary(engine);
                    if let Err(error) = forge_http::credentials::removing(&data, &slot).await {
                        tracing::warn!(%engine, %error, "cannot record engine account removal");
                    }
                    logout(&engines, engine).await?;
                    forge_http::credentials::apply(&data, &engines, None).await;
                }
                ui::success(format!("Signed out of {}.", engine.display_name()));
            }
        }
        Ok(crate::report::Reply::Complete)
    })
}

async fn versions(engines: &Engines, engine: EngineId, json: bool) -> Result<(), EngineError> {
    let releases = engines
        .list_versions(engine)
        .await
        .map_err(|source| EngineError::Versions { engine, source })?;
    if json {
        crate::report::write(&releases);
    } else {
        let rows: Vec<_> = releases
            .iter()
            .map(|item| {
                let local = match (item.current, item.installed) {
                    (true, _) => "Current",
                    (false, true) => "Installed",
                    (false, false) => "",
                };
                let support = if item.unsupported { "Unsupported" } else { "" };
                vec![item.version.clone(), local.to_owned(), support.to_owned()]
            })
            .collect();
        ui::print(ui::table(&["Version", "Local", "Support"], &rows));
    }
    Ok(())
}

fn selected(engine: EngineId, version: &str, json: bool) -> crate::report::Reply {
    if json {
        crate::report::write(
            &serde_json::json!({ "engine": engine, "version": version, "pinned": true }),
        );
    } else {
        ui::success(format!("{} is pinned to {version}.", engine.display_name()));
    }
    crate::report::Reply::Reported
}

async fn install(engines: &Engines, chosen: Vec<EngineId>) -> Result<(), EngineError> {
    for engine in chosen {
        let version = with_progress(engines, engine, engines.update(engine))
            .await
            .map_err(|source| EngineError::Install { engine, source })?;
        ui::success(format!("{} {version} is installed", engine.display_name()));
    }
    Ok(())
}

fn pick_engine(
    engines: &Engines,
    engine: Option<EngineId>,
    prompt: &str,
    question: &str,
) -> Result<EngineId, AskError> {
    match engine {
        Some(engine) => Ok(engine),
        None if ui::interactive() => {
            let mut select = cliclack::select(prompt);
            for engine in EngineId::ALL {
                select = select.item(
                    engine,
                    engine.display_name(),
                    install_line(&engines.status(engine).install),
                );
            }
            select.interact().map_err(ui::prompt_error)
        }
        None => Err(ui::needs_flag(question, "an engine name")),
    }
}

async fn list(engines: &Engines, json: bool) -> Result<(), EngineError> {
    let progress = if json {
        None
    } else {
        Some(ui::Progress::spinner("Checking sign-in"))
    };
    for engine in EngineId::ALL {
        engines.check_accounts(engine).await;
    }
    if let Some(progress) = progress {
        progress.clear();
    }
    let statuses: Vec<EngineStatus> = EngineId::ALL
        .iter()
        .map(|engine| engines.status(*engine))
        .collect();
    if json {
        crate::report::engines(statuses);
        return Ok(());
    }
    let rows: Vec<Vec<String>> = statuses
        .iter()
        .flat_map(|status| {
            let primary = vec![
                status.engine.display_name().to_owned(),
                install_line(&status.install),
                sign_in_line(&status.sign_in),
            ];
            std::iter::once(primary).chain(status.accounts.iter().map(|additional| {
                vec![
                    String::new(),
                    String::new(),
                    sign_in_line(&additional.sign_in),
                ]
            }))
        })
        .collect();
    ui::print(format_args!(
        "{}",
        ui::table(&["ENGINE", "VERSION", "ACCOUNT"], &rows)
    ));
    Ok(())
}

fn pick_engines(engines: &Engines) -> Result<Vec<EngineId>, AskError> {
    if !ui::interactive() {
        return Err(ui::needs_flag(
            "which engines to install",
            "engine names, e.g. `claude codex`",
        ));
    }
    let mut select = cliclack::multiselect("Install which engines?").required(true);
    let mut initial = Vec::new();
    for engine in EngineId::ALL {
        let install = engines.status(engine).install;
        if !matches!(install, InstallState::Installed { update: None, .. }) {
            initial.push(engine);
        }
        select = select.item(engine, engine.display_name(), install_line(&install));
    }
    select
        .initial_values(initial)
        .interact()
        .map_err(ui::prompt_error)
}

fn install_line(install: &InstallState) -> String {
    match install {
        InstallState::Absent => "not installed".to_owned(),
        InstallState::Downloading { version, .. } => format!("downloading {version}"),
        InstallState::Verifying { version } => format!("verifying {version}"),
        InstallState::Installed {
            version,
            update: None,
        } => version.clone(),
        InstallState::Installed {
            version,
            update: Some(update),
        } => format!("{version} (update {update} available)"),
        InstallState::Failed { message } => format!("failed: {message}"),
    }
}

fn sign_in_line(sign_in: &SignInState) -> String {
    match sign_in {
        SignInState::Unknown => "unknown".to_owned(),
        SignInState::SignedOut => "signed out".to_owned(),
        SignInState::LoggingIn { .. } => "signing in".to_owned(),
        SignInState::SignedIn {
            account: Some(account),
            ..
        } => format!("signed in as {account}"),
        SignInState::SignedIn { account: None, .. } => "signed in".to_owned(),
        SignInState::Failed { message } => format!("check failed: {message}"),
    }
}

async fn with_progress<T, E: std::error::Error>(
    engines: &Engines,
    engine: EngineId,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let mut statuses = engines.subscribe();
    let bar = ui::Progress::spinner(format!("Installing {}", engine.display_name()));
    let progress = async {
        loop {
            let install = match statuses.recv().await {
                Ok(EngineChange::Full(status)) if status.engine == engine => status.install,
                Ok(EngineChange::Install {
                    engine: changed,
                    install,
                }) if changed == engine => install,
                Ok(_) | Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return std::future::pending::<()>().await,
            };
            match &install {
                InstallState::Downloading {
                    version,
                    received,
                    total: Some(total),
                } if *total > 0 => bar.message(format!(
                    "Downloading {} {version}: {}%",
                    engine.display_name(),
                    received * 100 / total
                )),
                InstallState::Downloading { version, .. } => {
                    bar.message(format!("Downloading {} {version}", engine.display_name()));
                }
                InstallState::Verifying { version } => {
                    bar.message(format!("Verifying {} {version}", engine.display_name()));
                }
                InstallState::Absent
                | InstallState::Installed { .. }
                | InstallState::Failed { .. } => {}
            }
        }
    };
    let result = tokio::select! {
        result = work => result,
        () = progress => unreachable!("progress never ends"),
    };
    match &result {
        Ok(_) => bar.clear(),
        Err(error) => bar.fail(diagnostics::chain(error)),
    }
    result
}

async fn logout(engines: &Engines, engine: EngineId) -> Result<(), LoginError> {
    let mut statuses = engines.subscribe();
    engines.logout(engine)?;
    let settled = async {
        loop {
            match statuses.recv().await {
                Ok(EngineChange::SignIn {
                    engine: changed,
                    sign_in,
                }) if changed == engine => match sign_in {
                    SignInState::SignedOut => return Ok(()),
                    SignInState::Unknown | SignInState::LoggingIn { .. } => {}
                    SignInState::SignedIn { .. } | SignInState::Failed { .. } => {
                        return Err(LoginError::Logout { engine });
                    }
                },
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return Err(LoginError::StoppedReporting { engine }),
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(90), settled)
        .await
        .map_err(|_elapsed| LoginError::Logout { engine })?
}

fn read_key() -> Result<artisan_api::Secret, LoginError> {
    use std::io::Read as _;
    let input = std::io::stdin();
    if input.is_terminal() {
        return Err(LoginError::KeyRequired);
    }
    let mut value = String::new();
    input
        .lock()
        .take(4099)
        .read_to_string(&mut value)
        .map_err(LoginError::ReadKey)?;
    let key = value.trim_end_matches(['\r', '\n']);
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(LoginError::KeyRequired);
    }
    value.truncate(key.len());
    Ok(artisan_api::Secret::new(value))
}

async fn primary_login(
    engines: &Engines,
    engine: EngineId,
    with_api_key: bool,
) -> Result<(), LoginError> {
    let statuses = engines.subscribe();
    if with_api_key {
        engines.login_api_key(engine, read_key()?)?;
    } else {
        engines.login(engine)?;
    }
    if let Err(error) = login(engines, engine, &Seat::Primary, statuses).await {
        engines.cancel_login(engine);
        return Err(error);
    }
    Ok(())
}

async fn add_account(engines: &Engines, engine: EngineId) -> Result<AccountId, EngineError> {
    let statuses = engines.subscribe();
    let account = engines.add_account(engine)?;
    let seat = Seat::Pooled {
        account: account.clone(),
    };
    if let Err(reason) = login(engines, engine, &seat, statuses).await {
        engines
            .cancel_pooled_login(engine, &account)
            .map_err(LoginError::Missing)?;
        if !matches!(
            account_state(engines, engine, &seat)?,
            SignInState::SignedIn { .. }
        ) {
            if let Err(source) = engines.remove_account(engine, &account) {
                return Err(LoginError::Cleanup {
                    engine,
                    account,
                    reason: Box::new(reason),
                    source: Box::new(source),
                }
                .into());
            }
            return Err(reason.into());
        }
    }
    Ok(account)
}

fn account_state(
    engines: &Engines,
    engine: EngineId,
    seat: &Seat,
) -> Result<SignInState, LoginError> {
    match seat {
        Seat::Primary => Ok(engines.sign_in_state(engine)),
        Seat::Pooled { account } => engines
            .status(engine)
            .accounts
            .into_iter()
            .find(|status| &status.id == account)
            .map(|status| status.sign_in)
            .ok_or_else(|| {
                LoginError::Missing(forge_engines::UnknownAccount {
                    engine,
                    account: account.clone(),
                })
            }),
    }
}

fn code_input() -> Result<tokio::sync::mpsc::Receiver<std::io::Result<String>>, LoginError> {
    let (send, receive) = tokio::sync::mpsc::channel(1);
    std::thread::Builder::new()
        .name("sign-in code".to_owned())
        .spawn(move || {
            for line in std::io::stdin().lines() {
                if send.blocking_send(line).is_err() {
                    break;
                }
            }
        })
        .map_err(LoginError::ReadCode)?;
    Ok(receive)
}

async fn login(
    engines: &Engines,
    engine: EngineId,
    seat: &Seat,
    mut statuses: tokio::sync::broadcast::Receiver<EngineChange>,
) -> Result<(), LoginError> {
    ui::intro(format!("Sign in to {}", engine.display_name()));
    let mut input = None;
    let (mut shown_url, mut shown_code) = (None, None);
    let deadline = tokio::time::sleep(std::time::Duration::from_mins(15));
    tokio::pin!(deadline);
    loop {
        match account_state(engines, engine, seat)? {
            SignInState::LoggingIn {
                url,
                code,
                accepts_code,
            } => {
                if let Some(link) = url
                    .as_ref()
                    .filter(|link| Some(*link) != shown_url.as_ref())
                {
                    let then = if accepts_code {
                        if input.is_none() {
                            input = Some(code_input()?);
                        }
                        "\n\nThen paste the code it shows here and press Enter."
                    } else {
                        ""
                    };
                    ui::note("Open this link to sign in", format!("{link}{then}"));
                    open_browser(link);
                    shown_url = url;
                }
                if let Some(secret) = code
                    .as_ref()
                    .filter(|secret| Some(*secret) != shown_code.as_ref())
                {
                    ui::note("Enter this code when asked", secret);
                    shown_code = code;
                }
            }
            SignInState::SignedIn { account, .. } => {
                ui::outro(format!(
                    "Signed in{}",
                    account.map_or_default(|account| format!(" as {account}"))
                ));
                return Ok(());
            }
            SignInState::SignedOut => return Err(LoginError::SignedOut { engine }),
            SignInState::Failed { message } => return Err(LoginError::Failed { engine, message }),
            SignInState::Unknown => {}
        }
        tokio::select! {
            status = statuses.recv() => match status {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return Err(LoginError::StoppedReporting { engine }),
            },
            line = async {
                match &mut input {
                    Some(receiver) => receiver.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                let code = line.ok_or(LoginError::Cancelled)?.map_err(LoginError::ReadCode)?;
                if !code.trim().is_empty() {
                    match seat {
                        Seat::Primary => engines.submit_login_code(engine, &code).await
                            .map_err(|source| LoginError::SubmitCode { engine, source })?,
                        Seat::Pooled { account } => engines.pooled_login_code(engine, account, &code).await?,
                    }
                    input = None;
                }
            }
            interrupt = tokio::signal::ctrl_c() => {
                interrupt.map_err(|source| LoginError::Interrupt { engine, source })?;
                return Err(LoginError::Cancelled);
            }
            () = &mut deadline => return Err(LoginError::Timeout { engine }),
        }
    }
}

fn open_browser(link: &str) {
    if !ui::interactive() {
        return;
    }
    let mut command = if cfg!(windows) || crate::platform::in_wsl() {
        let mut command = std::process::Command::new("rundll32.exe");
        command.args(["url.dll,FileProtocolHandler", link]);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg(link);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(link);
        command
    };
    if let Err(error) = crate::sys::spawn_detached(
        command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    ) {
        tracing::warn!(error = %diagnostics::chain(&error), "open engine sign-in in the browser");
    }
}
