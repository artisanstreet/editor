use super::{
    fingers::Aim,
    places::{Places, turned, upright},
    render::Renderer,
};
use crate::shared::platform::{
    HelperContext, Observer, Pointer, Shape, Sight,
    linux::compositor::{layout::Layout, parts::scene, pixels::straight, wire::capture::portray},
};
use artisan_api::desktop::shared::{At, CaptureFailure, Control, Extent, Hotspot, Obstacle, Stage};
use desktop_service::{
    ipc::ScreenSession,
    platform::linux::device::{
        Channel, ChannelError, Cursor, DeviceRefusal, Light, Pictured, Seen,
    },
};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

const QUICK: Duration = Duration::from_millis(16);
const CALM: Duration = Duration::from_millis(50);
const LIVELY: Duration = Duration::from_secs(2);
const WAKE: Duration = Duration::from_secs(3);
const REPEAT: Duration = Duration::from_secs(1);
const MOST_SHAPES: usize = 64;

pub(super) type Scenery = watch::Receiver<Places>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lighting {
    Dark,
    Asleep,
    Lit,
    Hidden(Obstacle),
}

#[derive(Debug)]
struct Glance {
    lighting: Lighting,
    pointer: Pointer,
    touches: Option<u64>,
}

#[derive(Debug)]
struct Watcher {
    channel: Channel,
    arranged: watch::Receiver<Layout>,
    aim: Aim,
    places: watch::Sender<Places>,
    hotspots: BTreeMap<u64, Hotspot>,
    shape: Option<(Vec<u8>, Hotspot, Option<Arc<Shape>>)>,
    woken: Option<Instant>,
}

fn fingerprint(pixels: &[u8]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(pixels, &mut hasher);
    std::hash::Hasher::finish(&hasher)
}

pub(super) fn guess(aimed: (i32, i32), corner: (i32, i32), extent: Extent) -> Option<Hotspot> {
    let inside = |aimed: i32, corner: i32, length: u32| {
        u32::try_from(aimed - corner)
            .ok()
            .filter(|offset| *offset < length)
    };
    Some(Hotspot {
        x: inside(aimed.0, corner.0, extent.width)?,
        y: inside(aimed.1, corner.1, extent.height)?,
    })
}

impl Watcher {
    fn portrait(
        &mut self,
        pixels: Vec<u8>,
        extent: Extent,
        hotspot: Hotspot,
    ) -> Option<Arc<Shape>> {
        if let Some((known, spot, shape)) = &self.shape
            && *known == pixels
            && *spot == hotspot
        {
            return shape.clone();
        }
        let rgba: Vec<u8> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|[blue, green, red, alpha]| straight([*red, *green, *blue, *alpha]))
            .collect();
        let corner = (hotspot.x.cast_signed(), hotspot.y.cast_signed());
        let shape = portray(extent, corner, &rgba).map(Arc::new);
        self.shape = Some((pixels, hotspot, shape.clone()));
        shape
    }

    fn pointer(&mut self, cursor: &Cursor, memory: &[std::os::fd::OwnedFd]) -> Pointer {
        let Some(placed) = self.places.borrow().on(&cursor.connector).cloned() else {
            return Pointer::Hidden;
        };
        let target = cursor.layer.target;
        let extent = Extent {
            width: target.width,
            height: target.height,
        };
        if extent.width == 0 || extent.height == 0 || extent.width > 512 || extent.height > 512 {
            return Pointer::Hidden;
        }
        let mut layer = cursor.layer.clone();
        layer.target.x = 0;
        layer.target.y = 0;
        let pixels = match Renderer::small(&layer, memory, extent) {
            Ok(pixels) => pixels,
            Err(error) => {
                tracing::debug!(error = %diagnostics::chain(&error), "read the pointer");
                return Pointer::Hidden;
            }
        };
        let first = upright(placed.turn, placed.mode, (target.x, target.y));
        let last = upright(
            placed.turn,
            placed.mode,
            (
                target.x + target.width.cast_signed() - 1,
                target.y + target.height.cast_signed() - 1,
            ),
        );
        let corner = (first.0.min(last.0), first.1.min(last.1));
        let known = cursor.hotspot.map(|spot| {
            let spot = (spot.x.cast_signed(), spot.y.cast_signed());
            upright(placed.turn, extent, spot)
        });
        let (pixels, extent) = turned(pixels, extent, placed.turn);
        let hotspot = match known {
            Some((x, y)) => Hotspot {
                x: x.max(0).unsigned_abs(),
                y: y.max(0).unsigned_abs(),
            },
            None => self.learned(&pixels, &placed.connector.0, corner, extent),
        };
        let pixels_size = placed.turn.upright(placed.mode);
        let limit =
            |value: i32, length: u32| value.max(0).unsigned_abs().min(length.saturating_sub(1));
        self.portrait(pixels, extent, hotspot)
            .map_or(Pointer::Hidden, |shape| Pointer::Shown {
                at: At {
                    display: placed.id,
                    x: limit(corner.0 + hotspot.x.cast_signed(), pixels_size.width),
                    y: limit(corner.1 + hotspot.y.cast_signed(), pixels_size.height),
                },
                shape,
            })
    }

    fn learned(
        &mut self,
        pixels: &[u8],
        connector: &str,
        corner: (i32, i32),
        extent: Extent,
    ) -> Hotspot {
        let shape = fingerprint(pixels);
        if let Some(spot) = self
            .aim
            .settled(connector)
            .and_then(|aimed| guess(aimed, corner, extent))
        {
            if self.hotspots.len() >= MOST_SHAPES {
                self.hotspots.clear();
            }
            self.hotspots.insert(shape, spot);
        }
        self.hotspots
            .get(&shape)
            .copied()
            .unwrap_or(Hotspot { x: 0, y: 0 })
    }

    fn wake(&mut self) {
        if self.woken.is_some_and(|woken| woken.elapsed() < WAKE) {
            return;
        }
        self.woken = Some(Instant::now());
        if let Err(error) = self.channel.wake() {
            tracing::debug!(error = %diagnostics::chain(&error), "wake the displays");
        }
    }

    fn look(&mut self) -> Result<Glance, ChannelError> {
        let Pictured {
            value:
                Seen {
                    outputs,
                    cursor,
                    touches,
                    caps_lock,
                },
            memory,
        } = match self.channel.look() {
            Ok(seen) => seen,
            Err(ChannelError::Refused(refusal)) => {
                let obstacle = match refusal {
                    DeviceRefusal::AnotherSession => Obstacle::AnotherAccount,
                    DeviceRefusal::Asleep => Obstacle::DisplayAsleep,
                    DeviceRefusal::Gone
                    | DeviceRefusal::NotOffered
                    | DeviceRefusal::Unreadable
                    | DeviceRefusal::Failed => Obstacle::SystemForbids,
                };
                return Ok(Glance {
                    lighting: Lighting::Hidden(obstacle),
                    pointer: Pointer::Hidden,
                    touches: None,
                });
            }
            Err(
                error @ (ChannelError::Connect { .. }
                | ChannelError::Send(_)
                | ChannelError::Receive(_)
                | ChannelError::Mismatch),
            ) => return Err(error),
        };
        self.aim.note_caps_lock(caps_lock);
        if outputs.is_empty() {
            self.places.send_replace(Places::default());
            return Ok(Glance {
                lighting: Lighting::Dark,
                pointer: Pointer::Hidden,
                touches: Some(touches),
            });
        }
        if outputs.iter().all(|output| output.light == Light::Asleep) {
            self.wake();
            return Ok(Glance {
                lighting: Lighting::Asleep,
                pointer: Pointer::Hidden,
                touches: Some(touches),
            });
        }
        let places = Places::new(&outputs, &self.arranged.borrow());
        self.places.send_if_modified(|known| {
            let changed = *known != places;
            if changed {
                *known = places;
            }
            changed
        });
        let pointer = cursor.map_or(Pointer::Hidden, |cursor| self.pointer(&cursor, &memory));
        Ok(Glance {
            lighting: Lighting::Lit,
            pointer,
            touches: Some(touches),
        })
    }
}

#[derive(Debug)]
pub struct Eye {
    session: watch::Receiver<ScreenSession>,
    scenery: Scenery,
    glances: watch::Receiver<Option<Glance>>,
    touches: Option<u64>,
    reported: Option<Instant>,
}

fn follow(mut watcher: Watcher, glances: &watch::Sender<Option<Glance>>) {
    let mut lively = Instant::now();
    while !glances.is_closed() {
        let glance = match watcher.look() {
            Ok(glance) => glance,
            Err(error) => {
                tracing::error!(error = %diagnostics::chain(&error), "the device channel ended");
                return;
            }
        };
        glances.send_if_modified(|known| {
            let changed = known.as_ref().is_none_or(|known| {
                known.lighting != glance.lighting
                    || known.pointer != glance.pointer
                    || known.touches != glance.touches
            });
            if changed {
                lively = Instant::now();
                *known = Some(glance);
            }
            changed
        });
        let pause = if lively.elapsed() < LIVELY {
            QUICK
        } else {
            CALM
        };
        std::thread::sleep(pause);
    }
}

impl Eye {
    pub(super) fn open(
        context: &HelperContext,
        channel: Channel,
        arranged: watch::Receiver<Layout>,
        aim: Aim,
    ) -> Self {
        let (places, scenery) = watch::channel(Places::default());
        let (sender, glances) = watch::channel(None);
        let watcher = Watcher {
            channel,
            arranged,
            aim,
            places,
            hotspots: BTreeMap::new(),
            shape: None,
            woken: None,
        };
        std::thread::spawn(move || follow(watcher, &sender));
        Self {
            session: context.session.clone(),
            scenery,
            glances,
            touches: None,
            reported: None,
        }
    }

    pub(super) fn scenery(&self) -> Scenery {
        self.scenery.clone()
    }

    fn touched(&mut self, touches: Option<u64>) -> bool {
        let moved = self
            .touches
            .zip(touches)
            .is_some_and(|(known, now)| now > known);
        self.touches = touches.or(self.touches);
        let due = self
            .reported
            .is_none_or(|reported| reported.elapsed() > REPEAT);
        if moved && due {
            self.reported = Some(Instant::now());
        }
        moved && due
    }

    fn sight(&mut self) -> Sight {
        let scene = scene(&self.session.borrow_and_update().scene);
        let displays = self.scenery.borrow_and_update().layout.displays();
        let (lighting, pointer, touches) = match &*self.glances.borrow_and_update() {
            Some(glance) => (
                Some(glance.lighting),
                glance.pointer.clone(),
                glance.touches,
            ),
            None => (None, Pointer::Hidden, None),
        };
        let stage = match lighting {
            None => Stage::Starting,
            Some(Lighting::Dark) => Stage::NoDisplay,
            Some(Lighting::Asleep) => Stage::Hidden {
                scene,
                obstacle: Obstacle::DisplayAsleep,
            },
            Some(Lighting::Hidden(obstacle)) => Stage::Hidden { scene, obstacle },
            Some(Lighting::Lit) => Stage::Showing {
                scene,
                control: Control::Possible,
            },
        };
        Sight {
            stage,
            displays,
            pointer,
            touched: self.touched(touches),
        }
    }
}

impl Observer for Eye {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        let ended = |error: watch::error::RecvError| {
            tracing::warn!(%error, "the screen is no longer watched");
            CaptureFailure::Failed
        };
        tokio::select! {
            changed = self.session.changed() => changed.map_err(ended)?,
            changed = self.scenery.changed() => changed.map_err(ended)?,
            changed = self.glances.changed() => changed.map_err(ended)?,
        }
        Ok(self.sight())
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/eye.rs"]
mod tests;
