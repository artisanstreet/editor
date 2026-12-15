use super::{Connection, IconError, IdentifyError, Presentation, computer, icon};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
#[error("read {path} to identify the browser")]
pub(crate) struct OwnerError {
    path: PathBuf,
    #[source]
    source: io::Error,
}

pub(super) async fn identify(connection: Connection) -> Result<Presentation, IdentifyError> {
    let native = tokio::task::spawn_blocking(move || lookup(connection))
        .await
        .map_err(IdentifyError::Task)?
        .map_err(IdentifyError::Owner)?;
    match native {
        Some(app) => Ok(app),
        None if Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists() => {
            super::windows::identify(connection).await
        }
        None => Err(IdentifyError::NotFound),
    }
}

fn inode(table: &str, address: &str, connection: Connection) -> Option<String> {
    let client = format!("{address}:{:04X}", connection.client);
    let server = format!("{address}:{:04X}", connection.server);
    table.lines().find_map(|line| {
        let mut columns = line.split_ascii_whitespace().skip(1);
        if columns.next()? != client || columns.next()? != server || columns.next()? != "01" {
            return None;
        }
        let number = columns.nth(5)?;
        (number != "0" && number.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| format!("socket:[{number}]"))
    })
}

fn socket(connection: Connection) -> Result<Option<String>, OwnerError> {
    for (path, address) in [
        ("/proc/net/tcp", "0100007F"),
        ("/proc/net/tcp6", "0000000000000000FFFF00000100007F"),
    ] {
        match fs::read_to_string(path) {
            Ok(table) => {
                if let Some(found) = inode(&table, address, connection) {
                    return Ok(Some(found));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(OwnerError {
                    path: path.into(),
                    source,
                });
            }
        }
    }
    Ok(None)
}

fn inaccessible(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
    )
}

fn owns(process: &Path, socket: &Path) -> Result<bool, OwnerError> {
    let path = process.join("fd");
    let descriptors = match fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(error) if inaccessible(&error) => return Ok(false),
        Err(source) => return Err(OwnerError { path, source }),
    };
    for entry in descriptors {
        let fd = entry
            .map_err(|source| OwnerError {
                path: path.clone(),
                source,
            })?
            .path();
        match fs::read_link(&fd) {
            Ok(target) if target == socket => return Ok(true),
            Ok(_) => {}
            Err(error) if inaccessible(&error) => {}
            Err(source) => return Err(OwnerError { path: fd, source }),
        }
    }
    Ok(false)
}

fn product(executable: &Path) -> Option<&'static str> {
    let file = executable.file_name()?.to_str()?;
    let parent = executable
        .parent()?
        .file_name()?
        .to_str()?
        .to_ascii_lowercase();
    match file {
        "helium" | "helium-browser" => Some("Helium"),
        "chrome" if parent.contains("helium") => Some("Helium"),
        "chrome" if parent == "chrome-linux64" || parent.contains("chromium") => Some("Chromium"),
        "chrome" | "google-chrome" | "google-chrome-stable" => Some("Google Chrome"),
        "chromium" | "chromium-browser" => Some("Chromium"),
        "brave" | "brave-browser" => Some("Brave"),
        "msedge" | "microsoft-edge" => Some("Microsoft Edge"),
        "vivaldi" | "vivaldi-bin" => Some("Vivaldi"),
        "opera" => Some("Opera"),
        _ => None,
    }
}

fn artwork(directory: &Path) -> Result<Option<artisan_api::BrowserIcon>, IconError> {
    for filename in [
        "product_logo_48.png",
        "product_logo_64.png",
        "product_logo_128.png",
        "product_logo_256.png",
        "product_logo_32.png",
    ] {
        let path = directory.join(filename);
        match super::read_icon(&path) {
            Ok(bytes) => return icon(&bytes).map(Some),
            Err(IconError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn lookup(connection: Connection) -> Result<Option<Presentation>, OwnerError> {
    let Some(socket) = socket(connection)? else {
        return Ok(None);
    };
    let proc = Path::new("/proc");
    let error = |source| OwnerError {
        path: proc.to_owned(),
        source,
    };
    for process in fs::read_dir(proc).map_err(error)? {
        let process = process.map_err(error)?;
        if !process
            .file_name()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit)
        {
            continue;
        }
        let path = process.path().join("exe");
        let executable = match fs::read_link(&path) {
            Ok(path) => path,
            Err(error) if inaccessible(&error) => continue,
            Err(source) => return Err(OwnerError { path, source }),
        };
        if let Some(product) = product(&executable)
            && owns(&process.path(), Path::new(&socket))?
        {
            let directory = executable
                .parent()
                .expect("invariant: the process image has a directory");
            return Ok(Some(Presentation::new(
                product,
                &computer(),
                artwork(directory),
            )));
        }
    }
    Err(OwnerError {
        path: proc.to_owned(),
        source: io::Error::new(io::ErrorKind::NotFound, "no browser owns this socket"),
    })
}

#[cfg(test)]
#[path = "../../tests/presentation/linux.rs"]
mod tests;
