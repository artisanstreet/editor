use super::membership::{Membership, machine_client, membership, refused_as_removed};
use super::{
    Account, AccountFileError, AccountReport, ConfirmError, account_path, client, finish_confirm,
    label_default, load_account, runtime,
};
use crate::paths::{self, LocateError};
use crate::ui::{self, AskError};
use artisan_account::network::NetworkError;
use artisan_account::{
    AUTH_ORIGIN, AccountProfile, CoreSessionClient, MachineKeyError, MachineKeypair,
    RemoteRedeemed, RemoteSignIn, SessionToken,
};
use artisan_paths::App;
use clap::Args;
use forge_http::core::{BuildCoreClientError, CoreCallError};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

const APPROVAL_POLL: Duration = Duration::from_secs(2);
const APPROVAL_WINDOW: Duration = Duration::from_mins(10);
const UNREACHABLE_POLLS: u32 = 20;

#[derive(Args, Default)]
pub(crate) struct LoginArgs {
    #[arg(
        long,
        help = "Name other computers see for this one (default: hostname)"
    )]
    label: Option<String>,
    #[arg(long, short, help = "Pair this computer without asking")]
    yes: bool,
    #[arg(long, hide = true)]
    auth: Option<String>,
}

impl LoginArgs {
    pub(crate) const fn labelled(label: Option<String>, yes: bool) -> Self {
        Self {
            label,
            yes,
            auth: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum LoginError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("no Forge is installed at {}; install it with `ae services install`", binary.display())]
    NoForge { binary: PathBuf },
    #[error(transparent)]
    File(#[from] AccountFileError),
    #[error(transparent)]
    Ask(#[from] AskError),
    #[error("give this computer a name with --label")]
    NoLabel,
    #[error("start the account runtime")]
    Runtime(#[source] std::io::Error),
    #[error("build the Core client")]
    Session(#[source] NetworkError),
    #[error(transparent)]
    Client(#[from] BuildCoreClientError),
    #[error(transparent)]
    Link(#[from] artisan_account::remote::LinkSecretError),
    #[error("check whether the sign-in was approved")]
    Poll(#[source] Box<NetworkError>),
    #[error(
        "nobody approved the sign-in within {} minutes; run `ae account login` again",
        APPROVAL_WINDOW.as_secs() / 60
    )]
    Unapproved,
    #[error("the approval ran out before this computer collected it; run `ae account login` again")]
    Lapsed(#[source] Box<NetworkError>),
    #[error("load the account")]
    Profile(#[source] NetworkError),
    #[error("generate a machine key")]
    Key(#[source] MachineKeyError),
    #[error("start pairing {label:?}")]
    Enroll {
        label: String,
        #[source]
        source: Box<CoreCallError>,
    },
    #[error("add enrollment {enrollment_id} to account {account_id}")]
    Claim {
        enrollment_id: String,
        account_id: String,
        #[source]
        source: Box<NetworkError>,
    },
    #[error(transparent)]
    Confirm(#[from] ConfirmError),
}

#[derive(Debug)]
enum Waiting {
    Again { unreachable: u32 },
    Approved(SessionToken),
    Failed(LoginError),
}

fn after_poll(
    answer: Result<RemoteRedeemed, NetworkError>,
    unreachable: u32,
    waited: Duration,
) -> Waiting {
    match answer {
        Ok(RemoteRedeemed::SignedIn(session)) => Waiting::Approved(session),
        Ok(RemoteRedeemed::Pending) if waited >= APPROVAL_WINDOW => {
            Waiting::Failed(LoginError::Unapproved)
        }
        Ok(RemoteRedeemed::Pending) => Waiting::Again { unreachable: 0 },
        Err(error) if error.core_code() == Some("unauthorized") => {
            Waiting::Failed(LoginError::Lapsed(Box::new(error)))
        }
        Err(error) if error.is_unreachable() && unreachable < UNREACHABLE_POLLS => {
            tracing::debug!(
                error = %diagnostics::chain(&error),
                "couldn't check the sign-in; trying again"
            );
            Waiting::Again {
                unreachable: unreachable + 1,
            }
        }
        Err(error) => Waiting::Failed(LoginError::Poll(Box::new(error))),
    }
}

fn wait_for_approval(
    runtime: &Runtime,
    http: &CoreSessionClient,
    sign_in: &RemoteSignIn,
) -> Result<SessionToken, LoginError> {
    let started = Instant::now();
    let mut unreachable = 0;
    loop {
        let answer = runtime.block_on(http.remote_redeem(sign_in.verifier()));
        match after_poll(answer, unreachable, started.elapsed()) {
            Waiting::Approved(session) => return Ok(session),
            Waiting::Failed(error) => return Err(error),
            Waiting::Again { unreachable: next } => unreachable = next,
        }
        std::thread::sleep(APPROVAL_POLL);
    }
}

fn invitation(link: &str, code: &str) -> String {
    format!("{link}\n\nOpen it on any device and check that the page shows {code}.")
}

fn question(membership: &Membership, label: &str, email: &str) -> String {
    let ask = match membership {
        Membership::Unpaired | Membership::Member { .. } => {
            format!("Pair {label:?} with {email}?")
        }
        Membership::Removed => {
            format!("This computer was removed from {email}. Pair {label:?} again?")
        }
        Membership::Elsewhere { email: Some(other) } => {
            format!("This computer is paired with {other}. Move {label:?} to {email}?")
        }
        Membership::Elsewhere { email: None } => {
            format!("This computer is paired with another account. Move {label:?} to {email}?")
        }
    };
    format!(
        "{ask}\nYour Editors and other paired computers will be able to run agents on this computer, and it on them."
    )
}

struct Pairing<'a> {
    core: Option<&'a str>,
    runtime: &'a Runtime,
    http: &'a CoreSessionClient,
    session: &'a SessionToken,
    profile: AccountProfile,
    label: String,
}

impl Pairing<'_> {
    fn pair(&self) -> Result<(), LoginError> {
        let key = MachineKeypair::generate().map_err(LoginError::Key)?;
        let machines = client(self.core)?;
        let created = self
            .runtime
            .block_on(machines.enroll_start(key.public(), &self.label, key.secret()))
            .map_err(|source| LoginError::Enroll {
                label: self.label.clone(),
                source: Box::new(source),
            })?;
        self.runtime
            .block_on(self.http.claim_enrollment(
                self.session,
                &artisan_account::normalise_code(&created.code),
            ))
            .map_err(|source| LoginError::Claim {
                enrollment_id: created.enrollment_id.clone(),
                account_id: self.profile.account_id.clone(),
                source: Box::new(source),
            })?;
        finish_confirm(
            self.runtime,
            &machines,
            key,
            &created.enrollment_id,
            &self.profile.account_id,
            Some(self.profile.email.clone()),
            self.core,
        )?;
        Ok(())
    }

    fn leave(&self, previous: &Account) -> Result<(), LoginError> {
        let Some(machine) = machine_client(self.core, previous).map_err(LoginError::Session)?
        else {
            return Ok(());
        };
        match self.runtime.block_on(machine.leave_account()) {
            Ok(()) => {}
            Err(error) if refused_as_removed(&error) => {}
            Err(error) => ui::warning(format!(
                "This computer is still listed on its old account as {}; remove it there: {}",
                machine.machine_id(),
                diagnostics::chain(&error)
            )),
        }
        Ok(())
    }
}

fn settle(
    core: Option<&str>,
    runtime: &Runtime,
    http: &CoreSessionClient,
    session: &SessionToken,
    label: String,
    yes: bool,
) -> Result<(), LoginError> {
    let profile = runtime
        .block_on(http.me(session))
        .map_err(LoginError::Profile)?;
    let local = load_account(&account_path()?)?;
    let found = membership(&local, &profile);
    if let Membership::Member { label } = &found {
        ui::outro(format!(
            "{label:?} is already paired with {}.",
            profile.email
        ));
        return Ok(());
    }
    let pair = yes
        || cliclack::confirm(question(&found, &label, &profile.email))
            .initial_value(true)
            .interact()
            .map_err(ui::prompt_error)?;
    if !pair {
        ui::outro("Not paired. Nothing changed on this computer.");
        return Ok(());
    }
    let pairing = Pairing {
        core,
        runtime,
        http,
        session,
        profile,
        label,
    };
    let progress = ui::Progress::spinner("Pairing this computer");
    match pairing.pair() {
        Ok(()) => progress.clear(),
        Err(error) => {
            progress.fail("Couldn't pair this computer");
            return Err(error);
        }
    }
    if matches!(found, Membership::Elsewhere { .. }) {
        pairing.leave(&local)?;
    }
    ui::outro(format!(
        "{:?} is paired. It shows up in your Editors.",
        pairing.label
    ));
    Ok(())
}

pub(crate) fn login(core: Option<&str>, args: &LoginArgs) -> Result<(), LoginError> {
    let binary = paths::binary(App::Forge)?;
    if !binary.is_file() {
        return Err(LoginError::NoForge { binary });
    }
    let label = label_default(args.label.as_deref());
    if label.is_empty() {
        return Err(LoginError::NoLabel);
    }
    if !args.yes && !ui::interactive() {
        return Err(ui::needs_flag("whether to pair this computer", "--yes").into());
    }
    ui::intro("Sign in to Artisan");
    let runtime = runtime().map_err(LoginError::Runtime)?;
    let http = CoreSessionClient::new(&forge_http::core::core_base_url(core))
        .map_err(LoginError::Session)?;
    let sign_in = RemoteSignIn::generate()?;
    let link = sign_in.link(args.auth.as_deref().unwrap_or(AUTH_ORIGIN), &label);
    ui::note("Sign in with this link", invitation(&link, &sign_in.code()));
    if crate::platform::has_desktop() {
        crate::platform::open_browser(&link);
    }
    let progress = ui::Progress::spinner("Waiting for you to approve");
    let session = match wait_for_approval(&runtime, &http, &sign_in) {
        Ok(session) => {
            progress.done("Approved");
            session
        }
        Err(error) => {
            progress.fail("Couldn't sign in");
            return Err(error);
        }
    };
    let settled = settle(core, &runtime, &http, &session, label, args.yes);
    if let Err(error) = runtime.block_on(http.revoke_current(&session)) {
        ui::warning(format!(
            "Couldn't end this sign-in; end it from your account's sessions: {}",
            diagnostics::chain(&error)
        ));
    }
    settled
}

pub(crate) fn after_install() {
    let report = match AccountReport::read() {
        Ok(report) => report,
        Err(error) => {
            ui::warning(format!(
                "Couldn't tell whether this computer is paired: {}",
                diagnostics::chain(&error)
            ));
            return;
        }
    };
    if let AccountReport::Paired { .. } = report {
        ui::info(format!("This computer is {report}."));
        return;
    }
    match offer() {
        Ok(()) | Err(LoginError::Ask(AskError::Cancelled)) => {}
        Err(error) => ui::warning(format!(
            "Couldn't pair this computer: {}. Run `ae account login` to try again.",
            diagnostics::chain(&error)
        )),
    }
}

fn offer() -> Result<(), LoginError> {
    let now = cliclack::confirm("Sign in to Artisan to reach this computer from your Editors?")
        .initial_value(true)
        .interact()
        .map_err(ui::prompt_error)?;
    if now {
        login(None, &LoginArgs::default())
    } else {
        ui::info("Run `ae account login` when you want to pair it.");
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/account/login/unit.rs"]
mod tests;
