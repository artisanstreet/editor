use rustix::ioctl::{Getter, ioctl};
use std::{fs::File, path::PathBuf};

const KDGKBMODE: rustix::ioctl::Opcode = 0x4b44;
const RAW: i32 = 0;
const OFF: i32 = 4;

#[derive(Debug, thiserror::Error)]
pub enum ConsoleError {
    #[error("read which console is on the screen")]
    Active(#[source] std::io::Error),
    #[error("open the console {path}")]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the keyboard mode of {path}")]
    Mode {
        path: PathBuf,
        #[source]
        source: rustix::io::Errno,
    },
}

pub(in crate::platform::linux) fn graphical() -> Result<bool, ConsoleError> {
    let name =
        std::fs::read_to_string("/sys/class/tty/tty0/active").map_err(ConsoleError::Active)?;
    let path = PathBuf::from("/dev").join(name.trim());
    let console = File::open(&path).map_err(|source| ConsoleError::Open {
        path: path.clone(),
        source,
    })?;
    let mode: i32 = unsafe { ioctl(&console, Getter::<KDGKBMODE, i32>::new()) }
        .map_err(|source| ConsoleError::Mode { path, source })?;
    Ok(mode == RAW || mode == OFF)
}
