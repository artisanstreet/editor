#[cfg(any(windows, test))]
const HIGH_INTEGRITY: u32 = 0x3000;
#[cfg(any(windows, test))]
const PERSONS_DESKTOP: &str = "Default";

#[derive(Debug, thiserror::Error)]
pub enum Unfit {
    #[cfg(any(unix, test))]
    #[error("agents may not use the desktop as root (user {user}, acting as {acting})")]
    Root { user: u32, acting: u32 },
    #[cfg(any(windows, test))]
    #[error(
        "agents may not use the desktop as SYSTEM or an administrator (integrity {integrity:#x})"
    )]
    Elevated { integrity: u32 },
    #[cfg(any(windows, test))]
    #[error("agents may only use a signed-in person's desktop, and this is {desktop:?}")]
    AnotherDesktop { desktop: String },
    #[cfg(windows)]
    #[error("read this process's rights")]
    Rights(#[source] windows::core::Error),
    #[cfg(windows)]
    #[error("read which desktop this process is on")]
    Desktop(#[source] windows::core::Error),
}

#[cfg(any(unix, test))]
fn judge_user(user: u32, acting: u32) -> Result<(), Unfit> {
    if user == 0 || acting == 0 {
        Err(Unfit::Root { user, acting })
    } else {
        Ok(())
    }
}

#[cfg(any(windows, test))]
fn judge_token(integrity: u32, desktop: &str) -> Result<(), Unfit> {
    if integrity >= HIGH_INTEGRITY {
        Err(Unfit::Elevated { integrity })
    } else if desktop.eq_ignore_ascii_case(PERSONS_DESKTOP) {
        Ok(())
    } else {
        Err(Unfit::AnotherDesktop {
            desktop: desktop.to_owned(),
        })
    }
}

#[cfg(unix)]
pub fn check() -> Result<(), Unfit> {
    judge_user(
        rustix::process::getuid().as_raw(),
        rustix::process::geteuid().as_raw(),
    )
}

#[cfg(windows)]
pub fn check() -> Result<(), Unfit> {
    let integrity = rights::integrity().map_err(Unfit::Rights)?;
    let desktop = rights::desktop().map_err(Unfit::Desktop)?;
    judge_token(integrity, &desktop)
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Windows only tells a process its rights through its C interface"
)]
mod rights {
    use windows::{
        Win32::{
            Foundation::{CloseHandle, HANDLE},
            Security::{
                GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
                TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
            },
            System::{
                StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_NAME},
                Threading::{GetCurrentProcess, GetCurrentThreadId, OpenProcessToken},
            },
        },
        core::Result,
    };

    const ROOM: usize = 32;

    pub(super) fn integrity() -> Result<u32> {
        let mut token = HANDLE::default();
        let mut label = [0_u64; ROOM];
        let mut used = 0;
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token)?;
            let read = GetTokenInformation(
                token,
                TokenIntegrityLevel,
                Some(label.as_mut_ptr().cast()),
                u32::try_from(size_of_val(&label)).expect("invariant: a label fits in u32"),
                &raw mut used,
            );
            CloseHandle(token)?;
            read?;
            let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let last = u32::from(*GetSidSubAuthorityCount(sid))
                .checked_sub(1)
                .expect("invariant: an integrity label names a level");
            Ok(*GetSidSubAuthority(sid, last))
        }
    }

    pub(super) fn desktop() -> Result<String> {
        let mut name = [0_u16; 256];
        let mut used = 0;
        unsafe {
            let desktop = GetThreadDesktop(GetCurrentThreadId())?;
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                u32::try_from(size_of_val(&name)).expect("invariant: a name fits in u32"),
                Some(&raw mut used),
            )?;
        }
        let end = name
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(name.len());
        Ok(String::from_utf16_lossy(&name[..end]))
    }
}

#[cfg(test)]
#[path = "../tests/standing.rs"]
mod tests;
