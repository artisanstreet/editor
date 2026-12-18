use super::{Browser, desktop_entry, pick};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

struct Folders {
    config: Vec<PathBuf>,
    data: Vec<PathBuf>,
}

fn listed(variable: &str, fallback: &str) -> Vec<PathBuf> {
    let value = std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.into());
    std::env::split_paths(&value)
        .filter(|path| path.is_absolute())
        .collect()
}

fn own(
    folder: Result<PathBuf, artisan_paths::EnvPathError>,
    purpose: &'static str,
) -> Option<PathBuf> {
    match folder {
        Ok(folder) => Some(folder),
        Err(error) => {
            tracing::warn!(error = %diagnostics::chain(&error), purpose, "skipped a folder while looking for browsers");
            None
        }
    }
}

impl Folders {
    fn of_this_user() -> Self {
        Self {
            config: own(artisan_paths::xdg_config(), "configuration")
                .into_iter()
                .chain(listed("XDG_CONFIG_DIRS", "/etc/xdg"))
                .collect(),
            data: own(artisan_paths::xdg_data(), "applications")
                .into_iter()
                .chain(listed("XDG_DATA_DIRS", "/usr/local/share:/usr/share"))
                .map(|folder| folder.join("applications"))
                .collect(),
        }
    }
}

fn read(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "skipped an application file it could not read");
            None
        }
    }
}

fn entries(folder: &Path) -> Vec<PathBuf> {
    let listing = match std::fs::read_dir(folder) {
        Ok(listing) => listing,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(path = %folder.display(), %error, "skipped an applications folder it could not list");
            return Vec::new();
        }
    };
    let mut found: Vec<PathBuf> = listing
        .flat_map(|entry| {
            match entry.and_then(|entry| Ok((entry.file_type()?, entry.path()))) {
                Ok((kind, path)) if kind.is_dir() => entries(&path),
                Ok((_, path)) if path.extension().is_some_and(|name| name == "desktop") => {
                    vec![path]
                }
                Ok(_) => Vec::new(),
                Err(error) => {
                    tracing::warn!(path = %folder.display(), %error, "skipped an application it could not list");
                    Vec::new()
                }
            }
        })
        .collect();
    found.sort();
    found
}

fn identifier(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .expect("invariant: an application is listed under its own folder")
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

fn installed(folders: &Folders) -> Vec<Browser> {
    let mut seen = HashSet::new();
    folders
        .data
        .iter()
        .flat_map(|folder| {
            entries(folder)
                .into_iter()
                .map(|path| (identifier(folder, &path), path))
        })
        .filter(|(id, _)| seen.insert(id.clone()))
        .filter_map(|(id, path)| desktop_entry::browser(&id, &read(&path)?))
        .collect()
}

fn default_handler(folders: &Folders, installed: &[Browser]) -> Option<String> {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let names: Vec<String> = desktops
        .split(':')
        .filter(|desktop| !desktop.is_empty())
        .map(|desktop| format!("{}-mimeapps.list", desktop.to_ascii_lowercase()))
        .chain(std::iter::once("mimeapps.list".to_owned()))
        .collect();
    folders
        .config
        .iter()
        .chain(&folders.data)
        .flat_map(|folder| names.iter().map(|name| folder.join(name)))
        .filter_map(|path| read(&path))
        .flat_map(|text| desktop_entry::default_handlers(&text))
        .find(|id| {
            installed
                .iter()
                .any(|browser| browser.https_handler.as_deref() == Some(id))
        })
}

pub(crate) fn resolve(preferred: Option<&str>) -> Option<Browser> {
    let folders = Folders::of_this_user();
    let installed = installed(&folders);
    let default = default_handler(&folders, &installed);
    pick(installed, preferred, default.as_deref())
}
