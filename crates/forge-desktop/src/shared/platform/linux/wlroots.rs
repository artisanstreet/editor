use super::compositor::{
    ipc::Ipc,
    parts::{Board, Doorkeeper, Fingers, Hands, Watcher, open},
};
use crate::shared::platform::{HelperContext, Parts, Source};
use artisan_api::desktop::shared::EntryFailure;
use std::path::PathBuf;

#[derive(Debug)]
pub struct Wlroots;

impl Source for Wlroots {
    type Observer = Watcher;
    type Capture = Hands;
    type Input = Fingers;
    type Clipboard = Board;
    type Consent = Doorkeeper;

    async fn open(context: &HelperContext) -> Result<Parts<Self>, EntryFailure> {
        let ipc =
            std::env::var_os("SWAYSOCK").map_or(Ipc::Silent, |path| Ipc::Sway(PathBuf::from(path)));
        open(context, ipc).await
    }
}
