mod compose;
mod eye;
mod fingers;
mod keymap;
mod notice;
mod places;
#[expect(
    unsafe_code,
    reason = "picture memory is mapped, and tiled memory is read through the graphics driver"
)]
mod render;
mod screen;
mod side;

use crate::shared::platform::{HelperContext, Parts, Source};
use artisan_api::desktop::shared::EntryFailure;
use desktop_service::{
    ipc::{DeviceAccess, Endpoint},
    platform::linux::device::{Channel, ChannelError},
};
use std::path::Path;

#[derive(Debug)]
pub struct Drm;

fn failed(error: &ChannelError) -> EntryFailure {
    tracing::error!(error = %diagnostics::chain(error), "open the device channel");
    EntryFailure::HelperFailed
}

impl Source for Drm {
    type Observer = eye::Eye;
    type Capture = screen::Camera;
    type Input = fingers::Fingers;
    type Clipboard = side::Board;
    type Consent = side::Doorkeeper;

    async fn open(context: &HelperContext) -> Result<Parts<Self>, EntryFailure> {
        let DeviceAccess::Channel(Endpoint::Socket(path)) = &context.devices else {
            tracing::error!(devices = ?context.devices, "the desktop service did not offer its devices");
            return Err(EntryFailure::HelperFailed);
        };
        let connect = |path: &Path| Channel::connect(path).map_err(|error| failed(&error));
        let (watching, capturing, acting) = (connect(path)?, connect(path)?, connect(path)?);
        let side = side::Side::open(context).await;
        let aim = fingers::Aim::default();
        let eye = eye::Eye::open(context, watching, side.layout(), aim.clone());
        let scenery = eye.scenery();
        Ok(Parts {
            observer: eye,
            capture: screen::Camera::new(capturing, scenery.clone()),
            input: fingers::Fingers::new(acting, scenery, aim, side.kind()),
            clipboard: side.board(),
            consent: side.doorkeeper(),
        })
    }
}
