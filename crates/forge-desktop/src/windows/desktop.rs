use windows::{
    Win32::{
        Foundation::HANDLE,
        System::{
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetThreadDesktop,
                GetUserObjectInformationW, HDESK, OpenInputDesktop, UOI_NAME,
            },
            Threading::GetCurrentThreadId,
        },
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    },
    core::Error as OsError,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("open the current input desktop")]
    Open(#[source] OsError),
    #[error("get the local desktop for thread {id}")]
    Thread {
        id: u32,
        #[source]
        source: OsError,
    },
    #[error("read the Windows desktop name")]
    Name(#[source] OsError),
    #[error("the user is no longer on the shared desktop")]
    Switched,
    #[error("use physical display pixels")]
    Scaling(#[source] OsError),
}

pub(super) fn scale() -> Result<(), Error> {
    let prior = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if prior.0.is_null() {
        return Err(Error::Scaling(OsError::from_thread()));
    }
    Ok(())
}

struct Desktop(HDESK);

impl Drop for Desktop {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseDesktop(self.0) } {
            tracing::warn!(%error, "close the Windows input desktop");
        }
    }
}

fn name(desk: HDESK) -> Result<[u16; 256], Error> {
    let mut name = [0u16; 256];
    let length = u32::try_from(size_of_val(&name)).expect("invariant: a desktop name fits a DWORD");
    unsafe {
        GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            length,
            None,
        )
    }
    .map_err(Error::Name)?;
    Ok(name)
}

pub(super) fn active() -> Result<(), Error> {
    let input = Desktop(
        unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS::default(), false, DESKTOP_READOBJECTS) }
            .map_err(Error::Open)?,
    );
    let id = unsafe { GetCurrentThreadId() };
    let current = unsafe { GetThreadDesktop(id) }.map_err(|source| Error::Thread { id, source })?;
    if name(input.0)? != name(current)? {
        return Err(Error::Switched);
    }
    Ok(())
}
