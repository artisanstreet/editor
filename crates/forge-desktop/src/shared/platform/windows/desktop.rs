use artisan_api::desktop::shared::{CaptureFailure, InputFailure, Obstacle};
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, HANDLE},
        System::StationsAndDesktops::{
            CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW,
            HDESK, OpenInputDesktop, SetThreadDesktop, UOI_NAME,
        },
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    },
    core::Error as OsError,
};

const EVERYTHING: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0x000f_01ff);
const LONGEST_NAME: usize = 256;

#[derive(Debug, thiserror::Error)]
pub(super) enum DesktopError {
    #[error("open the desktop that receives input")]
    Open(#[source] OsError),
    #[error("read the name of the desktop that receives input")]
    Name(#[source] OsError),
    #[error("move to the desktop {name}")]
    Move {
        name: String,
        #[source]
        source: OsError,
    },
}

impl DesktopError {
    fn forbidden(&self) -> bool {
        let (Self::Open(source) | Self::Name(source) | Self::Move { source, .. }) = self;
        source.code() == E_ACCESSDENIED
    }

    pub(super) fn capture(&self) -> CaptureFailure {
        if self.forbidden() {
            CaptureFailure::Blocked(Obstacle::SystemForbids)
        } else {
            CaptureFailure::Failed
        }
    }

    pub(super) fn input(&self) -> InputFailure {
        if self.forbidden() {
            InputFailure::Blocked(Obstacle::SystemForbids)
        } else {
            InputFailure::Failed
        }
    }
}

pub(super) fn measure_in_pixels() {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

struct Desk(HDESK);

impl Drop for Desk {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseDesktop(self.0) } {
            tracing::debug!(%error, "close a desktop");
        }
    }
}

impl Desk {
    fn input() -> Result<Self, DesktopError> {
        unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, EVERYTHING) }
            .map(Self)
            .map_err(DesktopError::Open)
    }

    fn name(&self) -> Result<String, DesktopError> {
        let mut name = [0_u16; LONGEST_NAME];
        unsafe {
            GetUserObjectInformationW(
                HANDLE(self.0.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                u32::try_from(size_of_val(&name)).expect("invariant: a desktop name fits in u32"),
                None,
            )
        }
        .map_err(DesktopError::Name)?;
        Ok(text(&name))
    }
}

pub(super) fn text(words: &[u16]) -> String {
    let end = words
        .iter()
        .position(|word| *word == 0)
        .unwrap_or(words.len());
    String::from_utf16_lossy(&words[..end])
}

#[derive(Default)]
pub(super) struct Follower(Option<(String, Desk)>);

impl Follower {
    pub(super) fn follow(&mut self) -> Result<bool, DesktopError> {
        let desk = Desk::input()?;
        let name = desk.name()?;
        if self.0.as_ref().is_some_and(|(known, _)| *known == name) {
            return Ok(false);
        }
        unsafe { SetThreadDesktop(desk.0) }.map_err(|source| DesktopError::Move {
            name: name.clone(),
            source,
        })?;
        self.0 = Some((name, desk));
        Ok(true)
    }

    pub(super) fn name(&self) -> &str {
        self.0.as_ref().map_or("", |(name, _)| name)
    }
}

pub(super) fn input_name() -> Result<String, DesktopError> {
    Desk::input()?.name()
}
