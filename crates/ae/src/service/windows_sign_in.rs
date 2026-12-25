use crate::sys::{self, RunError};

#[derive(Debug, thiserror::Error)]
pub(crate) enum SignInError {
    #[error("a Windows command can't name the WSL distribution {distro:?}")]
    Unrepresentable { distro: String },
    #[error("tell Windows to start Forge in {distro} at sign-in")]
    Register {
        distro: String,
        #[source]
        source: RunError,
    },
    #[error("stop Windows starting Forge in {distro} at sign-in")]
    Unregister {
        distro: String,
        #[source]
        source: RunError,
    },
}

fn value_name(distro: &str) -> String {
    format!("{} ({distro})", super::RUN_VALUE)
}

pub(super) fn command(distro: &str) -> Result<String, SignInError> {
    if distro.is_empty() || distro.contains(['"', '%', '\r', '\n']) {
        return Err(SignInError::Unrepresentable {
            distro: distro.to_owned(),
        });
    }
    Ok(format!(
        "conhost.exe --headless wsl.exe -d \"{distro}\" --exec sh -c \"cd && .local/bin/ae forge start; exec tail -f /dev/null\""
    ))
}

pub(super) fn register(distro: &str) -> Result<(), SignInError> {
    let command = command(distro)?;
    sys::run(
        "reg.exe",
        &[
            "add",
            super::RUN_KEY,
            "/v",
            &value_name(distro),
            "/d",
            &command,
            "/f",
        ],
    )
    .map_err(|source| SignInError::Register {
        distro: distro.to_owned(),
        source,
    })
}

pub(super) fn unregister(distro: &str) -> Result<(), SignInError> {
    let name = value_name(distro);
    match sys::run("reg.exe", &["query", super::RUN_KEY, "/v", &name]) {
        Ok(()) => {
            sys::run("reg.exe", &["delete", super::RUN_KEY, "/v", &name, "/f"]).map_err(|source| {
                SignInError::Unregister {
                    distro: distro.to_owned(),
                    source,
                }
            })
        }
        Err(RunError::Failed { .. } | RunError::Start { .. }) => Ok(()),
        Err(source @ RunError::PowerShell { .. }) => Err(SignInError::Unregister {
            distro: distro.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
#[path = "../../tests/service/windows_sign_in.rs"]
mod tests;
