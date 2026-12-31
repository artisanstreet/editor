mod capture;
mod clipboard;
mod consent;
mod cursor;
mod desktop;
mod displays;
mod duplication;
mod glyph;
mod input;
mod observer;
mod picture;
mod pixels;
mod presence;
mod screenshot;
mod touch;
#[path = "h264.rs"]
mod video;
mod window;
mod worker;

use super::{Desktop, HelperContext, Parts, Source};
use artisan_api::desktop::shared::EntryFailure;
use capture::ScreenCapture;
use clipboard::DesktopClipboard;
use consent::DesktopConsent;
use input::DesktopInput;
use observer::DesktopObserver;
use std::future::ready;
use video::Encoder;
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

#[derive(Debug)]
pub struct Windows;

fn parts(context: &HelperContext) -> Result<Parts<Windows>, std::io::Error> {
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
    Ok(Parts {
        observer: DesktopObserver::open(context.session.clone())?,
        capture: ScreenCapture::open()?,
        input: DesktopInput::open()?,
        clipboard: DesktopClipboard::open()?,
        consent: DesktopConsent::open()?,
    })
}

impl Source for Windows {
    type Observer = DesktopObserver;
    type Capture = ScreenCapture;
    type Input = DesktopInput;
    type Clipboard = DesktopClipboard;
    type Consent = DesktopConsent;

    fn open(
        context: &HelperContext,
    ) -> impl Future<Output = Result<Parts<Self>, EntryFailure>> + Send {
        ready(parts(context).map_err(|error| {
            tracing::error!(%error, role = ?context.role, "open the desktop");
            EntryFailure::HelperFailed
        }))
    }
}

impl Desktop for Windows {
    type Video = Encoder;

    fn video() -> Encoder {
        Encoder::default()
    }
}
