use artisan_api::EngineId;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum OverlayError {
    #[error("{} keeps no configuration folder, so it can't pool accounts", engine.display_name())]
    Unpooled { engine: EngineId },
    #[error("list the shared {} configuration {}", engine.display_name(), path.display())]
    Shared {
        engine: EngineId,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("create the account configuration folder {}", path.display())]
    Folder {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("link {} to the shared {}", link.display(), target.display())]
    Link {
        link: PathBuf,
        target: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub(crate) const fn private_entries(engine: EngineId) -> &'static [&'static str] {
    match engine {
        EngineId::Claude => &[".credentials.json", ".claude.json"],
        EngineId::Codex => &["auth.json"],
        EngineId::OpenCode | EngineId::Antigravity => &[],
    }
}

pub(crate) fn config_dir(engine: EngineId, home: &Path) -> PathBuf {
    let (directory, _) = crate::engines::host_spec(engine).config.unwrap_or_else(|| {
        unreachable!("invariant: pooled engine {engine} has a configuration folder")
    });
    home.join(directory)
}

fn is_private(engine: EngineId, name: &str) -> bool {
    private_entries(engine)
        .iter()
        .any(|private| name == *private || name.starts_with(&format!("{private}.tmp")))
}

pub(crate) fn sync(engine: EngineId, primary: &Path, account: &Path) -> Result<(), OverlayError> {
    if !super::pools(engine) {
        return Err(OverlayError::Unpooled { engine });
    }
    let shared = config_dir(engine, primary);
    let own = config_dir(engine, account);
    for folder in [&shared, &own] {
        std::fs::create_dir_all(folder).map_err(|source| OverlayError::Folder {
            path: folder.clone(),
            source,
        })?;
    }
    let entries = std::fs::read_dir(&shared).map_err(|source| OverlayError::Shared {
        engine,
        path: shared.clone(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| OverlayError::Shared {
            engine,
            path: shared.clone(),
            source,
        })?;
        let name = entry.file_name();
        if is_private(engine, &name.to_string_lossy()) {
            continue;
        }
        let link = own.join(&name);
        if std::fs::symlink_metadata(&link).is_ok() {
            continue;
        }
        let target = entry.path();
        let kind = entry.file_type().map_err(|source| OverlayError::Shared {
            engine,
            path: target.clone(),
            source,
        })?;
        let shared = if kind.is_dir() {
            Shared::Directory
        } else {
            Shared::File
        };
        link_to(&target, &link, shared).map_err(|source| OverlayError::Link {
            link,
            target,
            source,
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shared {
    Directory,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Substitute {
    Junction,
    HardLink,
}

const PRIVILEGE_NOT_HELD: i32 = 1314;

pub(crate) fn substitute(shared: Shared, refused: &io::Error) -> Option<Substitute> {
    let not_permitted = refused.kind() == io::ErrorKind::PermissionDenied
        || refused.raw_os_error() == Some(PRIVILEGE_NOT_HELD);
    not_permitted.then_some(match shared {
        Shared::Directory => Substitute::Junction,
        Shared::File => Substitute::HardLink,
    })
}

pub(crate) fn link_with(
    target: &Path,
    link: &Path,
    shared: Shared,
    symlink: impl FnOnce(&Path, &Path, Shared) -> io::Result<()>,
    junction: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let Err(refused) = symlink(target, link, shared) else {
        return Ok(());
    };
    match substitute(shared, &refused) {
        Some(Substitute::Junction) => junction(target, link),
        Some(Substitute::HardLink) => std::fs::hard_link(target, link),
        None => Err(refused),
    }
}

fn link_to(target: &Path, link: &Path, shared: Shared) -> io::Result<()> {
    link_with(target, link, shared, symlink, junction)
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path, _shared: Shared) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink(target: &Path, link: &Path, shared: Shared) -> io::Result<()> {
    match shared {
        Shared::Directory => std::os::windows::fs::symlink_dir(target, link),
        Shared::File => std::os::windows::fs::symlink_file(target, link),
    }
}

#[cfg(not(any(unix, windows)))]
fn symlink(_target: &Path, _link: &Path, _shared: Shared) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
fn junction(target: &Path, link: &Path) -> io::Result<()> {
    let made = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()?;
    if made.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&made.stderr).trim().to_owned(),
        ))
    }
}

#[cfg(not(windows))]
fn junction(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
#[path = "../../tests/pool/overlay.rs"]
mod tests;
