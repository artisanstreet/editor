mod computers;
mod login;
mod logout;
mod membership;

pub(crate) use login::{LoginArgs, LoginError, after_install, login};
pub(crate) use membership::AccountReport;

use crate::paths::{self, LocateError};
use crate::service::RestartError;
use crate::ui::AskError;
use artisan_account::{MachineAccount, MachineFileError, MachineKeyError, MachineKeypair};
use artisan_paths::App;
use clap::{Args, Subcommand};
use forge_http::core::{BuildCoreClientError, CoreCallError};
use std::path::{Path, PathBuf};

#[derive(Args)]
pub(crate) struct AccountArgs {
    #[arg(
        long,
        global = true,
        hide = true,
        help = "Core base URL (else `AST_CORE_BASE_URL`, else production default)"
    )]
    pub core: Option<String>,
    #[command(subcommand)]
    pub command: Option<AccountCommand>,
}

#[derive(Subcommand)]
pub(crate) enum AccountCommand {
    #[command(
        about = "Sign in and pair this computer, so your Editors and other computers can reach it"
    )]
    Login(LoginArgs),
    #[command(about = "List the computers on your account", alias = "machines")]
    Computers,
    #[command(about = "Take this computer off your account")]
    Logout {
        #[arg(long, short, help = "Don't ask to confirm")]
        yes: bool,
    },
    #[command(
        hide = true,
        about = "Start an enrollment: prints a code to claim in a signed-in session"
    )]
    Enroll {
        #[arg(long, help = "Human label for this machine (default: hostname)")]
        label: Option<String>,
        #[arg(long, help = "Replace a removed enrollment with a fresh machine key")]
        replace: bool,
    },
    #[command(
        hide = true,
        about = "Poll the enrollment: shows pending/claimed + account when claimed"
    )]
    Status,
    #[command(
        hide = true,
        about = "Confirm after explicit local approval of the shown account"
    )]
    Confirm {
        #[arg(
            long,
            short,
            help = "Approve without asking (the account was already shown + approved)"
        )]
        yes: bool,
        #[arg(
            long,
            help = "Only confirm into this account id; refuse on mismatch before the RPC"
        )]
        account_id: Option<String>,
    },
    #[command(
        hide = true,
        about = "Fetch and apply the latest account config bundle now"
    )]
    Sync,
}

type Account = MachineAccount;

#[derive(Debug, thiserror::Error)]
pub(crate) enum AccountFileError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the machine account in {}; if it is damaged, move it aside and enroll again", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: MachineFileError,
    },
    #[error("remove {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("save {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AccountError {
    #[error(transparent)]
    Computers(#[from] computers::ListError),
    #[error(transparent)]
    Show(#[from] membership::ShowError),
    #[error(transparent)]
    Login(#[from] LoginError),
    #[error(transparent)]
    Logout(#[from] logout::LogoutError),
    #[error(transparent)]
    Enroll(#[from] EnrollError),
    #[error(transparent)]
    Status(#[from] StatusError),
    #[error(transparent)]
    Confirm(#[from] ConfirmError),
    #[error(transparent)]
    Sync(#[from] SyncError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EnrollError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("check whether Forge is running")]
    Running(#[source] crate::service::RunningError),
    #[error(transparent)]
    File(#[from] AccountFileError),
    #[error("no Forge is installed at {}; install it with `ae services install`", binary.display())]
    NoForge { binary: PathBuf },
    #[error("this Forge is already on an account; if it was removed there, run `ae account login`")]
    AlreadyEnrolled,
    #[error("generate a machine key")]
    Key(#[source] MachineKeyError),
    #[error("give this machine a label with --label")]
    NoLabel,
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error("start an enrollment for {label:?}")]
    Start {
        label: String,
        #[source]
        source: CoreCallError,
    },
    #[error("restart Forge with the new machine key")]
    Restart(#[source] RestartError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum StatusError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    File(#[from] AccountFileError),
    #[error("this computer isn't being paired; run `ae account login`")]
    NotStarted,
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error("read the status of enrollment {enrollment_id}")]
    Status {
        enrollment_id: String,
        #[source]
        source: CoreCallError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConfirmError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("check whether Forge is running")]
    Running(#[source] crate::service::RunningError),
    #[error(transparent)]
    File(#[from] AccountFileError),
    #[error(transparent)]
    Mismatch(#[from] AccountMismatch),
    #[error("this computer isn't being paired; run `ae account login`")]
    NotStarted,
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error("read the status of enrollment {enrollment_id}")]
    Status {
        enrollment_id: String,
        #[source]
        source: CoreCallError,
    },
    #[error("the enrollment is not claimed yet; claim the code in a signed-in session first")]
    Unclaimed,
    #[error(
        "refusing to enroll without explicit approval: re-run with --yes to confirm account {account_id}"
    )]
    NeedsApproval { account_id: String },
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error("confirm enrollment {enrollment_id} into account {account_id}")]
    Confirm {
        enrollment_id: String,
        account_id: String,
        #[source]
        source: CoreCallError,
    },
    #[error("restart Forge as an enrolled machine")]
    Restart(#[source] RestartError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AccountMismatch {
    #[error("--account-id must not be blank")]
    Blank,
    #[error("account mismatch: expected {expected}, found {actual}; refusing to confirm")]
    Other { expected: String, actual: String },
    #[error("account mismatch: expected {expected}, found none; refusing to confirm")]
    Missing { expected: String },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SyncError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("check whether Forge is running")]
    Running(#[source] crate::service::RunningError),
    #[error("read this machine's identity")]
    Identity(#[source] forge_http::sync::MachineIdentityError),
    #[error("this Forge isn't on an account; run `ae account login` first")]
    NotEnrolled,
    #[error("restart Forge to sync the account config")]
    Restart(#[source] RestartError),
    #[error(transparent)]
    Lock(#[from] forge_http::LockDataError),
    #[error("open the Forge store in {}", data.display())]
    Store {
        data: PathBuf,
        #[source]
        source: Box<forge_store::OpenStoreError>,
    },
    #[error("build the Core HTTP client")]
    Http(#[source] reqwest::Error),
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error("sync the account config of machine {machine_id}")]
    Sync {
        machine_id: String,
        #[source]
        source: forge_http::sync::SyncConfigError,
    },
}

fn account_path() -> Result<PathBuf, LocateError> {
    Ok(paths::data(App::Forge)?.join("ast_account.json"))
}

pub(crate) fn load_account(path: &Path) -> Result<Account, AccountFileError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Account::Unkeyed),
        Err(source) => {
            return Err(AccountFileError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    Account::decode(&bytes).map_err(|source| AccountFileError::Decode {
        path: path.to_owned(),
        source,
    })
}

fn save_account(path: &Path, account: &Account) -> Result<(), AccountFileError> {
    write_private(path, &account.encode()).map_err(|source| AccountFileError::Write {
        path: path.to_owned(),
        source,
    })
}

fn forget_account(path: &Path) -> Result<(), AccountFileError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(AccountFileError::Remove {
            path: path.to_owned(),
            source,
        }),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let folder = path
        .parent()
        .expect("invariant: the account file lives in Forge's data folder");
    std::fs::create_dir_all(folder)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".ast_account-")
        .tempfile_in(folder)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    std::fs::File::open(folder)?.sync_all()?;
    Ok(())
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn client(core: Option<&str>) -> Result<forge_http::core::CoreClient, BuildCoreClientError> {
    forge_http::core::CoreClient::new(&forge_http::core::core_base_url(core))
}

pub(crate) fn run(args: &AccountArgs, json: bool) -> Result<crate::report::Reply, AccountError> {
    use crate::report::Reply;
    let core = args.core.as_deref();
    let Some(command) = &args.command else {
        membership::show(core, json)?;
        return Ok(Reply::Reported);
    };
    match command {
        AccountCommand::Computers => {
            computers::list(core, json)?;
            return Ok(Reply::Reported);
        }
        AccountCommand::Login(args) => login(core, args)?,
        AccountCommand::Logout { yes } => logout::logout(core, *yes)?,
        AccountCommand::Enroll { label, replace } => {
            enroll(core, label.as_deref(), json, *replace)?;
            return Ok(Reply::Reported);
        }
        AccountCommand::Status => {
            status(core, json)?;
            return Ok(Reply::Reported);
        }
        AccountCommand::Confirm { yes, account_id } => {
            confirm(core, *yes, account_id.as_deref(), json)?;
            return Ok(Reply::Reported);
        }
        AccountCommand::Sync => {
            sync_config_now(core, json)?;
            return Ok(Reply::Reported);
        }
    }
    Ok(Reply::Complete)
}

fn keyed(path: &Path, account: Account) -> Result<(Account, MachineKeypair), EnrollError> {
    if let Some(key) = account.key() {
        let key = key.clone();
        return Ok((account, key));
    }
    let key = MachineKeypair::generate().map_err(EnrollError::Key)?;
    let account = Account::Keyed { key: key.clone() };
    save_account(path, &account)?;
    Ok((account, key))
}

fn label_default(label: Option<&str>) -> String {
    label
        .map_or_else(
            || {
                gethostname::gethostname()
                    .to_string_lossy()
                    .trim()
                    .to_owned()
            },
            str::to_owned,
        )
        .chars()
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn enroll(
    core: Option<&str>,
    label: Option<&str>,
    json: bool,
    replace: bool,
) -> Result<(), EnrollError> {
    let (_key, created) = start_enrollment(core, label, replace)?;
    if json {
        crate::ui::print(format_args!("{}", enroll_report(&created)));
        return Ok(());
    }
    crate::ui::print(format_args!(
        "Claim this code in a signed-in session: {} (expires {})",
        created.code, created.expires_at
    ));
    Ok(())
}

fn start_enrollment(
    core: Option<&str>,
    label: Option<&str>,
    replace: bool,
) -> Result<(MachineKeypair, forge_http::core::EnrollmentCreated), EnrollError> {
    let binary = paths::binary(App::Forge)?;
    if !binary.is_file() {
        return Err(EnrollError::NoForge { binary });
    }
    let path = account_path()?;
    let account = load_account(&path)?;
    let enrolled = matches!(account, Account::Enrolled { .. });
    if enrolled && !replace {
        return Err(EnrollError::AlreadyEnrolled);
    }
    let restart =
        replace && enrolled && crate::service::is_running().map_err(EnrollError::Running)?;
    let key = if replace {
        MachineKeypair::generate().map_err(EnrollError::Key)?
    } else {
        keyed(&path, account)?.1
    };
    let label = label_default(label);
    if label.is_empty() {
        return Err(EnrollError::NoLabel);
    }
    let client = client(core)?;
    let created = runtime()
        .map_err(EnrollError::Runtime)?
        .block_on(client.enroll_start(key.public(), &label, key.secret()))
        .map_err(|source| EnrollError::Start {
            label: label.clone(),
            source,
        })?;
    save_account(
        &path,
        &Account::Pending {
            key: key.clone(),
            enrollment_id: created.enrollment_id.clone(),
        },
    )?;
    if restart {
        crate::service::restart().map_err(EnrollError::Restart)?;
    }
    Ok((key, created))
}

fn enroll_report(created: &forge_http::core::EnrollmentCreated) -> serde_json::Value {
    serde_json::json!({
        "code": created.code.clone(),
        "enrollment_id": created.enrollment_id.clone(),
        "expires_at": created.expires_at.clone(),
        "key_fingerprint": created.key_fingerprint.clone(),
    })
}

fn status(core: Option<&str>, json: bool) -> Result<(), StatusError> {
    let (key, enrollment_id) = match load_account(&account_path()?)? {
        Account::Enrolled {
            machine_id,
            account_id,
            ..
        } => {
            if json {
                crate::ui::print(format_args!(
                    "{}",
                    enrolled_report(&machine_id, Some(&account_id))
                ));
            } else {
                crate::ui::print(format_args!(
                    "Enrolled: machine {machine_id} in account {account_id}."
                ));
            }
            return Ok(());
        }
        Account::Unkeyed | Account::Keyed { .. } => {
            if json {
                crate::ui::print(format_args!("{}", no_enrollment_report()));
                return Ok(());
            }
            return Err(StatusError::NotStarted);
        }
        Account::Pending { key, enrollment_id } => (key, enrollment_id),
    };
    let client = client(core)?;
    let status = runtime()
        .map_err(StatusError::Runtime)?
        .block_on(client.enrollment_status(&enrollment_id, key.secret()))
        .map_err(|source| StatusError::Status {
            enrollment_id: enrollment_id.clone(),
            source,
        })?;
    if json {
        crate::ui::print(format_args!("{}", pending_report(&enrollment_id, &status)));
        return Ok(());
    }
    crate::ui::print(format_args!("Enrollment status: {}", status.status));
    match (status.account_id, status.email) {
        (Some(account_id), email) => {
            crate::ui::print(format_args!("Claimed by account: {account_id}"));
            if let Some(email) = email {
                crate::ui::print(format_args!("Verified email: {email}"));
            }
            if let Some(display_name) = status.display_name {
                crate::ui::print(format_args!("Display name: {display_name}"));
            }
            crate::ui::print(format_args!(
                "If that identity is correct, run `ae account confirm`."
            ));
        }
        (None, _) => crate::ui::print(format_args!("Not claimed yet; claim the code first.")),
    }
    Ok(())
}

fn confirm(
    core: Option<&str>,
    yes: bool,
    expected_account: Option<&str>,
    json: bool,
) -> Result<(), ConfirmError> {
    let path = account_path()?;
    let (key, enrollment_id) = match load_account(&path)? {
        Account::Enrolled {
            machine_id,
            account_id,
            ..
        } => {
            check_expected_account(expected_account, Some(&account_id))?;
            if json {
                crate::report::write(&enrolled_report(&machine_id, Some(&account_id)));
            } else {
                crate::ui::print(format_args!("Already enrolled as {machine_id}."));
            }
            return Ok(());
        }
        Account::Unkeyed | Account::Keyed { .. } => return Err(ConfirmError::NotStarted),
        Account::Pending { key, enrollment_id } => (key, enrollment_id),
    };
    let client = client(core)?;
    let runtime = runtime().map_err(ConfirmError::Runtime)?;
    let status = runtime
        .block_on(client.enrollment_status(&enrollment_id, key.secret()))
        .map_err(|source| ConfirmError::Status {
            enrollment_id: enrollment_id.clone(),
            source,
        })?;
    let account_id = status.account_id.clone().ok_or(ConfirmError::Unclaimed)?;
    check_expected_account(expected_account, Some(&account_id))?;
    if !json {
        crate::ui::print(format_args!("Enrollment claimed by account: {account_id}"));
        if let Some(email) = status.email.as_deref() {
            crate::ui::print(format_args!("Verified email: {email}"));
        }
        if let Some(display_name) = status.display_name.as_deref() {
            crate::ui::print(format_args!("Display name: {display_name}"));
        }
    }
    let approved = if yes {
        true
    } else if !crate::ui::interactive() {
        return Err(ConfirmError::NeedsApproval { account_id });
    } else {
        ask(&account_id)?
    };
    if !approved {
        crate::ui::print(format_args!("Not confirmed."));
        return Ok(());
    }
    let machine_id = finish_confirm(
        &runtime,
        &client,
        key,
        &enrollment_id,
        &account_id,
        status.email,
        core,
    )?;
    if json {
        crate::report::write(&enrolled_report(&machine_id, Some(&account_id)));
    } else {
        crate::ui::success(format!("Enrolled this Forge as {machine_id}."));
    }
    Ok(())
}

fn finish_confirm(
    runtime: &tokio::runtime::Runtime,
    client: &forge_http::core::CoreClient,
    key: MachineKeypair,
    enrollment_id: &str,
    account_id: &str,
    email: Option<String>,
    core: Option<&str>,
) -> Result<String, ConfirmError> {
    let confirmed = runtime
        .block_on(client.confirm_enrollment(enrollment_id, account_id, key.public(), key.secret()))
        .map_err(|source| ConfirmError::Confirm {
            enrollment_id: enrollment_id.to_owned(),
            account_id: account_id.to_owned(),
            source,
        })?;
    let machine_id = confirmed.machine_id.clone();
    save_account(
        &account_path()?,
        &Account::Enrolled {
            key,
            machine_id: confirmed.machine_id,
            account_id: confirmed.account_id,
            email,
        },
    )?;
    if crate::service::is_running().map_err(ConfirmError::Running)? {
        crate::service::restart().map_err(ConfirmError::Restart)?;
    } else {
        let data = paths::data(App::Forge)?;
        let engines = forge_engines::Engines::new(&data);
        runtime.block_on(forge_http::credentials::apply(&data, &engines, core));
    }
    Ok(machine_id)
}

fn check_expected_account(
    expected: Option<&str>,
    actual: Option<&str>,
) -> Result<(), AccountMismatch> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let expected = expected.trim();
    if expected.is_empty() {
        return Err(AccountMismatch::Blank);
    }
    match actual {
        Some(actual) if actual == expected => Ok(()),
        Some(actual) => Err(AccountMismatch::Other {
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        }),
        None => Err(AccountMismatch::Missing {
            expected: expected.to_owned(),
        }),
    }
}

fn no_enrollment_report() -> serde_json::Value {
    serde_json::json!({
        "enrolled": false,
        "enrollment_id": null,
        "status": "none",
        "account_id": null,
        "email": null,
        "display_name": null,
    })
}

fn enrolled_report(machine_id: &str, account_id: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "enrolled": true,
        "machine_id": machine_id,
        "account_id": account_id,
    })
}

fn pending_report(enrollment_id: &str, status: &artisan_account::PairStatus) -> serde_json::Value {
    serde_json::json!({
        "enrolled": false,
        "enrollment_id": enrollment_id,
        "status": status.status.clone(),
        "account_id": status.account_id.clone(),
        "email": status.email.clone(),
        "display_name": status.display_name.clone(),
    })
}

fn ask(account_id: &str) -> Result<bool, AskError> {
    cliclack::confirm(format!(
        "Enroll this Forge into account {account_id}? The code alone is not enough: this binds the local key."
    ))
    .initial_value(true)
    .interact()
    .map_err(crate::ui::prompt_error)
}

fn sync_config_now(core: Option<&str>, json: bool) -> Result<(), SyncError> {
    let data_dir = paths::data(App::Forge)?;
    let Some(identity) =
        forge_http::sync::load_machine_identity(&data_dir).map_err(SyncError::Identity)?
    else {
        return Err(SyncError::NotEnrolled);
    };
    if crate::service::is_running().map_err(SyncError::Running)? {
        crate::service::restart().map_err(SyncError::Restart)?;
        if json {
            crate::report::write(&serde_json::json!({"state": "restarting"}));
            return Ok(());
        }
        crate::ui::success("Restarted Forge; it syncs the account config on startup.");
        return Ok(());
    }
    let _lock = forge_http::lock_data_dir(&data_dir)?;
    let store = forge_store::Store::open_current(&data_dir).map_err(|source| SyncError::Store {
        data: data_dir.clone(),
        source: Box::new(source),
    })?;
    let engines = forge_engines::Engines::new(&data_dir);
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(SyncError::Http)?;
    let outcome = runtime()
        .map_err(SyncError::Runtime)?
        .block_on(async {
            forge_http::credentials::apply(&data_dir, &engines, core).await;
            let hub = forge_runs::Hub::new(store, engines, data_dir.clone());
            let outcome = forge_http::sync::sync_config(
                &http,
                &forge_http::core::core_base_url(core),
                &identity.machine_id,
                &identity.secret,
                &hub,
                &data_dir,
            )
            .await;
            hub.shutdown();
            outcome
        })
        .map_err(|source| SyncError::Sync {
            machine_id: identity.machine_id.clone(),
            source,
        })?;
    match outcome {
        forge_http::sync::ConfigOutcome::Updated { state, kept_local } => {
            if json {
                crate::report::write(
                    &serde_json::json!({"state": "updated", "version": state.version, "kept_local": kept_local.iter().map(|item| &item.name).collect::<Vec<_>>() }),
                );
                return Ok(());
            }
            crate::ui::success(format!("Applied config bundle version {}.", state.version));
            for kept in kept_local {
                crate::ui::warning(format!(
                    "Kept the MCP server {} created on this machine; the account's server of the same name was not applied. Rename one of them to use both.",
                    kept.name
                ));
            }
        }
        forge_http::sync::ConfigOutcome::Current(state) => {
            if json {
                crate::report::write(
                    &serde_json::json!({"state": "current", "version": state.version}),
                );
                return Ok(());
            }
            crate::ui::print(format_args!(
                "Config is current (version {}).",
                state.version
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/account/state.rs"]
mod tests;
