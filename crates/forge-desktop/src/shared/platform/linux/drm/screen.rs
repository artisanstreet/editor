use super::{
    eye::Scenery,
    places::{Placed, turned},
    render::{RenderError, Renderer},
};
use crate::{
    frame::{CaptureError, Size, Surface},
    shared::platform::{Capture, Image},
};
use artisan_api::desktop::shared::{CaptureFailure, DisplayId, Extent, Obstacle};
use desktop_service::platform::linux::device::{Channel, ChannelError, DeviceRefusal};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

const SHORTEST: Duration = Duration::from_millis(14);
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[derive(Debug, thiserror::Error)]
enum ScreenError {
    #[error("ask for a picture")]
    Channel(#[from] ChannelError),
    #[error("read a picture")]
    Render(#[from] RenderError),
    #[error("frame a picture")]
    Frame(#[from] CaptureError),
}

#[derive(Debug)]
struct Kept {
    placed: Placed,
    image: Image,
    taken: Instant,
}

#[derive(Debug)]
struct Darkroom {
    channel: Channel,
    renderer: Renderer,
    kept: BTreeMap<DisplayId, Kept>,
}

impl Darkroom {
    fn take(&mut self, placed: Placed) -> Result<Image, ScreenError> {
        if let Some(kept) = self.kept.get(&placed.id)
            && kept.placed == placed
            && kept.taken.elapsed() < SHORTEST
        {
            return Ok(kept.image.clone());
        }
        let taken = Instant::now();
        let pictured = self.channel.frame(placed.connector.clone())?;
        let extent = Extent {
            width: pictured.value.area.width,
            height: pictured.value.area.height,
        };
        let pixels = self
            .renderer
            .draw(&pictured.value.layers, &pictured.memory, extent, BLACK)?;
        let (pixels, whole) = turned(pixels, extent, placed.turn);
        if let Some(kept) = self.kept.get_mut(&placed.id)
            && kept.image.0.size().dimensions() == (whole.width, whole.height)
            && kept.image.0.bytes() == pixels
        {
            kept.taken = taken;
            kept.placed = placed;
            return Ok(kept.image.clone());
        }
        let size = Size::new(whole.width, whole.height)?;
        let image = Image(Arc::new(Surface::new(size, pixels)?));
        self.kept.insert(
            placed.id,
            Kept {
                placed,
                image: image.clone(),
                taken,
            },
        );
        Ok(image)
    }
}

#[derive(Debug)]
pub struct Camera {
    darkroom: Arc<Mutex<Darkroom>>,
    scenery: Scenery,
}

impl Camera {
    pub(super) fn new(channel: Channel, scenery: Scenery) -> Self {
        Self {
            darkroom: Arc::new(Mutex::new(Darkroom {
                channel,
                renderer: Renderer::default(),
                kept: BTreeMap::new(),
            })),
            scenery,
        }
    }
}

fn failure(error: &ScreenError, display: DisplayId) -> CaptureFailure {
    if let ScreenError::Channel(ChannelError::Refused(refusal)) = error {
        match refusal {
            DeviceRefusal::AnotherSession => {
                return CaptureFailure::Blocked(Obstacle::AnotherAccount);
            }
            DeviceRefusal::Asleep => return CaptureFailure::Blocked(Obstacle::DisplayAsleep),
            DeviceRefusal::Gone => return CaptureFailure::DisplayGone { display },
            DeviceRefusal::NotOffered | DeviceRefusal::Unreadable | DeviceRefusal::Failed => {}
        }
    }
    tracing::warn!(error = %diagnostics::chain(error), "capture the screen");
    CaptureFailure::Failed
}

impl Capture for Camera {
    async fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        let placed = self
            .scenery
            .borrow()
            .find(display)
            .cloned()
            .ok_or(CaptureFailure::DisplayGone { display })?;
        let darkroom = Arc::clone(&self.darkroom);
        tokio::task::spawn_blocking(move || {
            darkroom
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(placed)
        })
        .await
        .expect("invariant: capturing the screen does not panic")
        .map_err(|error| failure(&error, display))
    }
}
