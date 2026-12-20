use super::membership::{Membership, machine_client, membership, refused_as_removed};
use super::{
    Account, AccountFileError, AccountReport, ConfirmError, account_path, client, finish_confirm,
    label_default, load_account, runtime,
};
use crate::paths::{self, LocateError};
use crate::ui::{self, AskError};
use artisan_account::browser::{
    self, AUTH_ORIGIN, Callback, Handoff, Problem, Provider, ReceiveError, SIGN_IN_TIMEOUT,
};
use artisan_account::network::NetworkError;
use artisan_account::{
    AccountProfile, CoreSessionClient, MachineKeyError, MachineKeypair, SessionToken,
};
use artisan_paths::App;
use clap::Args;
use forge_http::core::{BuildCoreClientError, CoreCallError};
use std::path::PathBuf;
use std::time::Duration;
use tokio::runtime::Runtime;

const APPROVAL_POLL: Duration = Duration::from_secs(3);
const UNREACHABLE_POLLS: u32 = 20;

#[derive(Args, Default)]
pub(crate) struct LoginArgs {
    #[arg(
        long,
        value_name = "PROVIDER",
        value_parser = parse_provider,
        conflicts_with = "email",
        help = "Sign in through your browser with google or github"
    )]
    with: Option<Provider>,
    #[arg(long, help = "Sign in with a link sent to your account's email")]
    email: Option<String>,
    #[arg(
        long,
        help = "Name other computers see for this one (default: hostname)"
    )]
    label: Option<String>,
    #[arg(long, short, help = "Pair this computer without asking")]
    yes: bool,
}

impl LoginArgs {
    pub(crate) const fn labelled(label: Option<String>, yes: bool) -> Self {
        Self {
            with: None,
            email: None,
            label,
            yes,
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
    #[error("make the browser hand-off secrets")]
    Handoff(#[source] getrandom::Error),
    #[error("listen for the browser's redirect")]
    Listen(#[source] std::io::Error),
    #[error(transparent)]
    Receive(#[from] ReceiveError),
    #[error("{}", problem.message(*provider))]
    Browser {
        provider: Provider,
        problem: Problem,
    },
    #[error("finish the {} sign-in", provider.name())]
    Redeem {
        provider: Provider,
        #[source]
        source: Box<NetworkError>,
    },
    #[error("email a sign-in link")]
    Request(#[source] NetworkError),
    #[error("check sign-in {request_id}")]
    Poll {
        request_id: String,
        #[source]
        source: Box<NetworkError>,
    },
    #[error(
        "sign-in {request_id} ended before it was approved ({status}); run `ae account login` again"
    )]
    Unapproved { request_id: String, status: String },
    #[error("finish sign-in {request_id}")]
    Finish {
        request_id: String,
        #[source]
        source: Box<NetworkError>,
    },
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

struct SignIn<'a> {
    runtime: &'a Runtime,
    http: &'a CoreSessionClient,
    request_id: String,
    request_secret: String,
}

struct Approval {
    second_factor: bool,
}

impl SignIn<'_> {
    fn wait(&self) -> Result<Approval, LoginError> {
        let mut unreachable = 0;
        loop {
            match self.runtime.block_on(
                self.http
                    .magic_status(&self.request_id, &self.request_secret),
            ) {
                Ok(status) => match status.status.as_str() {
                    "pending" => unreachable = 0,
                    "email_approved" => {
                        return Ok(Approval {
                            second_factor: status.totp_required,
                        });
                    }
                    _ => {
                        return Err(LoginError::Unapproved {
                            request_id: self.request_id.clone(),
                            status: status.status,
                        });
                    }
                },
                Err(error) if error.is_unreachable() && unreachable < UNREACHABLE_POLLS => {
                    unreachable += 1;
                    tracing::debug!(
                        request_id = self.request_id,
                        error = %diagnostics::chain(&error),
                        "couldn't check the sign-in; trying again"
                    );
                }
                Err(source) => {
                    return Err(LoginError::Poll {
                        request_id: self.request_id.clone(),
                        source: Box::new(source),
                    });
                }
            }
            std::thread::sleep(APPROVAL_POLL);
        }
    }

    fn finish(&self, approval: &Approval) -> Result<SessionToken, LoginError> {
        loop {
            let factor = if approval.second_factor {
                Some(ask_second_factor()?)
            } else {
                None
            };
            let (totp, recovery) = match &factor {
                Some(SecondFactor::Authenticator(code)) => (Some(code.as_str()), None),
                Some(SecondFactor::Recovery(code)) => (None, Some(code.as_str())),
                None => (None, None),
            };
            match self.runtime.block_on(self.http.magic_finalize(
                &self.request_id,
                &self.request_secret,
                totp,
                recovery,
            )) {
                Ok((_, session)) => return Ok(session),
                Err(error) if factor.is_some() && error.core_code() == Some("forbidden") => {
                    ui::warning("That code didn't work. Try again.");
                }
                Err(source) => {
                    return Err(LoginError::Finish {
                        request_id: self.request_id.clone(),
                        source: Box::new(source),
                    });
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SecondFactor {
    Authenticator(String),
    Recovery(String),
}

fn second_factor(typed: &str) -> SecondFactor {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_digit()) {
        SecondFactor::Authenticator(digits)
    } else {
        SecondFactor::Recovery(typed.trim().to_owned())
    }
}

fn ask_second_factor() -> Result<SecondFactor, AskError> {
    if !ui::interactive() {
        return Err(AskError::TerminalOnly {
            question: "for your two-factor code".to_owned(),
        });
    }
    let typed: String = cliclack::input("Two-factor or recovery code")
        .interact()
        .map_err(ui::prompt_error)?;
    Ok(second_factor(&typed))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Method {
    Browser(Provider),
    Email(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MethodChoice {
    Browser(Provider),
    Email,
}

fn parse_provider(value: &str) -> Result<Provider, String> {
    Provider::ALL
        .into_iter()
        .find(|provider| provider.name().eq_ignore_ascii_case(value))
        .ok_or_else(|| "sign in with google or github".to_owned())
}

fn choose_method(args: &LoginArgs) -> Result<Method, AskError> {
    match (args.with, args.email.as_deref()) {
        (Some(provider), _) => Ok(Method::Browser(provider)),
        (None, Some(email)) => Ok(Method::Email(email.trim().to_owned())),
        (None, None) if ui::interactive() => ask_method(),
        (None, None) => Err(ui::needs_flag(
            "how you sign in",
            "--with google, --with github or --email",
        )),
    }
}

fn ask_method() -> Result<Method, AskError> {
    let mut choices = Provider::ALL
        .map(|provider| (MethodChoice::Browser(provider), provider.name(), ""))
        .to_vec();
    choices.push((MethodChoice::Email, "Email link", ""));
    match cliclack::select("Sign in with")
        .items(&choices)
        .interact()
        .map_err(ui::prompt_error)?
    {
        MethodChoice::Browser(provider) => Ok(Method::Browser(provider)),
        MethodChoice::Email => ask_email().map(Method::Email),
    }
}

fn ask_email() -> Result<String, AskError> {
    let typed: String = cliclack::input("Email")
        .placeholder("you@example.com")
        .validate(|typed: &String| {
            if typed.trim().contains('@') {
                Ok(())
            } else {
                Err("Enter your account's email address")
            }
        })
        .interact()
        .map_err(ui::prompt_error)?;
    Ok(typed.trim().to_owned())
}

fn sign_in_by_email(
    runtime: &Runtime,
    http: &CoreSessionClient,
    email: &str,
    label: &str,
) -> Result<SessionToken, LoginError> {
    let requested = runtime
        .block_on(http.magic_request(email, label))
        .map_err(LoginError::Request)?;
    let sign_in = SignIn {
        runtime,
        http,
        request_id: requested.request_id,
        request_secret: requested.request_secret,
    };
    let progress = ui::Progress::spinner(format!("Open the link sent to {email}, on any device"));
    let approval = match sign_in.wait() {
        Ok(approval) => {
            progress.done(format!("Approved from {email}"));
            approval
        }
        Err(error) => {
            progress.fail("Couldn't sign in");
            return Err(error);
        }
    };
    sign_in.finish(&approval)
}

fn sign_in_by_browser(
    runtime: &Runtime,
    http: &CoreSessionClient,
    provider: Provider,
) -> Result<SessionToken, LoginError> {
    let handoff = Handoff::generate().map_err(LoginError::Handoff)?;
    let (listener, port) = browser::bind().map_err(LoginError::Listen)?;
    let url = handoff.start_url(AUTH_ORIGIN, provider, port);
    ui::step(format!(
        "Finish in a browser on this computer. If none opens, visit:\n{url}"
    ));
    crate::platform::open_browser(&url);
    let progress = ui::Progress::spinner(format!("Waiting for {}", provider.name()));
    let redeemed = runtime.block_on(async {
        match browser::receive(listener, handoff.state(), AUTH_ORIGIN, SIGN_IN_TIMEOUT).await? {
            Callback::Code(code) => http
                .desktop_redeem(&code, handoff.verifier())
                .await
                .map(|(_, session)| session)
                .map_err(|source| LoginError::Redeem {
                    provider,
                    source: Box::new(source),
                }),
            Callback::Problem(problem) => Err(LoginError::Browser { provider, problem }),
        }
    });
    match redeemed {
        Ok(session) => {
            progress.done(format!("Signed in with {}", provider.name()));
            Ok(session)
        }
        Err(error) => {
            progress.fail("Couldn't sign in");
            Err(error)
        }
    }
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
    let method = choose_method(args)?;
    let runtime = runtime().map_err(LoginError::Runtime)?;
    let http = CoreSessionClient::new(&forge_http::core::core_base_url(core))
        .map_err(LoginError::Session)?;
    let session = match &method {
        Method::Browser(provider) => sign_in_by_browser(&runtime, &http, *provider)?,
        Method::Email(email) => sign_in_by_email(&runtime, &http, email, &label)?,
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
