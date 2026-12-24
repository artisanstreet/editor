mod capture;
mod clipboard;
mod consent;
mod cursor;
mod held;
mod input;
mod modes;
mod observer;
mod permissions;
mod scene;
mod screens;
mod setup;
mod sharing;
mod surface;
mod video;

pub use modes::run;

use super::{Desktop, HelperContext, Parts, Source};
use artisan_api::desktop::shared::EntryFailure;
use screens::Screens;
use std::sync::{Arc, atomic::AtomicBool};

#[derive(Debug)]
pub struct Macos;

#[derive(Debug)]
pub(super) struct Shared {
    screens: Screens,
    ignored: AtomicBool,
}

impl Source for Macos {
    type Observer = observer::MacObserver;
    type Capture = capture::MacCapture;
    type Input = input::MacInput;
    type Clipboard = clipboard::MacClipboard;
    type Consent = consent::MacConsent;

    fn open(
        context: &HelperContext,
    ) -> impl Future<Output = Result<Parts<Self>, EntryFailure>> + Send {
        std::future::ready(open(context))
    }
}

fn open(context: &HelperContext) -> Result<Parts<Macos>, EntryFailure> {
    let shared = Arc::new(Shared {
        screens: Screens::default(),
        ignored: AtomicBool::new(false),
    });
    shared.screens.refresh();
    Ok(Parts {
        observer: observer::MacObserver::open(Arc::clone(&shared), context.session.clone())?,
        capture: capture::MacCapture::open(Arc::clone(&shared)),
        input: input::MacInput::open(shared, context.session.clone())?,
        clipboard: clipboard::MacClipboard::open(context.session.clone()),
        consent: consent::MacConsent::open(context.session.clone())?,
    })
}

impl Desktop for Macos {
    type Video = video::MacVideo;

    fn video() -> video::MacVideo {
        video::MacVideo::default()
    }
}
