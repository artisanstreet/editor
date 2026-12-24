#[cfg(any(target_os = "macos", test))]
mod daemon;
#[cfg(any(windows, test))]
mod scheduled;

#[cfg(target_os = "linux")]
#[path = "startup/linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "startup/macos.rs"]
mod system;
#[cfg(windows)]
#[path = "startup/windows.rs"]
mod system;

#[cfg(any(windows, target_os = "macos", test))]
use serde::{Deserialize, Serialize};
#[cfg(any(windows, target_os = "macos", test))]
use std::path::PathBuf;

pub(super) use system::{
    DescribeError, StartupError, closed_place, describe, pause, register, registered,
    registered_alone, unregister,
};

#[cfg(any(windows, target_os = "macos", test))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Keep {
    pub user: String,
    pub home: PathBuf,
    pub search_path: Option<String>,
    pub forge: PathBuf,
    pub data: PathBuf,
    pub log: PathBuf,
    pub process_record: PathBuf,
}

#[cfg(any(windows, target_os = "macos", test))]
impl Keep {
    fn arguments(&self) -> Vec<String> {
        desktop_service::startup::Forge {
            program: self.forge.clone(),
            data: self.data.clone(),
            log: self.log.clone(),
            process_record: self.process_record.clone(),
        }
        .arguments()
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn keep(
    user: String,
    home: PathBuf,
    search_path: Option<String>,
) -> Result<Keep, crate::paths::LocateError> {
    use crate::paths;
    use artisan_paths::App;
    Ok(Keep {
        user,
        home,
        search_path,
        forge: paths::binary(App::Forge)?,
        data: paths::data(App::Forge)?,
        log: crate::service::log_file()?,
        process_record: crate::service::pid_file()?,
    })
}

#[cfg(test)]
#[path = "../../tests/desktop/startup.rs"]
mod tests;
