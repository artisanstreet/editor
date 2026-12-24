mod capture;
mod cards;
mod clipboard;
mod engine;
mod input;
mod monitors;
mod person;
mod pointer;

pub(super) use engine::open;
pub(super) use input::{LayoutError, NOTCH_PIXELS, group, keymap};

use super::compositor::{
    ipc::Ipc,
    parts::{Board, Doorkeeper, Fingers, Hands, Watcher, attach},
};
use crate::shared::platform::{HelperContext, Parts, Source};
use artisan_api::desktop::shared::EntryFailure;

#[derive(Debug)]
pub struct X11;

impl Source for X11 {
    type Observer = Watcher;
    type Capture = Hands;
    type Input = Fingers;
    type Clipboard = Board;
    type Consent = Doorkeeper;

    async fn open(context: &HelperContext) -> Result<Parts<Self>, EntryFailure> {
        match open().await {
            Ok(engine) => Ok(attach(context, engine, Ipc::Silent)),
            Err(error) => {
                tracing::error!(error = %diagnostics::chain(&error), "open the X11 display");
                Err(EntryFailure::HelperFailed)
            }
        }
    }
}
