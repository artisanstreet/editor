use super::task::{Answer, COMMAND, Finished, Order, Outcome, Task};
use crate::sys;
use std::{
    io::{self, Read as _},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::Duration,
};

const POLL: Duration = Duration::from_millis(100);
const READ: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ElevateError {
    #[error("find this ae")]
    CurrentExe(#[source] io::Error),
    #[error("listen for the administrator step")]
    Listen(#[source] io::Error),
    #[error("create a token for the administrator step")]
    Token(#[from] getrandom::Error),
    #[error("start {program}")]
    Start {
        program: String,
        #[source]
        source: io::Error,
    },
    #[error("wait for the administrator step")]
    Wait(#[source] io::Error),
    #[error("read what the administrator step did")]
    Answer(#[source] io::Error),
    #[error("understand what the administrator step did")]
    Decode(#[source] serde_json::Error),
    #[error("administrator rights weren't given, so nothing changed ({status}){detail}")]
    Unfinished { status: ExitStatus, detail: String },
    #[error("{reason}")]
    Failed { reason: String },
    #[error(transparent)]
    Ask(#[from] crate::ui::AskError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    #[cfg(unix)]
    AlreadyAdministrator,
    #[cfg(any(unix, test))]
    Terminal,
    #[cfg(target_os = "linux")]
    Polkit,
    #[cfg(any(target_os = "macos", test))]
    MacDialog,
    #[cfg(any(windows, test))]
    WindowsPrompt,
}

impl Method {
    const fn asks_in_the_terminal(self) -> bool {
        match self {
            #[cfg(any(unix, test))]
            Self::Terminal => true,
            #[cfg(unix)]
            Self::AlreadyAdministrator => false,
            #[cfg(target_os = "linux")]
            Self::Polkit => false,
            #[cfg(any(target_os = "macos", test))]
            Self::MacDialog => false,
            #[cfg(any(windows, test))]
            Self::WindowsPrompt => false,
        }
    }
}

#[cfg(unix)]
fn method() -> Method {
    let administrator = match sys::output("id", &["-u"]) {
        Ok(user) => user.trim() == "0",
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "ask for administrator rights anyway");
            false
        }
    };
    if administrator {
        Method::AlreadyAdministrator
    } else if io::IsTerminal::is_terminal(&io::stdin()) {
        Method::Terminal
    } else {
        #[cfg(target_os = "macos")]
        {
            Method::MacDialog
        }
        #[cfg(not(target_os = "macos"))]
        {
            Method::Polkit
        }
    }
}

#[cfg(windows)]
const fn method() -> Method {
    Method::WindowsPrompt
}

#[cfg(any(target_os = "macos", test))]
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(any(target_os = "macos", test))]
fn apple_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}

#[cfg_attr(
    all(windows, not(test)),
    expect(
        unused_variables,
        reason = "the Windows prompt has no room for a reason, so ae prints it before asking"
    )
)]
pub(super) fn command(method: Method, ae: &Path, argument: &str, reason: &str) -> Command {
    match method {
        #[cfg(unix)]
        Method::AlreadyAdministrator => {
            let mut command = Command::new(ae);
            command.args([COMMAND, argument]);
            command
        }
        #[cfg(any(unix, test))]
        Method::Terminal => {
            let mut command = Command::new("sudo");
            command
                .args([
                    "-p",
                    &format!("{}\nPassword for %u: ", reason.replace('%', "%%")),
                    "--",
                ])
                .arg(ae)
                .args([COMMAND, argument]);
            command
        }
        #[cfg(target_os = "linux")]
        Method::Polkit => {
            let mut command = Command::new("pkexec");
            command.arg(ae).args([COMMAND, argument]);
            command
        }
        #[cfg(any(target_os = "macos", test))]
        Method::MacDialog => {
            let script = format!(
                "{} {COMMAND} {argument}",
                shell_quote(&ae.display().to_string())
            );
            let mut command = Command::new("/usr/bin/osascript");
            command.arg("-e").arg(format!(
                "do shell script {} with prompt {} with administrator privileges",
                apple_quote(&script),
                apple_quote(reason)
            ));
            command
        }
        #[cfg(any(windows, test))]
        Method::WindowsPrompt => sys::powershell_command(&format!(
            "$ErrorActionPreference = 'Stop'; \
             $administrator = Start-Process -FilePath {} -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
             -ArgumentList '{COMMAND}','{argument}'; exit $administrator.ExitCode",
            sys::ps_quote(ae)
        )),
    }
}

fn hear(listener: &TcpListener, token: &str) -> Result<Option<Outcome>, ElevateError> {
    let (mut stream, _) = match listener.accept() {
        Ok(accepted) => accepted,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
        Err(source) => return Err(ElevateError::Answer(source)),
    };
    let mut text = Vec::new();
    stream
        .set_nonblocking(false)
        .and_then(|()| stream.set_read_timeout(Some(READ)))
        .and_then(|()| stream.read_to_end(&mut text))
        .map_err(ElevateError::Answer)?;
    let answer: Answer = serde_json::from_slice(&text).map_err(ElevateError::Decode)?;
    if answer.token == token {
        Ok(Some(answer.outcome))
    } else {
        tracing::warn!("ignore an answer that isn't from the administrator step");
        Ok(None)
    }
}

pub(super) fn run_with(
    method: Method,
    ae: &Path,
    task: &Task,
    reason: &str,
) -> Result<Finished, ElevateError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(ElevateError::Listen)?;
    listener
        .set_nonblocking(true)
        .map_err(ElevateError::Listen)?;
    let mut token = [0; 32];
    getrandom::fill(&mut token)?;
    let order = Order {
        task: task.clone(),
        answer: listener.local_addr().map_err(ElevateError::Listen)?.port(),
        token: hex::encode(token),
    };
    let mut command = command(method, ae, &order.argument(), reason);
    let program = command.get_program().to_string_lossy().into_owned();
    if !method.asks_in_the_terminal() {
        command.stdin(Stdio::null());
    }
    let mut child = command
        .stdout(Stdio::null())
        .stderr(if method.asks_in_the_terminal() {
            Stdio::inherit()
        } else {
            Stdio::piped()
        })
        .spawn()
        .map_err(|source| ElevateError::Start { program, source })?;
    let mut outcome = None;
    let status = loop {
        if outcome.is_none() {
            outcome = hear(&listener, &order.token)?;
        }
        if let Some(status) = child.try_wait().map_err(ElevateError::Wait)? {
            break status;
        }
        std::thread::sleep(POLL);
    };
    if outcome.is_none() {
        outcome = hear(&listener, &order.token)?;
    }
    match outcome {
        Some(Outcome::Finished(finished)) => Ok(finished),
        Some(Outcome::Failed { reason }) => Err(ElevateError::Failed { reason }),
        None => {
            let mut said = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                stderr
                    .read_to_string(&mut said)
                    .map_err(ElevateError::Answer)?;
            }
            let said = said.trim();
            Err(ElevateError::Unfinished {
                status,
                detail: if said.is_empty() {
                    String::new()
                } else {
                    format!(": {said}")
                },
            })
        }
    }
}

pub(super) fn run(task: &Task, reason: &str) -> Result<Finished, ElevateError> {
    let ae: PathBuf = std::env::current_exe().map_err(ElevateError::CurrentExe)?;
    run_with(method(), &ae, task, reason)
}

#[cfg(test)]
#[path = "../../tests/desktop/elevation.rs"]
mod tests;
