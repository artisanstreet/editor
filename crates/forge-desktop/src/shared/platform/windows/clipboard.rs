use super::{
    desktop,
    picture::{self, PictureError},
    worker::{Resident, Worker},
};
use crate::shared::{clipboard::ClipboardItem, platform::Clipboard};
use artisan_api::desktop::shared::{ClipboardFailure, ClipboardText, IMAGE_LIMIT, TEXT_LIMIT};
use std::{ptr::NonNull, time::Duration};
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DispatchMessageW, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
            WINDOW_EX_STYLE, WINDOW_STYLE,
        },
    },
    core::{Error as OsError, w},
};

const TEXT: u32 = 13;
const BITMAP: u32 = 8;
const BITMAP_WITH_ALPHA: u32 = 17;
const LARGEST_BITMAP: usize = 256 * 1024 * 1024;
const ATTEMPTS: u32 = 15;
const ATTEMPT: Duration = Duration::from_millis(20);
const PUMP: Duration = Duration::from_millis(100);
const DEFAULT_DESKTOP: &str = "Default";

#[derive(Debug, thiserror::Error)]
enum ClipboardError {
    #[error("the clipboard belongs to a desktop that is not shown")]
    Hidden,
    #[error("create the window that owns copied content")]
    Window(#[source] OsError),
    #[error("open the clipboard")]
    Open(#[source] OsError),
    #[error("read the clipboard")]
    Read(#[source] OsError),
    #[error("the clipboard has no text or picture")]
    Empty,
    #[error("the clipboard holds {bytes} bytes")]
    TooLarge { bytes: usize },
    #[error("use the picture on the clipboard")]
    Picture(#[from] PictureError),
    #[error("write to the clipboard")]
    Write(#[source] OsError),
}

impl ClipboardError {
    fn failure(&self) -> ClipboardFailure {
        match self {
            Self::Hidden => ClipboardFailure::Unavailable,
            Self::Empty => ClipboardFailure::Empty,
            Self::TooLarge { .. } => ClipboardFailure::TooLarge,
            Self::Open(error) if error.code() == E_ACCESSDENIED => ClipboardFailure::Denied,
            Self::Window(_) | Self::Open(_) | Self::Read(_) | Self::Picture(_) | Self::Write(_) => {
                ClipboardFailure::Failed
            }
        }
    }
}

struct Opened;

impl Opened {
    fn new(owner: HWND) -> Result<Self, ClipboardError> {
        let mut attempt = 1;
        loop {
            match unsafe { OpenClipboard(Some(owner)) } {
                Ok(()) => return Ok(Self),
                Err(error) if attempt == ATTEMPTS => return Err(ClipboardError::Open(error)),
                Err(_) => {
                    attempt += 1;
                    std::thread::sleep(ATTEMPT);
                }
            }
        }
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseClipboard() } {
            tracing::warn!(%error, "close the clipboard");
        }
    }
}

struct Locked {
    memory: HGLOBAL,
    bytes: NonNull<u8>,
}

impl Locked {
    fn new(memory: HGLOBAL) -> Result<Self, OsError> {
        let bytes = NonNull::new(unsafe { GlobalLock(memory) }.cast::<u8>())
            .ok_or_else(OsError::from_thread)?;
        Ok(Self { memory, bytes })
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        if let Err(error) = unsafe { GlobalUnlock(self.memory) }
            && error.code().is_err()
        {
            tracing::warn!(%error, "unlock clipboard memory");
        }
    }
}

fn available(format: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

fn copied(format: u32, limit: usize) -> Result<Vec<u8>, ClipboardError> {
    let data = unsafe { GetClipboardData(format) }.map_err(ClipboardError::Read)?;
    let memory = HGLOBAL(data.0);
    let bytes = unsafe { GlobalSize(memory) };
    if bytes > limit {
        return Err(ClipboardError::TooLarge { bytes });
    }
    let locked = Locked::new(memory).map_err(ClipboardError::Read)?;
    Ok(unsafe { std::slice::from_raw_parts(locked.bytes.as_ptr(), bytes) }.to_vec())
}

struct Allocation(HGLOBAL);

impl Drop for Allocation {
    fn drop(&mut self) {
        if let Err(error) = unsafe { GlobalFree(Some(self.0)) } {
            tracing::warn!(%error, "free clipboard memory");
        }
    }
}

fn put(format: u32, bytes: &[u8]) -> Result<(), ClipboardError> {
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
        .map(Allocation)
        .map_err(ClipboardError::Write)?;
    {
        let locked = Locked::new(memory.0).map_err(ClipboardError::Write)?;
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked.bytes.as_ptr(), bytes.len());
        }
    }
    unsafe { SetClipboardData(format, Some(HANDLE(memory.0.0))) }.map_err(ClipboardError::Write)?;
    let _windows_owns_it = std::mem::ManuallyDrop::new(memory);
    Ok(())
}

fn text(bytes: &[u8]) -> Result<ClipboardItem, ClipboardError> {
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u16::from_le_bytes(*word))
        .take_while(|word| *word != 0)
        .collect();
    let text = String::from_utf16_lossy(&words).replace("\r\n", "\n");
    if text.is_empty() {
        return Err(ClipboardError::Empty);
    }
    let bytes = text.len();
    match ClipboardText::try_from(text) {
        Ok(text) => Ok(ClipboardItem::Text(text)),
        Err(error) => {
            tracing::debug!(%error, "refuse clipboard text");
            Err(ClipboardError::TooLarge { bytes })
        }
    }
}

fn words(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

struct Board {
    owner: Option<HWND>,
    png: u32,
}

impl Resident for Board {
    fn rest(&self) -> Option<Duration> {
        self.owner.map(|_| PUMP)
    }

    fn tick(&mut self) {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&raw const message) };
        }
    }
}

impl Board {
    fn new() -> Self {
        Self {
            owner: None,
            png: unsafe { RegisterClipboardFormatW(w!("PNG")) },
        }
    }

    fn open(&mut self) -> Result<Opened, ClipboardError> {
        match desktop::input_name() {
            Ok(name) if name == DEFAULT_DESKTOP => {}
            Ok(_) | Err(_) => return Err(ClipboardError::Hidden),
        }
        let owner = match self.owner {
            Some(owner) => owner,
            None => unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    None,
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .map_err(ClipboardError::Window)?,
        };
        self.owner = Some(owner);
        Opened::new(owner)
    }

    fn read(&mut self) -> Result<ClipboardItem, ClipboardError> {
        let opened = self.open()?;
        if available(TEXT) {
            let copied = copied(TEXT, (TEXT_LIMIT + 2) * 2)?;
            drop(opened);
            return text(&copied);
        }
        let png = if available(self.png) {
            let copied = copied(self.png, IMAGE_LIMIT)?;
            drop(opened);
            picture::check(&copied)?;
            copied
        } else if let Some(format) = [BITMAP_WITH_ALPHA, BITMAP]
            .into_iter()
            .find(|format| available(*format))
        {
            let copied = copied(format, LARGEST_BITMAP)?;
            drop(opened);
            picture::from_bitmap(&copied)?
        } else {
            return Err(ClipboardError::Empty);
        };
        if png.len() > IMAGE_LIMIT {
            return Err(ClipboardError::TooLarge { bytes: png.len() });
        }
        Ok(ClipboardItem::Png(png))
    }

    fn write(&mut self, item: &ClipboardItem) -> Result<(), ClipboardError> {
        let prepared = match item {
            ClipboardItem::Text(text) => vec![(TEXT, words(text.as_str()))],
            ClipboardItem::Png(png) => vec![
                (self.png, png.clone()),
                (BITMAP_WITH_ALPHA, picture::to_bitmap(png)?),
            ],
        };
        let _opened = self.open()?;
        unsafe { EmptyClipboard() }.map_err(ClipboardError::Write)?;
        prepared
            .iter()
            .try_for_each(|(format, bytes)| put(*format, bytes))
    }
}

fn failed(error: &ClipboardError) -> ClipboardFailure {
    tracing::debug!(error = %diagnostics::chain(error), "use the clipboard");
    error.failure()
}

#[derive(Debug)]
pub struct DesktopClipboard(Worker<Board>);

impl DesktopClipboard {
    pub(super) fn open() -> Result<Self, std::io::Error> {
        Worker::start("desktop-clipboard", Board::new).map(Self)
    }
}

impl Clipboard for DesktopClipboard {
    async fn read(&mut self) -> Result<ClipboardItem, ClipboardFailure> {
        self.0
            .ask(Board::read)
            .await
            .map_err(|error| failed(&error))
    }

    async fn write(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        self.0
            .ask(move |board| board.write(&item))
            .await
            .map_err(|error| failed(&error))
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/clipboard.rs"]
mod tests;
