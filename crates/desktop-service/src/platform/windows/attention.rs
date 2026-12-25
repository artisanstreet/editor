use super::{
    launcher::{Child, LaunchError, number},
    places,
    token::{Token, TokenError},
};
use crate::{ipc::ScreenSession, platform::Attention};
use serde::{Deserialize, Serialize};
use std::{io::ErrorKind, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        Security::Authentication::Identity::SendSAS,
        System::{
            Registry::{
                HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
                REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
                RegDeleteValueW, RegQueryValueExW, RegSetValueExW,
            },
            RemoteDesktop::WTSGetActiveConsoleSessionId,
        },
    },
    core::{Error as OsError, PCWSTR, w},
};

pub(super) const ARGUMENT: &str = "send-attention";
const POLICIES: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");
const GENERATION: PCWSTR = w!("SoftwareSASGeneration");
const SERVICES: u32 = 1;
const WAIT: u32 = 5_000;

#[derive(Debug, thiserror::Error)]
pub enum SendAttentionError {
    #[error("open the policy that allows secure attention")]
    Policy(#[source] OsError),
    #[error("read the policy that allows secure attention")]
    Read(#[source] OsError),
    #[error("the policy that allows secure attention has an unknown type {kind}")]
    Kind { kind: u32 },
    #[error("change the policy that allows secure attention")]
    Change(#[source] OsError),
    #[error("keep the previous secure attention policy at {path}")]
    Keep {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("understand the previous secure attention policy at {path}")]
    Kept {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("start the secure attention sender")]
    Launch(#[from] LaunchError),
    #[error("prepare the secure attention sender")]
    Account(#[from] TokenError),
    #[error("the secure attention sender in session {session} did not end")]
    Unending { session: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Generation {
    Unset,
    Set(u32),
}

impl Generation {
    const fn allows_services(self) -> bool {
        matches!(self, Self::Set(value) if value & SERVICES != 0)
    }

    const fn with_services(self) -> Self {
        match self {
            Self::Unset => Self::Set(SERVICES),
            Self::Set(value) => Self::Set(value | SERVICES),
        }
    }
}

struct Policy(HKEY);

impl Drop for Policy {
    fn drop(&mut self) {
        let closed = unsafe { RegCloseKey(self.0) };
        if closed != ERROR_SUCCESS {
            tracing::warn!(code = closed.0, "close the secure attention policy");
        }
    }
}

impl Policy {
    fn open() -> Result<Self, SendAttentionError> {
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                POLICIES,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                None,
                &raw mut key,
                None,
            )
        }
        .ok()
        .map_err(SendAttentionError::Policy)?;
        Ok(Self(key))
    }

    fn read(&self) -> Result<Generation, SendAttentionError> {
        let mut kind = REG_VALUE_TYPE::default();
        let mut value = [0_u8; 4];
        let mut length = 4;
        let read = unsafe {
            RegQueryValueExW(
                self.0,
                GENERATION,
                None,
                Some(&raw mut kind),
                Some(value.as_mut_ptr()),
                Some(&raw mut length),
            )
        };
        if read == ERROR_FILE_NOT_FOUND {
            return Ok(Generation::Unset);
        }
        read.ok().map_err(SendAttentionError::Read)?;
        if kind != REG_DWORD {
            return Err(SendAttentionError::Kind { kind: kind.0 });
        }
        Ok(Generation::Set(u32::from_le_bytes(value)))
    }

    fn write(&self, generation: Generation) -> Result<(), SendAttentionError> {
        match generation {
            Generation::Unset => {
                let deleted = unsafe { RegDeleteValueW(self.0, GENERATION) };
                if deleted == ERROR_FILE_NOT_FOUND {
                    return Ok(());
                }
                deleted
            }
            Generation::Set(value) => unsafe {
                RegSetValueExW(
                    self.0,
                    GENERATION,
                    None,
                    REG_DWORD,
                    Some(&value.to_le_bytes()),
                )
            },
        }
        .ok()
        .map_err(SendAttentionError::Change)
    }
}

pub(super) fn restore() -> Result<(), SendAttentionError> {
    let path = places::attention_policy();
    let kept = match std::fs::read(&path) {
        Ok(kept) => kept,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(SendAttentionError::Keep { path, source }),
    };
    let previous: Generation =
        serde_json::from_slice(&kept).map_err(|source| SendAttentionError::Kept {
            path: path.clone(),
            source,
        })?;
    Policy::open()?.write(previous)?;
    std::fs::remove_file(&path).map_err(|source| SendAttentionError::Keep { path, source })
}

fn allowed<T>(
    send: impl FnOnce() -> Result<T, SendAttentionError>,
) -> Result<T, SendAttentionError> {
    restore()?;
    let policy = Policy::open()?;
    let previous = policy.read()?;
    if previous.allows_services() {
        return send();
    }
    let path = places::attention_policy();
    let kept = serde_json::to_vec(&previous).expect("invariant: a policy value is plain JSON");
    std::fs::write(&path, kept).map_err(|source| SendAttentionError::Keep { path, source })?;
    let outcome = policy.write(previous.with_services()).and_then(|()| send());
    restore()?;
    outcome
}

pub(super) fn send_here() {
    unsafe { SendSAS(false) };
}

#[derive(Debug)]
pub struct SasAttention;

impl Attention for SasAttention {
    type Error = SendAttentionError;

    fn send(&mut self, session: &ScreenSession) -> Result<(), SendAttentionError> {
        let session = number(&session.id)?;
        allowed(|| {
            if unsafe { WTSGetActiveConsoleSessionId() } == session {
                send_here();
                return Ok(());
            }
            let token = Token::current()?.in_session(session)?;
            let sender = Child::start(&places::service(), Some(ARGUMENT), &token, session)?;
            if sender.ended(WAIT) {
                Ok(())
            } else {
                Err(SendAttentionError::Unending { session })
            }
        })
    }
}
