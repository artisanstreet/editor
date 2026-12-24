#[cfg(any(all(feature = "service", any(windows, target_os = "macos")), test))]
mod keeper;
#[cfg(all(feature = "service", target_os = "macos"))]
mod macos;
#[cfg(all(feature = "service", any(windows, target_os = "macos", test)))]
mod run;
#[cfg(all(feature = "service", any(target_os = "macos", all(unix, test))))]
#[cfg_attr(
    target_os = "macos",
    expect(
        unsafe_code,
        reason = "macOS names a process's program through proc_pidpath"
    )
)]
mod unix;
#[cfg(all(feature = "service", windows))]
#[expect(
    unsafe_code,
    reason = "Windows reports processes and signed-in accounts through Win32"
)]
mod windows;

use std::{ffi::OsString, path::PathBuf};

pub const KEEP_FORGE: &str = "keep-forge";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forge {
    pub program: PathBuf,
    pub data: PathBuf,
    pub log: PathBuf,
    pub process_record: PathBuf,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{KEEP_FORGE} needs Forge's program, data folder, log and process record")]
pub struct ParseForgeError;

impl Forge {
    #[must_use]
    pub fn arguments(&self) -> [OsString; 5] {
        [
            KEEP_FORGE.into(),
            self.program.clone().into(),
            self.data.clone().into(),
            self.log.clone().into(),
            self.process_record.clone().into(),
        ]
    }

    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, ParseForgeError> {
        let mut arguments = arguments.into_iter();
        let mut path = || arguments.next().map(PathBuf::from).ok_or(ParseForgeError);
        let forge = Self {
            program: path()?,
            data: path()?,
            log: path()?,
            process_record: path()?,
        };
        if arguments.next().is_some() {
            return Err(ParseForgeError);
        }
        Ok(forge)
    }
}

#[cfg(all(feature = "service", any(windows, target_os = "macos")))]
pub use run::{HostForgeError, host};

#[cfg(test)]
#[path = "../tests/startup/keeper.rs"]
mod tests;
