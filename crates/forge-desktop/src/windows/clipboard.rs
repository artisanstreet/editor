use artisan_api::desktop::ClipboardError;
use std::{
    ptr::{self, NonNull},
    slice,
};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, GetLastError, HANDLE, HGLOBAL, HWND, SetLastError},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        },
    },
    core::Error as OsError,
};

const UNICODE_TEXT: u32 = 13;
const LIMIT: usize = 65_536;

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("open the Windows clipboard")]
    Open(#[source] OsError),
    #[error("the clipboard has no text")]
    Empty(#[source] OsError),
    #[error("read Windows clipboard data")]
    Read(#[source] OsError),
    #[error("lock the clipboard buffer")]
    Lock(#[source] OsError),
    #[error("clipboard data lacks a terminator")]
    Unterminated,
    #[error("the clipboard exceeds {LIMIT} bytes of text")]
    TooLarge,
    #[error("decode Windows clipboard text")]
    Text(#[source] std::string::FromUtf16Error),
    #[error("allocate a Windows clipboard buffer")]
    Allocate(#[source] OsError),
    #[error("replace Windows clipboard data")]
    EmptyClipboard(#[source] OsError),
    #[error("submit Windows clipboard data")]
    Write(#[source] OsError),
}

impl Error {
    pub(super) const fn failure(&self) -> ClipboardError {
        match self {
            Self::Empty(_) => ClipboardError::Empty,
            Self::TooLarge => ClipboardError::TooLarge,
            Self::Open(_)
            | Self::Read(_)
            | Self::Lock(_)
            | Self::Unterminated
            | Self::Text(_)
            | Self::Allocate(_)
            | Self::EmptyClipboard(_)
            | Self::Write(_) => ClipboardError::Unavailable,
        }
    }
}

struct Open;

impl Open {
    fn new(window: HWND) -> Result<Self, Error> {
        unsafe { OpenClipboard(Some(window)) }.map_err(Error::Open)?;
        Ok(Self)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseClipboard() } {
            tracing::warn!(%error, "close the Windows clipboard");
        }
    }
}

struct Locked {
    memory: HGLOBAL,
    words: NonNull<u16>,
}

impl Locked {
    fn new(memory: HGLOBAL) -> Result<Self, Error> {
        let raw = unsafe { GlobalLock(memory) }.cast::<u16>();
        let words = NonNull::new(raw).ok_or_else(|| Error::Lock(OsError::from_thread()))?;
        Ok(Self { memory, words })
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        unsafe { SetLastError(ERROR_SUCCESS) };
        if let Err(error) = unsafe { GlobalUnlock(self.memory) }
            && unsafe { GetLastError() } != ERROR_SUCCESS
        {
            tracing::warn!(%error, "unlock the Windows clipboard buffer");
        }
    }
}

struct Allocation(Option<HGLOBAL>);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalFree(memory: HGLOBAL) -> HGLOBAL;
}

impl Drop for Allocation {
    fn drop(&mut self) {
        if let Some(memory) = self.0
            && !unsafe { GlobalFree(memory) }.0.is_null()
        {
            let error = OsError::from_thread();
            tracing::warn!(%error, "free the Windows clipboard buffer");
        }
    }
}

fn decode(words: &[u16]) -> Result<String, Error> {
    let end = words
        .iter()
        .position(|word| *word == 0)
        .ok_or(if words.len() > LIMIT {
            Error::TooLarge
        } else {
            Error::Unterminated
        })?;
    let text = String::from_utf16(&words[..end]).map_err(Error::Text)?;
    if text.len() > LIMIT {
        return Err(Error::TooLarge);
    }
    Ok(text)
}

pub(super) fn read(window: HWND) -> Result<String, Error> {
    let _open = Open::new(window)?;
    unsafe { IsClipboardFormatAvailable(UNICODE_TEXT) }.map_err(Error::Empty)?;
    let data = unsafe { GetClipboardData(UNICODE_TEXT) }.map_err(Error::Read)?;
    let memory = HGLOBAL(data.0);
    let count = unsafe { GlobalSize(memory) } / size_of::<u16>();
    let locked = Locked::new(memory)?;
    let words = unsafe { slice::from_raw_parts(locked.words.as_ptr(), count.min(LIMIT + 1)) };
    decode(words)
}

pub(super) fn write(window: HWND, text: &str) -> Result<(), Error> {
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(data.as_slice())) }
        .map_err(Error::Allocate)?;
    let mut buffer = Allocation(Some(memory));
    {
        let locked = Locked::new(memory)?;
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), locked.words.as_ptr(), data.len()) };
    }
    let _open = Open::new(window)?;
    unsafe { EmptyClipboard() }.map_err(Error::EmptyClipboard)?;
    unsafe { SetClipboardData(UNICODE_TEXT, Some(HANDLE(memory.0))) }.map_err(Error::Write)?;
    buffer.0 = None;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/windows/clipboard.rs"]
mod tests;
