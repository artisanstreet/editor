use std::{path::PathBuf, sync::Mutex};

const FOLDER: &str = "Library/Logs/Artisan Remote Desktop";
const LIMIT: diagnostics::Limit = diagnostics::Limit {
    bytes: 4 * 1024 * 1024,
    archives: 2,
};

#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error("find the home folder for the desktop log")]
    Home,
    #[error("open the desktop log")]
    Open(#[from] diagnostics::OpenLogError),
    #[error("start the desktop log")]
    Subscribe(#[from] diagnostics::SubscribeError),
}

pub(super) fn shared_folder() -> PathBuf {
    PathBuf::from("/").join(FOLDER)
}

pub fn keep_log(name: &str) -> Result<(), LogError> {
    let folder = if unsafe { libc::geteuid() } == 0 {
        shared_folder()
    } else {
        std::env::home_dir().ok_or(LogError::Home)?.join(FOLDER)
    };
    let file = diagnostics::log_file::open(&folder.join(format!("{name}.log")), LIMIT)?;
    diagnostics::subscribe("info", Mutex::new(file))?;
    Ok(())
}
