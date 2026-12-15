use artisan_folders::Dialog;
use std::io;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "AppKit invokes the boundary delegate while the folder panel is open"
)]
mod macos;
#[cfg(windows)]
#[expect(
    unsafe_code,
    trivial_casts,
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "The Windows folder dialog and generated COM callbacks use the shell ABI"
)]
mod windows;

#[cfg(target_os = "linux")]
use self::linux as platform;
#[cfg(target_os = "macos")]
use self::macos as platform;
#[cfg(windows)]
use self::windows as platform;

#[derive(Debug, thiserror::Error)]
pub enum DialogError {
    #[error("decode folder dialog configuration")]
    Input(#[source] serde_json::Error),
    #[error("write folder selection")]
    Output(#[source] serde_json::Error),
    #[error("show the project folder dialog")]
    Platform(#[from] platform::PanelError),
}

pub(super) fn open() -> Option<Result<(), DialogError>> {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(Dialog::SWITCH)) {
        return None;
    }
    Some(show())
}

fn show() -> Result<(), DialogError> {
    let dialog = serde::Deserialize::deserialize(&mut serde_json::Deserializer::from_reader(
        io::stdin().lock(),
    ))
    .map_err(DialogError::Input)?;
    let selected = platform::choose(&dialog)?;
    #[cfg(windows)]
    if matches!(dialog, Dialog::Remote { .. }) {
        return serde_json::to_writer(
            io::stdout().lock(),
            &artisan_folders::DialogEvent::Finish(selected),
        )
        .map_err(DialogError::Output);
    }
    serde_json::to_writer(io::stdout().lock(), &selected).map_err(DialogError::Output)
}
