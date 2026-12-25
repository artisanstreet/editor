use ashpd::{AppID, register_host_app_with_connection, zbus::Connection};
use std::{
    io,
    path::{Path, PathBuf},
};

const ID: &str = "com.artisanstreet.forge";
const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=Artisan\nExec=true\nIcon=artisan-editor\nTerminal=false\nNoDisplay=true\n";

#[derive(Debug, thiserror::Error)]
pub(crate) enum NameError {
    #[error("find the folder for installed apps")]
    NoFolder,
    #[error("describe this app at {path}")]
    Describe {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("name this app {ID}")]
    Id(#[source] ashpd::Error),
    #[error("name this app to the portal")]
    Register(#[source] ashpd::Error),
}

fn describe(data: &Path) -> Result<(), NameError> {
    let folder = data.join("applications");
    let path = folder.join(format!("{ID}.desktop"));
    let write = || {
        match std::fs::read_to_string(&path) {
            Ok(entry) if entry == ENTRY => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        std::fs::create_dir_all(&folder)?;
        std::fs::write(&path, ENTRY)
    };
    write().map_err(|source| NameError::Describe {
        path: path.clone(),
        source,
    })
}

pub(crate) async fn introduce(connection: &Connection) -> Result<(), NameError> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or(NameError::NoFolder)?;
    describe(&data)?;
    let id = ID.parse::<AppID>().map_err(NameError::Id)?;
    register_host_app_with_connection(connection.clone(), id)
        .await
        .map_err(NameError::Register)
}
