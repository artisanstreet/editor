#[cfg(any(target_vendor = "apple", target_os = "linux"))]
use rustix::io::Errno;
use std::fs::File;
use std::io;
use std::path::Path;

#[derive(Debug)]
pub(super) enum Cloning {
    #[cfg_attr(
        not(any(target_vendor = "apple", target_os = "linux")),
        expect(dead_code, reason = "no safe call clones a file on this system")
    )]
    Shared,
    Refused(io::Error),
}

pub(super) type CloneFile = fn(&File, &Path) -> io::Result<Cloning>;

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
const REFUSALS: [Errno; 7] = [
    Errno::NOTSUP,
    Errno::OPNOTSUPP,
    Errno::NOSYS,
    Errno::NOTTY,
    Errno::XDEV,
    Errno::INVAL,
    Errno::AGAIN,
];

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
pub(super) fn outcome(cloned: rustix::io::Result<()>) -> io::Result<Cloning> {
    match cloned {
        Ok(()) => Ok(Cloning::Shared),
        Err(refused) if REFUSALS.contains(&refused) => Ok(Cloning::Refused(refused.into())),
        Err(error) => Err(error.into()),
    }
}

#[cfg(target_vendor = "apple")]
pub(super) fn clone_file(source: &File, target: &Path) -> io::Result<Cloning> {
    use rustix::fs::{CWD, CloneFlags, fclonefileat};
    outcome(fclonefileat(source, CWD, target, CloneFlags::empty()))
}

#[cfg(target_os = "linux")]
pub(super) fn clone_file(source: &File, target: &Path) -> io::Result<Cloning> {
    let created = super::still::create(target)?;
    let cloned = rustix::fs::ioctl_ficlone(&created, source);
    drop(created);
    let outcome = outcome(cloned)?;
    if matches!(outcome, Cloning::Refused(_)) {
        std::fs::remove_file(target)?;
    }
    Ok(outcome)
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as the systems where cloning can fail"
)]
pub(super) fn clone_file(_source: &File, _target: &Path) -> io::Result<Cloning> {
    Ok(Cloning::Refused(io::Error::from(
        io::ErrorKind::Unsupported,
    )))
}
