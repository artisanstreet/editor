use super::kde::{data, read, write};
use std::{
    io,
    path::PathBuf,
    process::{Command, Stdio},
};

pub(super) const EXTENSION: &str = "computer@artisan.street";
const METADATA: &str = include_str!("../../assets/gnome/metadata.json");
const CODE: &str = include_str!("../../assets/gnome/extension.js");
const PROGRAM: &str = "@PROGRAM@";
const SHELL: &str = "org.gnome.shell";
const ENABLED: &str = "enabled-extensions";

#[derive(Debug, thiserror::Error)]
pub enum GnomeError {
    #[error("find the home folder")]
    Homeless,
    #[error("find this program")]
    Here(#[source] io::Error),
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("ask GNOME for its extensions")]
    Settings(#[source] io::Error),
    #[error("GNOME refused to change its extensions: {answer}")]
    Refused { answer: String },
}

fn settings(arguments: &[&str]) -> Result<String, GnomeError> {
    let output = Command::new("gsettings")
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(GnomeError::Settings)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(GnomeError::Refused {
            answer: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

pub(super) fn with_extension(enabled: &str) -> Option<String> {
    let quoted = format!("'{EXTENSION}'");
    if enabled.contains(&quoted) {
        return None;
    }
    let inside = enabled
        .trim()
        .trim_start_matches("@as")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    Some(if inside.is_empty() {
        format!("[{quoted}]")
    } else {
        format!("[{inside}, {quoted}]")
    })
}

pub(super) fn install() -> Result<(), GnomeError> {
    let home = std::env::home_dir().ok_or(GnomeError::Homeless)?;
    let program = std::env::current_exe().map_err(GnomeError::Here)?;
    let named = serde_json::to_string(&program.to_string_lossy())
        .expect("invariant: a path always becomes JSON text");
    let folder = data(&home).join("gnome-shell/extensions").join(EXTENSION);
    for (name, text) in [
        ("metadata.json", METADATA.to_owned()),
        ("extension.js", CODE.replace(PROGRAM, &named)),
    ] {
        let path = folder.join(name);
        let known = read(&path).map_err(|source| GnomeError::Read {
            path: path.clone(),
            source,
        })?;
        if known.as_deref() != Some(text.as_str()) {
            write(&path, &text).map_err(|source| GnomeError::Write { path, source })?;
        }
    }
    if let Some(enabled) = with_extension(&settings(&["get", SHELL, ENABLED])?) {
        settings(&["set", SHELL, ENABLED, &enabled])?;
    }
    Ok(())
}
