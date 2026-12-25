use super::{engine::XError, monitors::Monitor};
use crate::{
    frame::{Size, Surface},
    shared::platform::Image,
};
use artisan_api::desktop::shared::{CaptureFailure, DisplayId, Extent};
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::FileExt as _,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    protocol::{
        Event,
        damage::{self, ConnectionExt as _, Damage, ReportLevel},
        shm::{self, ConnectionExt as _, Seg},
        xproto::{ConnectionExt as _, ImageFormat, ImageOrder, Window},
    },
    rust_connection::RustConnection,
};

const SHORTEST: Duration = Duration::from_millis(14);
const EVERY_PLANE: u32 = u32::MAX;

pub(super) struct Shot {
    pub(super) display: DisplayId,
    pub(super) monitor: Option<Monitor>,
    pub(super) reply: oneshot::Sender<Result<Image, CaptureFailure>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Channel {
    shift: u32,
    bits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pixels {
    pub(super) bytes: usize,
    pub(super) pad: usize,
    pub(super) red: Channel,
    pub(super) green: Channel,
    pub(super) blue: Channel,
}

impl Channel {
    pub(super) const fn of(mask: u32) -> Self {
        Self {
            shift: mask.trailing_zeros(),
            bits: mask.count_ones(),
        }
    }

    fn read(self, pixel: u32) -> u8 {
        if self.bits == 0 {
            return 0;
        }
        let most = (1_u64 << self.bits) - 1;
        let value = u64::from(pixel) >> self.shift & most;
        u8::try_from(value * 255 / most).expect("invariant: a colour was scaled to a byte")
    }
}

impl Pixels {
    pub(super) const fn stride(self, width: u32) -> usize {
        (width as usize * self.bytes).next_multiple_of(self.pad)
    }

    fn plain(self) -> bool {
        self.bytes == 4
            && (self.red, self.green, self.blue)
                == (
                    Channel::of(0x00ff_0000),
                    Channel::of(0xff00),
                    Channel::of(0xff),
                )
    }

    pub(super) fn bgrx(self, extent: Extent, raw: Vec<u8>) -> Vec<u8> {
        if self.plain() {
            return raw;
        }
        let row = extent.width as usize * self.bytes;
        raw.chunks_exact(self.stride(extent.width))
            .take(extent.height as usize)
            .flat_map(|line| line[..row].chunks_exact(self.bytes))
            .flat_map(|bytes| {
                let pixel = bytes
                    .iter()
                    .rev()
                    .fold(0_u32, |pixel, byte| pixel << 8 | u32::from(*byte));
                [
                    self.blue.read(pixel),
                    self.green.read(pixel),
                    self.red.read(pixel),
                    255,
                ]
            })
            .collect()
    }
}

struct Shared {
    segment: Seg,
    memory: File,
    bytes: usize,
}

struct Kept {
    monitor: Monitor,
    image: Image,
    taken: Instant,
    stale: bool,
}

pub(super) struct Camera {
    display: RustConnection,
    root: Window,
    pixels: Pixels,
    shares: bool,
    shared: Option<Shared>,
    damage: Option<Damage>,
    kept: BTreeMap<DisplayId, Kept>,
}

fn pixels(display: &RustConnection, screen: usize) -> Result<Pixels, XError> {
    let setup = display.setup();
    let screen = &setup.roots[screen];
    let unknown = || XError::Pixels {
        depth: screen.root_depth,
    };
    if setup.image_byte_order != ImageOrder::LSB_FIRST {
        return Err(unknown());
    }
    let format = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == screen.root_depth)
        .ok_or_else(unknown)?;
    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals)
        .find(|visual| visual.visual_id == screen.root_visual)
        .ok_or_else(unknown)?;
    Ok(Pixels {
        bytes: usize::from(format.bits_per_pixel / 8),
        pad: usize::from(format.scanline_pad / 8),
        red: Channel::of(visual.red_mask),
        green: Channel::of(visual.green_mask),
        blue: Channel::of(visual.blue_mask),
    })
}

impl Camera {
    pub(super) fn new(display: RustConnection, screen: usize) -> Result<Self, XError> {
        let root = display.setup().roots[screen].root;
        let offers =
            |name| -> Result<bool, XError> { Ok(display.extension_information(name)?.is_some()) };
        let shares = offers(shm::X11_EXTENSION_NAME)? && {
            let version = display.shm_query_version()?.reply()?;
            (version.major_version, version.minor_version) >= (1, 2)
        };
        let damage = if offers(damage::X11_EXTENSION_NAME)? {
            display.damage_query_version(1, 1)?.reply()?;
            let id = display.generate_id()?;
            display
                .damage_create(id, root, ReportLevel::NON_EMPTY)?
                .check()?;
            Some(id)
        } else {
            None
        };
        let format = pixels(&display, screen)?;
        Ok(Self {
            display,
            root,
            pixels: format,
            shares,
            shared: None,
            damage,
            kept: BTreeMap::new(),
        })
    }

    fn share(&mut self, bytes: usize) -> Result<&Shared, XError> {
        if self
            .shared
            .as_ref()
            .is_none_or(|shared| shared.bytes < bytes)
        {
            if let Some(shared) = self.shared.take() {
                self.display.shm_detach(shared.segment)?.check()?;
            }
            let memory = memfd_create("artisan-desktop", MemfdFlags::CLOEXEC)
                .and_then(|memory| {
                    let length = u64::try_from(bytes).expect("invariant: usize fits in u64");
                    ftruncate(&memory, length).map(|()| memory)
                })
                .map_err(|error| XError::Memory(error.into()))?;
            let memory = File::from(memory);
            let given = memory.try_clone().map_err(XError::Memory)?;
            let segment = self.display.generate_id()?;
            self.display
                .shm_attach_fd(segment, std::os::fd::OwnedFd::from(given), false)?
                .check()?;
            self.shared = Some(Shared {
                segment,
                memory,
                bytes,
            });
        }
        Ok(self
            .shared
            .as_ref()
            .expect("invariant: the shared memory was just prepared"))
    }

    fn raw(&mut self, monitor: Monitor) -> Result<Vec<u8>, XError> {
        let Extent { width, height } = monitor.extent;
        let bytes = self.pixels.stride(width) * height as usize;
        let short = |value: u32| u16::try_from(value).expect("invariant: X11 sizes are 16 bits");
        let place = |value: i32| i16::try_from(value).expect("invariant: X11 places are 16 bits");
        let (x, y) = (place(monitor.x), place(monitor.y));
        let format = ImageFormat::Z_PIXMAP;
        if !self.shares {
            return Ok(self
                .display
                .get_image(
                    format,
                    self.root,
                    x,
                    y,
                    short(width),
                    short(height),
                    EVERY_PLANE,
                )?
                .reply()?
                .data);
        }
        let root = self.root;
        let segment = self.share(bytes)?.segment;
        self.display
            .shm_get_image(
                root,
                x,
                y,
                short(width),
                short(height),
                EVERY_PLANE,
                format.into(),
                segment,
                0,
            )?
            .reply()?;
        let mut raw = vec![0; bytes];
        self.share(bytes)?
            .memory
            .read_exact_at(&mut raw, 0)
            .map_err(XError::Memory)?;
        Ok(raw)
    }

    fn note_damage(&mut self) -> Result<(), XError> {
        let mut changed = self.damage.is_none();
        while let Some(event) = self.display.poll_for_event()? {
            if let Event::DamageNotify(_) = event {
                changed = true;
            }
        }
        if changed {
            if let Some(damage) = self.damage {
                self.display
                    .damage_subtract(damage, x11rb::NONE, x11rb::NONE)?
                    .check()?;
            }
            for kept in self.kept.values_mut() {
                kept.stale = true;
            }
        }
        Ok(())
    }

    fn take(&mut self, monitor: Monitor) -> Result<Image, XError> {
        self.note_damage()?;
        if let Some(kept) = self.kept.get(&monitor.id)
            && kept.monitor == monitor
            && (!kept.stale || kept.taken.elapsed() < SHORTEST)
        {
            return Ok(kept.image.clone());
        }
        let taken = Instant::now();
        let raw = self.raw(monitor)?;
        let bgrx = self.pixels.bgrx(monitor.extent, raw);
        let surface = Size::new(monitor.extent.width, monitor.extent.height)
            .and_then(|size| Surface::new(size, bgrx))
            .map_err(|error| XError::Frame(Box::new(error)))?;
        let image = Image(Arc::new(surface));
        self.kept.insert(
            monitor.id,
            Kept {
                monitor,
                image: image.clone(),
                taken,
                stale: false,
            },
        );
        Ok(image)
    }

    pub(super) fn serve(mut self, shots: &Receiver<Shot>) {
        while let Ok(shot) = shots.recv() {
            let gone = CaptureFailure::DisplayGone {
                display: shot.display,
            };
            let result = shot.monitor.ok_or(gone).and_then(|monitor| {
                self.take(monitor).map_err(|error| {
                    tracing::warn!(error = %diagnostics::chain(&error), "capture the X11 display");
                    if error.vanished() {
                        gone
                    } else {
                        CaptureFailure::Failed
                    }
                })
            });
            if shot.reply.send(result).is_err() {
                tracing::debug!("the viewer of a desktop picture left");
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/x11/capture.rs"]
mod tests;
