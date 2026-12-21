use crate::sys::{self, RunError};
use forge_http::endpoints::DirectPort;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

const UFW_SETTINGS: &str = "/etc/ufw/ufw.conf";
const UFW_DEFAULTS: &str = "/etc/default/ufw";
const MACOS_FIREWALL: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
const FIREWALLD_SAYS_NO: i32 = 1;
const FIREWALLD_NOT_RUNNING: i32 = 252;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Guard {
    Ufw,
    Firewalld,
    Macos,
    Windows,
}

impl fmt::Display for Guard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ufw => "ufw",
            Self::Firewalld => "firewalld",
            Self::Macos => "the macOS firewall",
            Self::Windows => "the Windows firewall",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Direct {
    Open,
    Blocked { by: Guard, allow: String },
    Unsure { by: Guard, allow: String },
}

impl fmt::Display for Direct {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open => f.write_str("expected to work"),
            Self::Blocked { by, allow } => {
                write!(f, "blocked by {by}; allow them with `{allow}`")
            }
            Self::Unsure { by, allow } => write!(
                f,
                "{by} is on and may block them; allow them with `{allow}`"
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DirectError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("ask firewalld whether it is running")]
    Firewalld(#[source] RunError),
    #[error("ask the macOS firewall whether it is on")]
    Macos(#[source] RunError),
    #[error("the macOS firewall answered {answer:?} when asked whether it is on")]
    MacosAnswer { answer: String },
    #[error("find Forge's program")]
    Program(#[source] artisan_paths::RootError),
    #[error(transparent)]
    Windows(#[from] super::FirewallError),
}

fn setting<'a>(settings: &'a str, name: &str) -> Option<&'a str> {
    settings
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim().trim_matches(['"', '\'']))
        .next_back()
}

pub(crate) fn ufw_filters(settings: &str, defaults: &str) -> bool {
    let enabled =
        setting(settings, "ENABLED").is_some_and(|value| value.eq_ignore_ascii_case("yes"));
    let lets_everything_in = setting(defaults, "DEFAULT_INPUT_POLICY")
        .is_some_and(|policy| policy.eq_ignore_ascii_case("ACCEPT"));
    enabled && !lets_everything_in
}

pub(crate) fn macos_firewall_is_on(answer: &str) -> Option<bool> {
    let state = answer.split_once("State = ")?.1;
    let state: u8 = state
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    Some(state != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppRule {
    Permitted,
    Blocked,
    Unlisted,
}

pub(crate) fn macos_app_rule(answer: &str) -> AppRule {
    let answer = answer.trim_end();
    if answer.ends_with("is permitted.") {
        AppRule::Permitted
    } else if answer.ends_with("is blocked.") {
        AppRule::Blocked
    } else {
        AppRule::Unlisted
    }
}

fn shell_quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

pub(crate) fn macos_allow(forge: &Path) -> String {
    let forge = shell_quoted(forge);
    format!("sudo {MACOS_FIREWALL} --add {forge} && sudo {MACOS_FIREWALL} --unblockapp {forge}")
}

fn ufw_allow(port: DirectPort) -> String {
    format!("sudo ufw allow {}/tcp", port.number())
}

fn firewalld_allow(port: DirectPort) -> String {
    let port = port.number();
    format!("sudo firewall-cmd --permanent --add-port={port}/tcp && sudo firewall-cmd --reload")
}

fn read(path: &str) -> Result<String, DirectError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(source) => Err(DirectError::Read {
            path: PathBuf::from(path),
            source,
        }),
    }
}

fn firewalld(port: DirectPort) -> Result<Option<Direct>, DirectError> {
    match sys::output("firewall-cmd", &["--state"]) {
        Ok(_running) => {}
        Err(RunError::Failed { status, .. }) if status.code() != Some(FIREWALLD_NOT_RUNNING) => {}
        Err(RunError::Start { .. } | RunError::Failed { .. }) => return Ok(None),
        Err(source @ RunError::PowerShell { .. }) => return Err(DirectError::Firewalld(source)),
    }
    let by = Guard::Firewalld;
    let allow = firewalld_allow(port);
    let port = format!("--query-port={}/tcp", port.number());
    Ok(Some(match sys::output("firewall-cmd", &[&port]) {
        Ok(_listed) => Direct::Open,
        Err(RunError::Failed { status, .. }) if status.code() == Some(FIREWALLD_SAYS_NO) => {
            Direct::Blocked { by, allow }
        }
        Err(RunError::Start { .. } | RunError::Failed { .. } | RunError::PowerShell { .. }) => {
            Direct::Unsure { by, allow }
        }
    }))
}

fn on_linux(port: DirectPort) -> Result<Direct, DirectError> {
    if ufw_filters(&read(UFW_SETTINGS)?, &read(UFW_DEFAULTS)?) {
        return Ok(Direct::Unsure {
            by: Guard::Ufw,
            allow: ufw_allow(port),
        });
    }
    Ok(firewalld(port)?.unwrap_or(Direct::Open))
}

fn on_macos() -> Result<Direct, DirectError> {
    let answer = sys::output(MACOS_FIREWALL, &["--getglobalstate"]).map_err(DirectError::Macos)?;
    let on = macos_firewall_is_on(&answer).ok_or_else(|| DirectError::MacosAnswer {
        answer: answer.trim().to_owned(),
    })?;
    if !on {
        return Ok(Direct::Open);
    }
    let forge = artisan_paths::App::Forge
        .binary()
        .map_err(DirectError::Program)?;
    let by = Guard::Macos;
    let allow = macos_allow(&forge);
    let rule = sys::output(
        MACOS_FIREWALL,
        &["--getappblocked", &forge.display().to_string()],
    )
    .map_err(DirectError::Macos)?;
    Ok(match macos_app_rule(&rule) {
        AppRule::Permitted => Direct::Open,
        AppRule::Blocked => Direct::Blocked { by, allow },
        AppRule::Unlisted => Direct::Unsure { by, allow },
    })
}

fn through_windows() -> Result<Direct, DirectError> {
    Ok(if super::missing()?.is_empty() {
        Direct::Open
    } else {
        Direct::Blocked {
            by: Guard::Windows,
            allow: "ae services install".to_owned(),
        }
    })
}

pub(crate) fn expected(port: DirectPort) -> Result<Direct, DirectError> {
    if super::applies() {
        through_windows()
    } else if cfg!(target_os = "macos") {
        on_macos()
    } else {
        on_linux(port)
    }
}

#[cfg(test)]
#[path = "../../tests/firewall/direct.rs"]
mod tests;
