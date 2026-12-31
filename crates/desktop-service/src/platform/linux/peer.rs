mod process;

use super::{helper_program, login};
use crate::{
    broker::admission::{AdmissionError, Admissions, Application, Digest, digest},
    ipc::{Account, Program},
    platform::Peer,
};
use process::Running;
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::MetadataExt as _,
    path::Path,
    sync::{Mutex, PoisonError},
};
use tokio::net::UnixStream;

#[derive(Debug, thiserror::Error)]
pub(super) enum IdentifyError {
    #[error("ask the kernel who opened a desktop connection")]
    Credentials(#[source] std::io::Error),
    #[error("the kernel did not say which process opened a desktop connection for user {user}")]
    Process { user: u32 },
    #[error("the program of process {process} cannot be read")]
    Hidden { process: u32 },
    #[error("read the program of process {process}")]
    Read {
        process: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("the program of process {process} is larger than {MOST_BYTES} bytes")]
    TooLarge { process: u32 },
}

const MOST_BYTES: u64 = 2 << 30;
const MOST_FINGERPRINTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Inode {
    device: u64,
    number: u64,
    size: u64,
    changed: (i64, i64),
}

#[derive(Debug, Default)]
pub(super) struct Fingerprints(BTreeMap<Inode, Digest>);

impl Fingerprints {
    fn of(&mut self, file: &File) -> Result<Digest, std::io::Error> {
        let about = file.metadata()?;
        let inode = Inode {
            device: about.dev(),
            number: about.ino(),
            size: about.size(),
            changed: (about.ctime(), about.ctime_nsec()),
        };
        if let Some(known) = self.0.get(&inode) {
            return Ok(*known);
        }
        let hash = digest(file)?;
        if self.0.len() >= MOST_FINGERPRINTS {
            self.0.clear();
        }
        self.0.insert(inode, hash);
        Ok(hash)
    }
}

#[derive(Debug)]
pub(super) enum Admission {
    KnownForge {
        admissions: Box<Admissions>,
        fingerprints: Mutex<Fingerprints>,
    },
    AnyoneWithATicket,
}

pub(super) fn classify(user: u32, program: Option<&Path>, helper: &Path) -> Program {
    if program == Some(helper) {
        Program::Helper
    } else if user == 0 {
        Program::Administrator
    } else {
        Program::Forge
    }
}

fn recognize(
    admissions: &Admissions,
    fingerprints: &Mutex<Fingerprints>,
    process: u32,
    running: &Running,
) -> Result<Program, IdentifyError> {
    let failed = |source| IdentifyError::Read { process, source };
    let size = running.executable.metadata().map_err(failed)?.len();
    if size > MOST_BYTES {
        return Err(IdentifyError::TooLarge { process });
    }
    let hash = fingerprints
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .of(&running.executable)
        .map_err(failed)?;
    let folder = running.program.parent().unwrap_or_else(|| Path::new("/"));
    let admitted: Result<_, AdmissionError> = admissions.admit(Application::Forge, &hash, folder);
    Ok(match admitted {
        Ok(ground) => {
            tracing::debug!(process, ?ground, "recognize Forge");
            Program::Forge
        }
        Err(error) => {
            tracing::warn!(process, program = ?running.program, error = %diagnostics::chain(&error), "a program is not a Forge this computer trusts");
            Program::UnrecognizedForge
        }
    })
}

pub(super) fn identify(stream: &UnixStream, admission: &Admission) -> Result<Peer, IdentifyError> {
    let credentials = stream.peer_cred().map_err(IdentifyError::Credentials)?;
    let user = credentials.uid();
    let process = credentials
        .pid()
        .and_then(|process| u32::try_from(process).ok())
        .ok_or(IdentifyError::Process { user })?;
    let running = match Running::behind(stream, process) {
        Ok(running) => Some(running),
        Err(error) => {
            tracing::debug!(process, user, error = %diagnostics::chain(&error), "the program behind a desktop connection is private");
            None
        }
    };
    let program = running.as_ref().map(|running| running.program.clone());
    let claimed = classify(user, program.as_deref(), &helper_program());
    let kind = match (claimed, admission) {
        (
            Program::Forge,
            Admission::KnownForge {
                admissions,
                fingerprints,
            },
        ) => {
            let running = running.ok_or(IdentifyError::Hidden { process })?;
            recognize(admissions, fingerprints, process, &running)?
        }
        (kind, Admission::KnownForge { .. } | Admission::AnyoneWithATicket) => kind,
    };
    tracing::info!(
        process,
        user,
        ?kind,
        ?program,
        "identify a desktop connection"
    );
    Ok(Peer {
        process,
        account: Account::new(user.to_string()),
        session: login::session_of(process),
        program: kind,
    })
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/peer.rs"]
mod tests;
