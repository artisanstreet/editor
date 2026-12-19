use crate::{WritePayloadError, unpack};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

const MARK: [u8; 16] = *b"artisan-carried1";
const TRAILER: u64 = 32;

#[derive(Debug, thiserror::Error)]
pub enum ReadAttachedError {
    #[error("open {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the end of {}", path.display())]
    Trailer {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} names {ae} and {linux_ae} carried bytes but holds only {length}", path.display())]
    Truncated {
        path: PathBuf,
        ae: u64,
        linux_ae: u64,
        length: u64,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum WriteAttachedError {
    #[error("read the program carried in {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Write(#[from] WritePayloadError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedProgram {
    file: PathBuf,
    start: u64,
    length: u64,
}

impl AttachedProgram {
    pub fn write_program(&self, path: &Path) -> Result<(), WriteAttachedError> {
        let read = |source| WriteAttachedError::Read {
            path: self.file.clone(),
            source,
        };
        let mut file = File::open(&self.file).map_err(read)?;
        file.seek(SeekFrom::Start(self.start)).map_err(read)?;
        unpack(file.take(self.length), path)?;
        Ok(crate::make_runnable(path)?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub ae: AttachedProgram,
    pub linux_ae: Option<AttachedProgram>,
}

fn length_at(trailer: &[u8; 32], offset: usize) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&trailer[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

pub fn read(path: &Path) -> Result<Option<Attached>, ReadAttachedError> {
    let unreadable = |source| ReadAttachedError::Trailer {
        path: path.to_owned(),
        source,
    };
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ReadAttachedError::Open {
                path: path.to_owned(),
                source,
            });
        }
    };
    let length = file.metadata().map_err(unreadable)?.len();
    let Some(end) = length.checked_sub(TRAILER) else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(end)).map_err(unreadable)?;
    let mut trailer = [0; 32];
    file.read_exact(&mut trailer).map_err(unreadable)?;
    if trailer[16..] != MARK {
        return Ok(None);
    }
    let ae = length_at(&trailer, 0);
    let linux_ae = length_at(&trailer, 8);
    let start = ae
        .checked_add(linux_ae)
        .and_then(|carried| end.checked_sub(carried))
        .ok_or_else(|| ReadAttachedError::Truncated {
            path: path.to_owned(),
            ae,
            linux_ae,
            length,
        })?;
    let program = |start, length| AttachedProgram {
        file: path.to_owned(),
        start,
        length,
    };
    Ok(Some(Attached {
        ae: program(start, ae),
        linux_ae: (linux_ae > 0).then(|| program(start + ae, linux_ae)),
    }))
}

#[cfg(test)]
#[path = "../tests/payload/attached.rs"]
mod tests;
