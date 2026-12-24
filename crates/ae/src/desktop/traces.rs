use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const EXTENSION: &str = "computer@artisan.street";
const ENTRY: &str = "applications/street.artisan.computer.desktop";
const SWITCH: &str = ".cua-driver/kwin-window-capture";
const SHELL: &str = "org.gnome.shell";
const ENABLED: &str = "enabled-extensions";

#[derive(Debug, thiserror::Error)]
pub(crate) enum TraceError {
    #[error("find the home folder")]
    Homeless,
    #[error("remove {path}")]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("run {program}")]
    Run {
        program: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("GNOME refused to forget Artisan's extension: {answer}")]
    Refused { answer: String },
}

fn gone(path: &Path, removed: io::Result<()>) -> Result<bool, TraceError> {
    match removed {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(TraceError::Remove {
            path: path.to_owned(),
            source,
        }),
    }
}

fn remove_file(path: &Path) -> Result<bool, TraceError> {
    gone(path, std::fs::remove_file(path))
}

fn settings(arguments: &[&str]) -> Result<String, TraceError> {
    let output = Command::new("gsettings")
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| TraceError::Run {
            program: "gsettings",
            source,
        })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(TraceError::Refused {
            answer: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

fn without_extension(enabled: &str) -> Option<String> {
    let ours = format!("'{EXTENSION}'");
    let inside = enabled.trim().strip_prefix('[')?.strip_suffix(']')?;
    let names: Vec<&str> = inside.split(',').map(str::trim).collect();
    let kept: Vec<&str> = names.iter().copied().filter(|name| *name != ours).collect();
    (kept.len() < names.len()).then(|| format!("[{}]", kept.join(", ")))
}

fn leave_gnome(data: &Path) -> Result<(), TraceError> {
    let folder = data.join("gnome-shell/extensions").join(EXTENSION);
    if !gone(&folder, std::fs::remove_dir_all(&folder))? {
        return Ok(());
    }
    if let Some(enabled) = without_extension(&settings(&["get", SHELL, ENABLED])?) {
        settings(&["set", SHELL, ENABLED, &enabled])?;
    }
    Ok(())
}

fn leave_kde(home: &Path, data: &Path) -> Result<(), TraceError> {
    if !remove_file(&data.join(ENTRY))? {
        return Ok(());
    }
    remove_file(&home.join(SWITCH))?;
    Command::new("kbuildsycoca6")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(drop)
        .map_err(|source| TraceError::Run {
            program: "kbuildsycoca6",
            source,
        })
}

pub(super) fn clear() -> Result<(), TraceError> {
    let home = std::env::home_dir().ok_or(TraceError::Homeless)?;
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| home.join(".local/share"), PathBuf::from);
    leave_kde(&home, &data)?;
    leave_gnome(&data)
}

#[cfg(test)]
#[path = "../../tests/desktop/traces.rs"]
mod tests;
