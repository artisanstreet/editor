use super::identity::{Caller, IdentityError, code_hash};
use crate::broker::admission::{Digest, digest};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read as _},
    os::unix::{ffi::OsStrExt as _, fs::OpenOptionsExt as _},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

const CODE_HASH: libc::c_uint = 5;
const MOST_BYTES: u64 = 2 << 30;
const MOST_KNOWN: usize = 64;

pub(super) type CodeHash = [u8; 20];

unsafe extern "C" {
    fn csops_audittoken(
        process: libc::pid_t,
        operation: libc::c_uint,
        answer: *mut libc::c_void,
        size: usize,
        token: *const [u32; 8],
    ) -> libc::c_int;
    fn proc_pidpath_audittoken(
        token: *const [u32; 8],
        path: *mut libc::c_void,
        size: u32,
    ) -> libc::c_int;
}

#[derive(Debug, thiserror::Error)]
pub enum RunningError {
    #[error("ask the kernel which code process {process} runs")]
    Code {
        process: u32,
        #[source]
        source: io::Error,
    },
    #[error("ask the kernel where the program of process {process} is")]
    Path {
        process: u32,
        #[source]
        source: io::Error,
    },
    #[error("{step} {path}")]
    File {
        step: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read the signature of the program that process {process} runs")]
    Signature {
        process: u32,
        #[source]
        source: Box<IdentityError>,
    },
    #[error("{path} is not an ordinary file of at most {MOST_BYTES} bytes")]
    Unusual { path: PathBuf },
    #[error("{path} changed since process {process} started from it")]
    Replaced { process: u32, path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Running {
    pub(super) digest: Digest,
    pub(super) folder: PathBuf,
}

struct Copied(PathBuf);

impl Drop for Copied {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(path = %self.0.display(), %error, "remove the copy of a checked program");
        }
    }
}

fn private_folder() -> Result<Copied, RunningError> {
    let mut template = b"/tmp/artisan-desktop.XXXXXXXX\0".to_vec();
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    let path = PathBuf::from(OsStr::from_bytes(&template[..template.len() - 1]));
    if made.is_null() {
        Err(RunningError::File {
            step: "create",
            path,
            source: io::Error::last_os_error(),
        })
    } else {
        Ok(Copied(path))
    }
}

fn code_of(caller: Caller) -> Result<CodeHash, RunningError> {
    let mut hash: CodeHash = [0; 20];
    let process = caller.process();
    let asked = unsafe {
        csops_audittoken(
            process.cast_signed(),
            CODE_HASH,
            hash.as_mut_ptr().cast(),
            hash.len(),
            caller.token(),
        )
    };
    if asked == 0 {
        Ok(hash)
    } else {
        Err(RunningError::Code {
            process,
            source: io::Error::last_os_error(),
        })
    }
}

fn path_of(caller: Caller) -> Result<PathBuf, RunningError> {
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE.cast_unsigned() as usize];
    let size = u32::try_from(path.len()).expect("invariant: a path buffer fits in u32");
    let length = unsafe { proc_pidpath_audittoken(caller.token(), path.as_mut_ptr().cast(), size) };
    match usize::try_from(length) {
        Ok(length) if length > 0 => Ok(PathBuf::from(OsStr::from_bytes(&path[..length]))),
        Ok(_) | Err(_) => Err(RunningError::Path {
            process: caller.process(),
            source: io::Error::last_os_error(),
        }),
    }
}

fn copy(program: &Path, copy: &Path) -> Result<File, RunningError> {
    let failed = |step, path: &Path| {
        let path = path.to_owned();
        move |source| RunningError::File { step, path, source }
    };
    let original = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(program)
        .map_err(failed("open", program))?;
    let about = original.metadata().map_err(failed("inspect", program))?;
    let unusual = || RunningError::Unusual {
        path: program.to_owned(),
    };
    if !about.is_file() || about.len() > MOST_BYTES {
        return Err(unusual());
    }
    let mut copied = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(copy)
        .map_err(failed("create", copy))?;
    let length = io::copy(&mut original.take(MOST_BYTES + 1), &mut copied)
        .map_err(failed("copy", program))?;
    if length > MOST_BYTES {
        return Err(unusual());
    }
    Ok(copied)
}

fn digest_of(caller: Caller, path: &Path, code: &CodeHash) -> Result<Digest, RunningError> {
    let process = caller.process();
    let folder = private_folder()?;
    let place = folder.0.join("program");
    let file = copy(path, &place)?;
    let copied = code_hash(&place).map_err(|source| RunningError::Signature {
        process,
        source: Box::new(source),
    })?;
    if copied != *code {
        return Err(RunningError::Replaced {
            process,
            path: path.to_owned(),
        });
    }
    digest(&file).map_err(|source| RunningError::File {
        step: "read",
        path: place,
        source,
    })
}

impl Running {
    pub(super) fn of(caller: Caller) -> Result<Self, RunningError> {
        static KNOWN: Mutex<BTreeMap<CodeHash, Digest>> = Mutex::new(BTreeMap::new());
        let code = code_of(caller)?;
        let path = path_of(caller)?;
        let known = KNOWN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&code)
            .copied();
        let digest = if let Some(digest) = known {
            digest
        } else {
            let digest = digest_of(caller, &path, &code)?;
            let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
            if known.len() >= MOST_KNOWN {
                known.clear();
            }
            known.insert(code, digest);
            digest
        };
        let folder = path
            .parent()
            .expect("invariant: a running program has a folder")
            .to_owned();
        Ok(Self { digest, folder })
    }
}
