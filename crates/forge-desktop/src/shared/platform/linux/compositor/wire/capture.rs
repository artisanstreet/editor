use super::{Memory, Order, Wire, memory};
use crate::shared::platform::{
    Image, Shape,
    linux::compositor::{
        layout::Turn,
        pixels::{Coding, Raster, RasterError, straight},
    },
};
use artisan_api::desktop::shared::{CaptureFailure, DisplayId, Extent, Hotspot, ShapeId};
use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
use std::{os::unix::fs::FileExt as _, sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::Instant};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    protocol::{
        wl_pointer::{self, WlPointer},
        wl_shm::Format,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1},
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
        ext_image_copy_capture_manager_v1::Options,
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    self, Flags, ZwlrScreencopyFrameV1,
};

const CURRENT: Duration = Duration::from_millis(50);
const CHANGE_WAIT: Duration = Duration::from_millis(100);
const FIRST_WAIT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(100);
const CURSOR_RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Screen(DisplayId),
    Cursor(u32),
}

type Reply = oneshot::Sender<Result<Image, CaptureFailure>>;

#[derive(Clone, Copy, Debug)]
enum Phase {
    Resting,
    Armed,
    Reading,
    Fresh { since: Instant },
    Failed { until: Instant },
}

pub(crate) enum Tracking {
    Following(Box<Frames>),
    Paused { until: Instant },
}

pub(crate) struct Screen {
    source: Source,
    painted: bool,
    phase: Phase,
    latest: Option<Image>,
    waiting: Vec<(Reply, Instant)>,
}

enum Source {
    Session(Box<Frames>),
    Copies(Option<Memory>, Option<Raster>),
}

#[derive(Default)]
struct Offer {
    extent: Option<Extent>,
    formats: Vec<(Format, Coding)>,
}

pub(crate) struct Frames {
    session: ExtImageCopyCaptureSessionV1,
    source: ExtImageCaptureSourceV1,
    tracker: Option<ExtImageCopyCaptureCursorSessionV1>,
    offer: Offer,
    memory: Option<(Memory, Raster)>,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    turn: Turn,
    whole: bool,
    wanted: bool,
}

impl Drop for Frames {
    fn drop(&mut self) {
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
        self.session.destroy();
        if let Some(tracker) = self.tracker.take() {
            tracker.destroy();
        }
        self.source.destroy();
    }
}

fn coding(format: Format) -> Option<(u8, Coding)> {
    [
        (Format::Xrgb8888, Coding::Bgrx),
        (Format::Argb8888, Coding::Bgrx),
        (Format::Xbgr8888, Coding::Rgbx),
        (Format::Abgr8888, Coding::Rgbx),
        (Format::Xrgb2101010, Coding::Bgrx10),
        (Format::Argb2101010, Coding::Bgrx10),
        (Format::Xbgr2101010, Coding::Rgbx10),
        (Format::Abgr2101010, Coding::Rgbx10),
        (Format::Rgb888, Coding::Bgr),
        (Format::Bgr888, Coding::Rgb),
    ]
    .into_iter()
    .zip(0..)
    .find(|((known, _), _)| *known == format)
    .map(|((_, coding), rank)| (rank, coding))
}

impl Screen {
    fn answer(&mut self, result: &Result<Image, CaptureFailure>) {
        for (reply, _) in self.waiting.drain(..) {
            if reply.send(result.clone()).is_err() {
                tracing::debug!("the viewer left before its picture");
            }
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        let retry = match self.phase {
            Phase::Failed { until } if !self.waiting.is_empty() => Some(until),
            Phase::Resting
            | Phase::Armed
            | Phase::Reading
            | Phase::Fresh { .. }
            | Phase::Failed { .. } => None,
        };
        self.waiting
            .iter()
            .map(|(_, until)| *until)
            .chain(retry)
            .min()
    }
}

fn abandoned(id: DisplayId) {
    tracing::debug!(%id, "nobody waits for this picture any more");
}

fn read(memory: &Memory, raster: Raster) -> Result<Vec<u8>, RasterError> {
    let mut raw = vec![0; raster.bytes()];
    memory
        .file
        .read_exact_at(&mut raw, 0)
        .map_err(|error| RasterError::Frame(Box::new(error)))?;
    Ok(raw)
}

fn shape(raw: &[u8], raster: Raster, hotspot: (i32, i32)) -> Option<Shape> {
    let mut rgba = Vec::with_capacity(raw.len());
    for row in raw.chunks_exact(raster.stride as usize) {
        for pixel in row[..raster.extent.width as usize * 4].as_chunks::<4>().0 {
            let [first, green, third, alpha] = *pixel;
            let (red, blue) = match raster.coding {
                Coding::Rgbx => (first, third),
                Coding::Bgrx | Coding::Bgrx10 | Coding::Rgbx10 | Coding::Bgr | Coding::Rgb => {
                    (third, first)
                }
            };
            rgba.extend_from_slice(&straight([red, green, blue, alpha]));
        }
    }
    portray(raster.extent, hotspot, &rgba)
}

pub(crate) fn portray(extent: Extent, hotspot: (i32, i32), rgba: &[u8]) -> Option<Shape> {
    if rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        return None;
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba, extent.width, extent.height, ExtendedColorType::Rgba8)
        .expect("invariant: a cursor of matching size encodes to memory");
    let inside = |value: i32, length: u32| {
        u32::try_from(value.max(0))
            .expect("invariant: the hotspot is not negative")
            .min(length.saturating_sub(1))
    };
    let hotspot = Hotspot {
        x: inside(hotspot.0, extent.width),
        y: inside(hotspot.1, extent.height),
    };
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&(rgba, hotspot.x, hotspot.y, extent.width), &mut hasher);
    Some(Shape {
        id: ShapeId::new(std::hash::Hasher::finish(&hasher)),
        extent,
        hotspot,
        png,
    })
}

impl Wire {
    fn session(&self, output: u32, target: Target) -> Option<Frames> {
        let slot = self.outputs.get(&output)?;
        let source = self
            .globals
            .sources
            .as_ref()?
            .create_source(&slot.proxy, &self.queue, ());
        let copies = self.globals.copies.as_ref()?;
        let (session, tracker) = match target {
            Target::Screen(_) => {
                let options = if self.tracked(output) {
                    Options::empty()
                } else {
                    Options::PaintCursors
                };
                (
                    copies.create_session(&source, options, &self.queue, target),
                    None,
                )
            }
            Target::Cursor(_) => {
                let pointer = self.pointer.as_ref()?;
                let tracker =
                    copies.create_pointer_cursor_session(&source, pointer, &self.queue, output);
                (
                    tracker.get_capture_session(&self.queue, target),
                    Some(tracker),
                )
            }
        };
        Some(Frames {
            session,
            source,
            tracker,
            offer: Offer::default(),
            memory: None,
            frame: None,
            turn: Turn::default(),
            whole: true,
            wanted: false,
        })
    }

    pub(super) fn follow_cursors(&mut self) {
        if self.pointer.is_none() || self.globals.sources.is_none() || self.globals.copies.is_none()
        {
            return;
        }
        let now = Instant::now();
        let missing: Vec<u32> = self
            .outputs
            .keys()
            .filter(|name| match self.cursors.get(name) {
                None => true,
                Some(Tracking::Following(_)) => false,
                Some(Tracking::Paused { until }) => *until <= now,
            })
            .copied()
            .collect();
        for name in missing {
            let tracking = match self.session(name, Target::Cursor(name)) {
                Some(mut frames) => {
                    frames.wanted = true;
                    Tracking::Following(Box::new(frames))
                }
                None => Tracking::Paused {
                    until: now + CURSOR_RETRY,
                },
            };
            self.cursors.insert(name, tracking);
        }
    }

    fn tracked(&self, output: u32) -> bool {
        matches!(self.cursors.get(&output), Some(Tracking::Following(_)))
    }

    pub(super) fn cursor_deadline(&self) -> Option<Instant> {
        self.cursors
            .values()
            .filter_map(|tracking| match tracking {
                Tracking::Following(_) => None,
                Tracking::Paused { until } => Some(*until),
            })
            .chain(self.cursor.deadline())
            .min()
    }

    pub(super) fn renew_silent_cursors(&mut self, now: Instant) {
        for output in self.cursor.take_silent(now) {
            tracing::debug!(output, "the pointer image never arrived");
            self.cursors.remove(&output);
        }
    }

    pub(super) fn drop_missing_screens(&mut self) {
        let gone: Vec<DisplayId> = self
            .screens
            .keys()
            .filter(|id| self.layout.find(**id).is_none())
            .copied()
            .collect();
        for display in gone {
            if let Some(mut screen) = self.screens.remove(&display) {
                screen.answer(&Err(CaptureFailure::DisplayGone { display }));
            }
        }
    }

    fn output_of(&self, display: DisplayId) -> Option<u32> {
        self.outputs
            .iter()
            .find(|(_, slot)| slot.finished().is_some_and(|output| output.id() == display))
            .map(|(name, _)| *name)
    }

    pub(super) fn grab(&mut self, display: DisplayId, reply: Reply) {
        let Some(output) = self.output_of(display) else {
            if reply
                .send(Err(CaptureFailure::DisplayGone { display }))
                .is_err()
            {
                abandoned(display);
            }
            return;
        };
        if let Some(slot) = self.outputs.get(&output) {
            slot.wake();
        }
        let painted = !self.tracked(output);
        if self.screens.get(&display).is_some_and(|screen| {
            screen.painted != painted
                && screen.waiting.is_empty()
                && matches!(screen.source, Source::Session(_))
        }) {
            self.screens.remove(&display);
        }
        if !self.screens.contains_key(&display) {
            let source = match self.session(output, Target::Screen(display)) {
                Some(frames) => Source::Session(Box::new(frames)),
                None => Source::Copies(None, None),
            };
            self.screens.insert(
                display,
                Screen {
                    source,
                    painted,
                    phase: Phase::Resting,
                    latest: None,
                    waiting: Vec::new(),
                },
            );
        }
        let screen = self
            .screens
            .get_mut(&display)
            .expect("invariant: the screen was just added");
        let now = Instant::now();
        let ready = match screen.phase {
            Phase::Armed => screen.latest.clone(),
            Phase::Fresh { since } if now.duration_since(since) <= CURRENT => screen.latest.clone(),
            Phase::Fresh { .. } | Phase::Resting | Phase::Reading | Phase::Failed { .. } => None,
        };
        if let Some(image) = ready {
            if reply.send(Ok(image)).is_err() {
                abandoned(display);
            }
        } else {
            let wait = if screen.latest.is_some() {
                CHANGE_WAIT
            } else {
                FIRST_WAIT
            };
            screen.waiting.push((reply, now + wait));
        }
        match screen.phase {
            Phase::Resting | Phase::Fresh { .. } => self.arm(display),
            Phase::Failed { until } if until <= now => self.arm(display),
            Phase::Armed | Phase::Reading | Phase::Failed { .. } => {}
        }
    }

    fn arm(&mut self, display: DisplayId) {
        let output = self
            .output_of(display)
            .and_then(|name| self.outputs.get(&name));
        let queue = self.queue.clone();
        let screen = self
            .screens
            .get_mut(&display)
            .expect("invariant: only a known screen is captured");
        match &mut screen.source {
            Source::Session(frames) => {
                frames.wanted = true;
                screen.phase = Phase::Armed;
                self.shoot(Target::Screen(display));
            }
            Source::Copies(..) => {
                let Some((manager, slot)) = self.globals.screencopy.as_ref().zip(output) else {
                    screen.phase = Phase::Failed {
                        until: Instant::now() + FIRST_WAIT,
                    };
                    screen.answer(&Err(CaptureFailure::Failed));
                    return;
                };
                manager.capture_output(1, &slot.proxy, &queue, display);
                screen.phase = Phase::Armed;
            }
        }
    }

    fn frames(&mut self, target: Target) -> Option<&mut Frames> {
        match target {
            Target::Cursor(output) => match self.cursors.get_mut(&output)? {
                Tracking::Following(frames) => Some(frames),
                Tracking::Paused { .. } => None,
            },
            Target::Screen(display) => match &mut self.screens.get_mut(&display)?.source {
                Source::Session(frames) => Some(frames),
                Source::Copies(..) => None,
            },
        }
    }

    fn shoot(&mut self, target: Target) {
        let queue = self.queue.clone();
        let Some(frames) = self.frames(target) else {
            return;
        };
        if !frames.wanted || frames.frame.is_some() {
            return;
        }
        let Some((memory, raster)) = &frames.memory else {
            return;
        };
        let frame = frames.session.create_frame(&queue, target);
        frame.attach_buffer(&memory.buffer);
        if frames.whole {
            let side =
                |length: u32| i32::try_from(length).expect("invariant: a buffer side fits in i32");
            frame.damage_buffer(0, 0, side(raster.extent.width), side(raster.extent.height));
        }
        frame.capture();
        frames.whole = false;
        frames.wanted = false;
        frames.turn = Turn::default();
        frames.frame = Some(frame);
    }

    fn allocate(&self, extent: Extent, format: Format, raster: Raster) -> Option<Memory> {
        let file = match memory(raster.bytes()) {
            Ok(file) => file,
            Err(error) => {
                tracing::error!(error = %diagnostics::chain(&error), "make room for a screen capture");
                return None;
            }
        };
        let sides = i32::try_from(extent.width)
            .ok()
            .zip(i32::try_from(extent.height).ok())
            .zip(i32::try_from(raster.stride).ok());
        let ((width, height), stride) = sides?;
        self.share(file, (width, height, stride), format)
    }

    fn constrained(&mut self, target: Target) {
        let Some(frames) = self.frames(target) else {
            return;
        };
        let best = frames
            .offer
            .formats
            .iter()
            .filter(|(_, coding)| {
                matches!(target, Target::Screen(_)) || matches!(coding, Coding::Bgrx | Coding::Rgbx)
            })
            .filter(|(format, _)| {
                matches!(target, Target::Screen(_))
                    || matches!(format, Format::Argb8888 | Format::Abgr8888)
            })
            .min_by_key(|(format, _)| coding(*format).map(|(rank, _)| rank))
            .copied();
        let extent = frames.offer.extent;
        frames.offer.formats.clear();
        let unchanged = extent.zip(best).is_some_and(|(extent, (_, coding))| {
            frames
                .memory
                .as_ref()
                .is_some_and(|(_, raster)| raster.extent == extent && raster.coding == coding)
        });
        if unchanged && frames.frame.is_some() {
            return;
        }
        if let Some(frame) = frames.frame.take() {
            frame.destroy();
            frames.wanted = true;
        }
        let Some((extent, (format, coding))) = extent.zip(best) else {
            tracing::warn!(?target, "the compositor offers no readable picture format");
            return;
        };
        if extent.width == 0 || extent.height == 0 {
            return;
        }
        let raster = Raster {
            extent,
            stride: coding.stride(extent.width),
            coding,
            bottom_up: false,
        };
        let memory = self.allocate(extent, format, raster);
        if let Some(frames) = self.frames(target) {
            frames.memory = memory.map(|memory| (memory, raster));
            frames.whole = true;
        }
        self.shoot(target);
    }

    fn captured(&mut self, target: Target) {
        let hotspot = match target {
            Target::Cursor(output) => self.cursor.hotspot(output),
            Target::Screen(_) => (0, 0),
        };
        let Some(frames) = self.frames(target) else {
            return;
        };
        if let Some(frame) = frames.frame.take() {
            frame.destroy();
        }
        let turn = frames.turn;
        let Some((memory, raster)) = &frames.memory else {
            return;
        };
        let raster = *raster;
        match target {
            Target::Screen(display) => {
                let raw = Arc::clone(&memory.file);
                self.decode(display, raw, raster, turn);
            }
            Target::Cursor(output) => {
                let raw = read(memory, raster);
                frames.wanted = true;
                match raw {
                    Ok(raw) => self.cursor.draw(output, shape(&raw, raster, hotspot)),
                    Err(error) => {
                        tracing::warn!(error = %diagnostics::chain(&error), "read the cursor");
                    }
                }
                self.shoot(target);
            }
        }
    }

    fn decode(&mut self, display: DisplayId, file: Arc<std::fs::File>, raster: Raster, turn: Turn) {
        let orders = self.orders.clone();
        if let Some(screen) = self.screens.get_mut(&display) {
            screen.phase = Phase::Reading;
        }
        tokio::task::spawn_blocking(move || {
            let mut raw = vec![0; raster.bytes()];
            let result = file
                .read_exact_at(&mut raw, 0)
                .map_err(|error| RasterError::Frame(Box::new(error)))
                .and_then(|()| raster.upright(&raw, turn))
                .map(|surface| Image(Arc::new(surface)));
            if orders.send(Order::Decoded { display, result }).is_err() {
                abandoned(display);
            }
        });
    }

    pub(super) fn decoded(&mut self, display: DisplayId, result: Result<Image, RasterError>) {
        let Some(screen) = self.screens.get_mut(&display) else {
            return;
        };
        match result {
            Ok(image) => {
                screen.latest = Some(image.clone());
                screen.phase = Phase::Fresh {
                    since: Instant::now(),
                };
                if !screen.waiting.is_empty() {
                    screen.answer(&Ok(image));
                    self.arm(display);
                }
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "read a screen capture");
                self.failed(display);
            }
        }
    }

    fn failed(&mut self, display: DisplayId) {
        if let Some(screen) = self.screens.get_mut(&display) {
            screen.phase = Phase::Failed {
                until: Instant::now() + RETRY,
            };
        }
    }

    pub(super) fn expire(&mut self, now: Instant) {
        let mut retries = Vec::new();
        for (&display, screen) in &mut self.screens {
            for (reply, _) in screen.waiting.extract_if(.., |(_, until)| *until <= now) {
                let result = screen.latest.clone().ok_or(CaptureFailure::Failed);
                if reply.send(result).is_err() {
                    abandoned(display);
                }
            }
            if let Phase::Failed { until } = screen.phase
                && until <= now
                && !screen.waiting.is_empty()
            {
                retries.push(display);
            }
        }
        for display in retries {
            self.arm(display);
        }
    }

    fn lost(&mut self, target: Target) {
        match target {
            Target::Screen(display) => {
                if let Some(mut screen) = self.screens.remove(&display) {
                    screen.answer(&Err(CaptureFailure::Failed));
                }
            }
            Target::Cursor(output) => {
                self.cursors.insert(
                    output,
                    Tracking::Paused {
                        until: Instant::now() + CURSOR_RETRY,
                    },
                );
                self.cursor.forget(output);
            }
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<ExtImageCopyCaptureSessionV1, Target> for Wire {
    fn event(
        wire: &mut Self,
        session: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        target: &Target,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event;
        let Some(frames) = wire
            .frames(*target)
            .filter(|frames| frames.session == *session)
        else {
            tracing::debug!(?target, "a constraint for a closed capture");
            return;
        };
        match event {
            Event::BufferSize { width, height } => {
                frames.offer.extent = Some(Extent { width, height });
            }
            Event::ShmFormat {
                format: WEnum::Value(format),
            } => {
                if let Some((_, coding)) = coding(format) {
                    frames.offer.formats.push((format, coding));
                }
            }
            Event::Done => wire.constrained(*target),
            Event::Stopped => wire.lost(*target),
            _ => {}
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<ExtImageCopyCaptureFrameV1, Target> for Wire {
    fn event(
        wire: &mut Self,
        frame: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        target: &Target,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event;
        let Some(frames) = wire
            .frames(*target)
            .filter(|frames| frames.frame.as_ref() == Some(frame))
        else {
            tracing::debug!(?target, "an event for a closed capture");
            return;
        };
        match event {
            Event::Transform { transform } => {
                let raw = match transform {
                    WEnum::Value(value) => u32::from(value),
                    WEnum::Unknown(value) => value,
                };
                frames.turn = Turn::from_wire(raw).unwrap_or_default();
            }
            Event::Ready => wire.captured(*target),
            Event::Failed { reason } => {
                if let Some(frame) = frames.frame.take() {
                    frame.destroy();
                }
                frames.whole = true;
                match reason {
                    WEnum::Value(FailureReason::Stopped) => wire.lost(*target),
                    WEnum::Value(_) | WEnum::Unknown(_) => match target {
                        Target::Screen(display) => wire.failed(*display),
                        Target::Cursor(_)
                            if reason == WEnum::Value(FailureReason::BufferConstraints) =>
                        {
                            frames.wanted = true;
                            wire.shoot(*target);
                        }
                        Target::Cursor(_) => wire.lost(*target),
                    },
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, u32> for Wire {
    fn event(
        wire: &mut Self,
        _tracker: &ExtImageCopyCaptureCursorSessionV1,
        event: ext_image_copy_capture_cursor_session_v1::Event,
        output: &u32,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_cursor_session_v1::Event;
        match event {
            Event::Position { x, y } => wire.cursor_reported(*output, (x, y)),
            Event::Enter => wire.cursor.enter(*output, Instant::now()),
            Event::Hotspot { x, y } => wire.cursor.hold_at(*output, (x, y)),
            Event::Leave => {
                wire.cursor.leave(*output);
            }
            _ => {}
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<ZwlrScreencopyFrameV1, DisplayId> for Wire {
    fn event(
        wire: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        display: &DisplayId,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        use zwlr_screencopy_frame_v1::Event;
        let version = wayland_client::Proxy::version(frame);
        let Some(screen) = wire.screens.get_mut(display) else {
            frame.destroy();
            return;
        };
        let first = screen.latest.is_none()
            || screen
                .waiting
                .iter()
                .any(|(_, until)| *until > Instant::now());
        let Source::Copies(memory, raster) = &mut screen.source else {
            unreachable!("invariant: only a copied screen {display} receives copies");
        };
        let mut copy = false;
        match event {
            Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                if let Some((_, coding)) = coding(format) {
                    let extent = Extent { width, height };
                    let wanted = Raster {
                        extent,
                        stride,
                        coding,
                        bottom_up: false,
                    };
                    let kept = raster.is_some_and(|known| {
                        Raster {
                            bottom_up: false,
                            ..known
                        } == wanted
                    });
                    if !kept || memory.is_none() {
                        let fresh = wire.allocate(extent, format, wanted);
                        if let Some(screen) = wire.screens.get_mut(display) {
                            screen.source = Source::Copies(fresh, Some(wanted));
                        }
                    }
                }
                copy = version < 3;
            }
            Event::BufferDone => copy = true,
            Event::Flags {
                flags: WEnum::Value(flags),
            } => {
                if let Some(raster) = raster {
                    raster.bottom_up = flags.contains(Flags::YInvert);
                }
            }
            Event::Ready { .. } => {
                let shot = memory
                    .as_ref()
                    .map(|memory| Arc::clone(&memory.file))
                    .zip(*raster);
                frame.destroy();
                match shot {
                    Some((file, raster)) => {
                        let turn = wire
                            .layout
                            .find(*display)
                            .map_or_else(Turn::default, |output| output.turn);
                        wire.decode(*display, file, raster, turn);
                    }
                    None => wire.failed(*display),
                }
                return;
            }
            Event::Failed => {
                frame.destroy();
                wire.failed(*display);
                return;
            }
            _ => {}
        }
        if copy {
            let buffer = match wire.screens.get(display).map(|screen| &screen.source) {
                Some(Source::Copies(Some(memory), _)) => Some(memory.buffer.clone()),
                Some(Source::Copies(None, _) | Source::Session(_)) | None => None,
            };
            match buffer {
                Some(buffer) if first || version < 2 => frame.copy(&buffer),
                Some(buffer) => frame.copy_with_damage(&buffer),
                None => {
                    frame.destroy();
                    wire.failed(*display);
                }
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for Wire {
    fn event(
        wire: &mut Self,
        _pointer: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        wire.window_pointer(event);
    }
}

delegate_noop!(Wire: ExtImageCaptureSourceV1);
