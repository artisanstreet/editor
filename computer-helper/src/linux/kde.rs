use platform_linux::wayland::kwin_capture;
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const ENTRY: &str = "applications/street.artisan.computer.desktop";
const SWITCH: &str = ".cua-driver/kwin-window-capture";
const NOTICE: Duration = Duration::from_secs(6);
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
pub enum KdeError {
    #[error("find the home folder")]
    Homeless,
    #[error("find this program")]
    Here(#[source] io::Error),
    #[error("{path} can't be named in a desktop entry")]
    Unnameable { path: PathBuf },
    #[error("write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("tell KDE about a changed desktop entry")]
    Tell(#[source] io::Error),
    #[error("KDE still doesn't list its windows: {reason}")]
    Refused { reason: String },
}

pub(super) fn entry(program: &Path) -> Option<String> {
    let program = program
        .to_str()
        .filter(|program| !program.contains(['"', '\\', '$', '`', '%', '\n']))?;
    Some(format!(
        "[Desktop Entry]\nType=Application\nName=Artisan Computer Use\nExec=\"{program}\"\nNoDisplay=true\n\
         X-KDE-Wayland-Interfaces=org_kde_plasma_window_management,org_kde_kwin_keystate\n\
         X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n"
    ))
}

pub(super) fn read(path: &Path) -> Result<Option<String>, io::Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn write(path: &Path, text: &str) -> Result<(), io::Error> {
    let folder = path
        .parent()
        .expect("invariant: a file in the home folder has a parent");
    std::fs::create_dir_all(folder)?;
    let fresh = path.with_extension("artisan-new");
    std::fs::write(&fresh, text)?;
    std::fs::rename(fresh, path)
}

pub(super) fn data(home: &Path) -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| home.join(".local/share"), PathBuf::from)
}

fn keep(path: &Path, text: &str) -> Result<bool, KdeError> {
    let known = read(path).map_err(|source| KdeError::Read {
        path: path.to_owned(),
        source,
    })?;
    if known.as_deref() == Some(text) {
        return Ok(false);
    }
    write(path, text).map_err(|source| KdeError::Write {
        path: path.to_owned(),
        source,
    })?;
    Ok(true)
}

fn switch_on(path: &Path) -> Result<(), KdeError> {
    let known = read(path).map_err(|source| KdeError::Read {
        path: path.to_owned(),
        source,
    })?;
    match known {
        Some(_) => Ok(()),
        None => write(path, "on").map_err(|source| KdeError::Write {
            path: path.to_owned(),
            source,
        }),
    }
}

pub(super) fn allow() -> Result<(), KdeError> {
    let home = std::env::home_dir().ok_or(KdeError::Homeless)?;
    let program = std::env::current_exe().map_err(KdeError::Here)?;
    let text = entry(&program).ok_or_else(|| KdeError::Unnameable {
        path: program.clone(),
    })?;
    switch_on(&home.join(SWITCH))?;
    if keep(&data(&home).join(ENTRY), &text)? {
        Command::new("kbuildsycoca6")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(KdeError::Tell)?;
    }
    let until = Instant::now() + NOTICE;
    loop {
        match kwin_capture::list_windows() {
            Ok(_) => return Ok(()),
            Err(error) if Instant::now() >= until => {
                return Err(KdeError::Refused {
                    reason: format!("{error:#}"),
                });
            }
            Err(_) => std::thread::sleep(POLL),
        }
    }
}
