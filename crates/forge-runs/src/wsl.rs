use std::process::{Command, ExitStatus};
use std::sync::LazyLock;

const KERNEL_RELEASE: &str = "/proc/sys/kernel/osrelease";
const NAME_VARIABLE: &str = "WSL_DISTRO_NAME";

static MACHINE: LazyLock<Machine> = LazyLock::new(Machine::detect);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Machine {
    Native,
    Wsl { distribution: Option<String> },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FindDistributionError {
    #[error("run wslpath")]
    Run(#[source] std::io::Error),
    #[error("wslpath stopped with {status}")]
    Failed { status: ExitStatus },
    #[error("wslpath printed text that is not UTF-8")]
    Encoding(#[source] std::string::FromUtf8Error),
    #[error("wslpath placed the root folder at {root}, which names no distribution")]
    Unnamed { root: String },
}

impl Machine {
    pub(crate) fn current() -> &'static Self {
        &MACHINE
    }

    fn detect() -> Self {
        let inside_wsl = cfg!(target_os = "linux")
            && std::fs::read_to_string(KERNEL_RELEASE)
                .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
        if !inside_wsl {
            return Self::Native;
        }
        let inherited = std::env::var(NAME_VARIABLE)
            .into_iter()
            .map(|name| name.trim().to_owned())
            .find(|name| !name.is_empty());
        let distribution = match inherited.map_or_else(ask_wsl, Ok) {
            Ok(name) => Some(name),
            Err(error) => {
                tracing::warn!(
                    error = %diagnostics::chain(&error),
                    "the Editor can't show this Forge's files in Explorer without its WSL distribution"
                );
                None
            }
        };
        Self::Wsl { distribution }
    }
}

#[must_use]
pub fn distribution() -> Option<&'static str> {
    match Machine::current() {
        Machine::Native => None,
        Machine::Wsl { distribution } => distribution.as_deref(),
    }
}

fn ask_wsl() -> Result<String, FindDistributionError> {
    let output = Command::new("/usr/bin/wslpath")
        .args(["-w", "/"])
        .output()
        .map_err(FindDistributionError::Run)?;
    if !output.status.success() {
        return Err(FindDistributionError::Failed {
            status: output.status,
        });
    }
    let root = String::from_utf8(output.stdout).map_err(FindDistributionError::Encoding)?;
    distribution_in(root.trim()).map(str::to_owned)
}

pub(crate) fn distribution_in(root: &str) -> Result<&str, FindDistributionError> {
    root.strip_prefix(r"\\")
        .and_then(|share| share.split_once('\\'))
        .filter(|(server, _)| {
            server.eq_ignore_ascii_case("wsl.localhost") || server.eq_ignore_ascii_case("wsl$")
        })
        .map(|(_, path)| path.trim_end_matches('\\'))
        .filter(|name| !name.is_empty() && !name.contains('\\'))
        .ok_or_else(|| FindDistributionError::Unnamed {
            root: root.to_owned(),
        })
}

#[cfg(test)]
#[path = "../tests/wsl/unit.rs"]
mod tests;
