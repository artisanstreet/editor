use super::access::{Sid, sid_text};
use crate::ipc::Account;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_TOKEN, HANDLE},
        Security::{
            CreateRestrictedToken, DuplicateTokenEx, GetTokenInformation, LUA_TOKEN,
            SID_AND_ATTRIBUTES, SecurityImpersonation, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
            TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION,
            TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER,
            TokenElevation, TokenIntegrityLevel, TokenPrimary, TokenSessionId, TokenUser,
        },
        System::{
            RemoteDesktop::WTSQueryUserToken,
            SystemServices::SE_GROUP_INTEGRITY,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::Error as OsError,
};

const MEDIUM_INTEGRITY: &str = "S-1-16-8192";

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("open the account token of a process")]
    Open(#[source] OsError),
    #[error("open the token of the person signed in to session {session}")]
    Session {
        session: u32,
        #[source]
        source: OsError,
    },
    #[error("read an account token")]
    Read(#[source] OsError),
    #[error("copy an account token")]
    Copy(#[source] OsError),
    #[error("take administrator rights away from an account token")]
    Limit(#[source] OsError),
    #[error("an account token kept its administrator rights")]
    StillElevated,
    #[error("move an account token to session {session}")]
    Move {
        session: u32,
        #[source]
        source: OsError,
    },
}

#[derive(Debug)]
pub(super) struct Token(OwnedHandle);

fn owned(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

impl Token {
    pub(super) fn current() -> Result<Self, TokenError> {
        Self::of(
            unsafe { GetCurrentProcess() },
            TOKEN_QUERY | TOKEN_DUPLICATE,
        )
    }

    pub(super) fn of_process(process: &OwnedHandle) -> Result<Self, TokenError> {
        Self::of(HANDLE(process.as_raw_handle()), TOKEN_QUERY)
    }

    fn of(
        process: HANDLE,
        access: windows::Win32::Security::TOKEN_ACCESS_MASK,
    ) -> Result<Self, TokenError> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(process, access, &raw mut token) }.map_err(TokenError::Open)?;
        Ok(Self(owned(token)))
    }

    pub(super) fn of_session(session: u32) -> Result<Option<Self>, TokenError> {
        let mut token = HANDLE::default();
        match unsafe { WTSQueryUserToken(session, &raw mut token) } {
            Ok(()) => Ok(Some(Self(owned(token)))),
            Err(error) if error.code() == ERROR_NO_TOKEN.to_hresult() => Ok(None),
            Err(source) => Err(TokenError::Session { session, source }),
        }
    }

    pub(super) fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    fn information(&self, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>, TokenError> {
        let mut length = 0;
        if let Err(error) =
            unsafe { GetTokenInformation(self.raw(), class, None, 0, &raw mut length) }
            && error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult()
        {
            return Err(TokenError::Read(error));
        }
        let mut buffer = vec![0_u64; (length as usize).div_ceil(size_of::<u64>())];
        unsafe {
            GetTokenInformation(
                self.raw(),
                class,
                Some(buffer.as_mut_ptr().cast()),
                length,
                &raw mut length,
            )
        }
        .map_err(TokenError::Read)?;
        Ok(buffer)
    }

    fn number(&self, class: TOKEN_INFORMATION_CLASS) -> Result<u32, TokenError> {
        let mut value = 0_u32;
        let mut length = 4;
        unsafe {
            GetTokenInformation(
                self.raw(),
                class,
                Some((&raw mut value).cast()),
                length,
                &raw mut length,
            )
        }
        .map_err(TokenError::Read)?;
        Ok(value)
    }

    pub(super) fn account(&self) -> Result<Account, TokenError> {
        let buffer = self.information(TokenUser)?;
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        sid_text(user.User.Sid)
            .map(Account::new)
            .map_err(TokenError::Read)
    }

    pub(super) fn session(&self) -> Result<u32, TokenError> {
        self.number(TokenSessionId)
    }

    pub(super) fn elevated(&self) -> Result<bool, TokenError> {
        const {
            assert!(
                size_of::<TOKEN_ELEVATION>() == 4,
                "invariant: Windows reports elevation as one number"
            );
        }
        Ok(self.number(TokenElevation)? != 0)
    }

    pub(super) fn primary(&self) -> Result<Self, TokenError> {
        let mut copy = HANDLE::default();
        unsafe {
            DuplicateTokenEx(
                self.raw(),
                TOKEN_QUERY
                    | TOKEN_DUPLICATE
                    | TOKEN_ASSIGN_PRIMARY
                    | TOKEN_ADJUST_DEFAULT
                    | TOKEN_ADJUST_SESSIONID,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &raw mut copy,
            )
        }
        .map_err(TokenError::Copy)?;
        Ok(Self(owned(copy)))
    }

    pub(super) fn unelevated(&self) -> Result<Self, TokenError> {
        if !self.elevated()? {
            return self.primary();
        }
        let mut limited = HANDLE::default();
        unsafe { CreateRestrictedToken(self.raw(), LUA_TOKEN, None, None, None, &raw mut limited) }
            .map_err(TokenError::Limit)?;
        let limited = Self(owned(limited)).primary()?;
        let medium = Sid::parse(MEDIUM_INTEGRITY).map_err(TokenError::Limit)?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: medium.raw(),
                Attributes: SE_GROUP_INTEGRITY.cast_unsigned(),
            },
        };
        unsafe {
            SetTokenInformation(
                limited.raw(),
                TokenIntegrityLevel,
                (&raw const label).cast(),
                u32::try_from(size_of_val(&label)).expect("invariant: a label fits in u32"),
            )
        }
        .map_err(TokenError::Limit)?;
        if limited.elevated()? {
            return Err(TokenError::StillElevated);
        }
        Ok(limited)
    }

    pub(super) fn in_session(&self, session: u32) -> Result<Self, TokenError> {
        let copy = self.primary()?;
        unsafe { SetTokenInformation(copy.raw(), TokenSessionId, (&raw const session).cast(), 4) }
            .map_err(|source| TokenError::Move { session, source })?;
        Ok(copy)
    }
}
