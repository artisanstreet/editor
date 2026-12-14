use super::PreviewError;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
};
use windows::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
    },
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNOACTIVATE},
};
use windows_core::{Error, HSTRING, w};

fn name(root: &Path) -> HSTRING {
    let mut hash = DefaultHasher::new();
    root.hash(&mut hash);
    HSTRING::from(format!(r"Local\ArtisanFolders-{:016x}", hash.finish()))
}

pub(super) fn open(root: &Path) -> Result<(), PreviewError> {
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(root.as_os_str()),
            None,
            None,
            SW_SHOWNOACTIVATE,
        )
    };
    let code = result.0.addr();
    if code <= 32 {
        return Err(PreviewError::Open {
            path: root.to_owned(),
            code,
        });
    }
    Ok(())
}

#[derive(Debug)]
pub(super) enum Browser {
    Running,
    New(OwnedHandle),
}

pub(super) fn prepare(root: &Path) -> Result<Browser, PreviewError> {
    let name = name(root);
    let event = unsafe { CreateEventW(None, true, false, &name) }.map_err(|source| {
        PreviewError::CreateSignal {
            path: root.to_owned(),
            source,
        }
    })?;
    let running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let signal = unsafe { OwnedHandle::from_raw_handle(event.0) };
    if running {
        Ok(Browser::Running)
    } else {
        Ok(Browser::New(signal))
    }
}

pub(super) fn wait(root: &Path, signal: &OwnedHandle) -> Result<(), PreviewError> {
    open(root)?;
    match unsafe { WaitForSingleObject(HANDLE(signal.as_raw_handle()), INFINITE) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_FAILED => Err(PreviewError::WaitSignal {
            path: root.to_owned(),
            source: Error::from_thread(),
        }),
        status => unreachable!(
            "invariant: unexpected wait status {status:?} for {}",
            root.display()
        ),
    }
}

pub fn disconnect(root: &Path) -> Result<(), PreviewError> {
    let event =
        unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name(root)) }.map_err(|source| {
            PreviewError::FindSignal {
                path: root.to_owned(),
                source,
            }
        })?;
    let signal = unsafe { OwnedHandle::from_raw_handle(event.0) };
    unsafe { SetEvent(HANDLE(signal.as_raw_handle())) }.map_err(|source| PreviewError::Signal {
        path: root.to_owned(),
        source,
    })
}
