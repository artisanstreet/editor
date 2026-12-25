use super::compositor::{
    ipc::Ipc,
    parts::{Board, Doorkeeper, Fingers, Hands, Watcher, open},
};
use crate::shared::platform::{HelperContext, Parts, Source};
use artisan_api::desktop::shared::EntryFailure;
use std::path::PathBuf;

#[derive(Debug)]
pub struct Hyprland;

fn socket() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    Some(
        PathBuf::from(runtime)
            .join("hypr")
            .join(instance)
            .join(".socket.sock"),
    )
}

impl Source for Hyprland {
    type Observer = Watcher;
    type Capture = Hands;
    type Input = Fingers;
    type Clipboard = Board;
    type Consent = Doorkeeper;

    async fn open(context: &HelperContext) -> Result<Parts<Self>, EntryFailure> {
        open(context, socket().map_or(Ipc::Silent, Ipc::Hyprland)).await
    }
}
