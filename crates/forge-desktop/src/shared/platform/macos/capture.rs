use super::{
    Shared,
    permissions::{self, Grant},
    screens::{Screen, Screens},
    surface::{Area, Pixels, Stale, Surfaces},
};
use crate::{
    frame::Size,
    shared::platform::{Capture, Image},
};
use artisan_api::desktop::shared::{CaptureFailure, DisplayId, Extent, Obstacle, Permission};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::{
    AnyThread as _, DefinedClass as _, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};
use objc2_core_graphics::{
    CGDirectDisplayID, CGRectMakeWithDictionaryRepresentation, kCGColorSpaceSRGB,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSError, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCFrameStatus, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamFrameInfoDirtyRects, SCStreamFrameInfoStatus, SCStreamOutput,
    SCStreamOutputType,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::{Instant, timeout},
};

const FIRST_FRAME: Duration = Duration::from_secs(3);
const UNUSED: Duration = Duration::from_secs(5);
const FRAMES_PER_SECOND: i32 = 120;

#[derive(Debug, thiserror::Error)]
pub(super) enum StreamError {
    #[error("list what macOS can capture (code {code})")]
    List { code: isize },
    #[error("{step} for display {display} (code {code})")]
    Stream {
        step: &'static str,
        display: DisplayId,
        code: isize,
    },
    #[error("macOS does not offer display {display} for capture")]
    NotOffered { display: DisplayId },
    #[error("display {display} sent no picture")]
    Silent {
        display: DisplayId,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("macOS did not answer about display {display}")]
    Unanswered {
        display: DisplayId,
        #[source]
        source: oneshot::error::RecvError,
    },
    #[error("read the picture of display {display}")]
    Read {
        display: DisplayId,
        #[source]
        source: crate::frame::CaptureError,
    },
    #[error("open the picture memory of display {display} (code {code})")]
    Memory { display: DisplayId, code: i32 },
}

struct SendRetained<T>(T);

#[expect(
    clippy::non_send_fields_in_send_ty,
    reason = "ScreenCaptureKit objects and pixel buffers may be used from any thread"
)]
unsafe impl<T> Send for SendRetained<T> {}

#[derive(Default)]
struct Waiting {
    picture: Option<SendRetained<CFRetained<CVPixelBuffer>>>,
    changed: Option<Stale>,
    ended: Option<isize>,
}

#[derive(Default)]
struct Latest {
    waiting: Mutex<Waiting>,
    arrived: watch::Sender<u64>,
}

impl Latest {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn announce(&self) {
        self.arrived
            .send_modify(|arrived| *arrived = arrived.wrapping_add(1));
    }

    fn end(&self, code: isize) {
        self.waiting().ended = Some(code);
        self.announce();
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Latest>]
    #[name = "ArtisanDesktopFrames"]
    struct Frames;

    unsafe impl NSObjectProtocol for Frames {}

    unsafe impl SCStreamOutput for Frames {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn frame(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            _kind: SCStreamOutputType,
        ) {
            self.accept(sample);
        }
    }

    unsafe impl SCStreamDelegate for Frames {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stopped(&self, _stream: &SCStream, error: &NSError) {
            self.ivars().end(error.code());
        }
    }
);

fn key(name: &NSString) -> CFRetained<CFString> {
    CFString::from_str(&name.to_string())
}

fn attachment(sample: &CMSampleBuffer) -> Option<CFRetained<CFDictionary<CFString, CFType>>> {
    let attachments = unsafe { sample.sample_attachments_array(false) }?;
    let attachments = unsafe { attachments.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    attachments.get(0)
}

pub(super) fn area(rect: CGRect) -> Area {
    use super::screens::whole;
    let (left, top) = (
        rect.origin.x.floor().max(0.0),
        rect.origin.y.floor().max(0.0),
    );
    Area {
        x: whole(left),
        y: whole(top),
        width: whole((rect.origin.x + rect.size.width).ceil() - left),
        height: whole((rect.origin.y + rect.size.height).ceil() - top),
    }
}

fn dirty(attachment: &CFDictionary<CFString, CFType>) -> Stale {
    attachment
        .get(&key(unsafe { SCStreamFrameInfoDirtyRects }))
        .and_then(|list| list.downcast::<CFArray>().ok())
        .map_or(Stale::Everything, |list| {
            let list = unsafe { list.cast_unchecked::<CFDictionary>() };
            let mut areas = Vec::with_capacity(list.len());
            for entry in list.iter() {
                let mut rect = CGRect::ZERO;
                if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(&entry), &raw mut rect) } {
                    return Stale::Everything;
                }
                areas.push(area(rect));
            }
            Stale::Areas(areas)
        })
}

impl Frames {
    fn new(latest: Arc<Latest>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(latest);
        unsafe { msg_send![super(this), init] }
    }

    fn accept(&self, sample: &CMSampleBuffer) {
        let Some(attachment) = attachment(sample) else {
            return;
        };
        let complete = attachment
            .get(&key(unsafe { SCStreamFrameInfoStatus }))
            .and_then(|status| status.downcast::<CFNumber>().ok())
            .and_then(|status| status.as_isize())
            == Some(SCFrameStatus::Complete.0);
        let picture = unsafe { sample.image_buffer() };
        if let (true, Some(picture)) = (complete, picture) {
            let latest = self.ivars();
            let changed = dirty(&attachment);
            let mut waiting = latest.waiting();
            match &mut waiting.changed {
                Some(earlier) => earlier.add(&changed),
                None => waiting.changed = Some(changed),
            }
            waiting.picture = Some(SendRetained(picture));
            drop(waiting);
            latest.announce();
        }
    }
}

struct Feed {
    stream: SendRetained<(Retained<SCStream>, Retained<Frames>)>,
    _queue: DispatchRetained<DispatchQueue>,
    latest: Arc<Latest>,
    surfaces: Surfaces,
    number: CGDirectDisplayID,
    pixels: Extent,
    used: Instant,
}

impl Drop for Feed {
    fn drop(&mut self) {
        unsafe { self.stream.0.0.stopCaptureWithCompletionHandler(None) };
    }
}

type Listed = Result<SendRetained<Retained<NSArray<SCDisplay>>>, isize>;

fn list() -> oneshot::Receiver<Listed> {
    let (reply, listed) = oneshot::channel::<Listed>();
    let reply = Mutex::new(Some(reply));
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let outcome = unsafe { content.as_ref() }.map_or_else(
                || Err(unsafe { error.as_ref() }.map_or(0, NSError::code)),
                |content| Ok(SendRetained(unsafe { content.displays() })),
            );
            answer(&reply, outcome);
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, true, &handler,
        );
    }
    listed
}

fn answer<T>(reply: &Mutex<Option<oneshot::Sender<T>>>, outcome: T) {
    let reply = reply.lock().unwrap_or_else(PoisonError::into_inner).take();
    if reply.is_none_or(|reply| reply.send(outcome).is_err()) {
        tracing::debug!("nobody waits for screen capture any more");
    }
}

fn configuration(pixels: Extent) -> Retained<SCStreamConfiguration> {
    let configuration = unsafe { SCStreamConfiguration::new() };
    unsafe {
        configuration.setWidth(pixels.width as usize);
        configuration.setHeight(pixels.height as usize);
        configuration.setShowsCursor(false);
        configuration.setPixelFormat(kCVPixelFormatType_32BGRA);
        configuration.setColorSpaceName(kCGColorSpaceSRGB);
        configuration.setQueueDepth(5);
        configuration.setMinimumFrameInterval(CMTime::new(1, FRAMES_PER_SECOND));
    }
    configuration
}

type Starting = (
    SendRetained<(Retained<SCStream>, Retained<Frames>)>,
    DispatchRetained<DispatchQueue>,
    Arc<Latest>,
    oneshot::Receiver<Result<(), isize>>,
);

fn start(
    offered: &SendRetained<Retained<NSArray<SCDisplay>>>,
    screen: &Screen,
) -> Result<Starting, StreamError> {
    let id = screen.display.id;
    let display = offered
        .0
        .iter()
        .find(|display| unsafe { display.displayID() } == screen.number)
        .ok_or(StreamError::NotOffered { display: id })?;
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        )
    };
    let latest = Arc::<Latest>::default();
    let frames = Frames::new(Arc::clone(&latest));
    let stream = unsafe {
        SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &configuration(screen.display.pixels),
            Some(ProtocolObject::from_ref(&*frames)),
        )
    };
    let queue = DispatchQueue::new("st.artisan.desktop.frames", None);
    unsafe {
        stream.addStreamOutput_type_sampleHandlerQueue_error(
            ProtocolObject::from_ref(&*frames),
            SCStreamOutputType::Screen,
            Some(&queue),
        )
    }
    .map_err(|error| StreamError::Stream {
        step: "prepare capture",
        display: id,
        code: error.code(),
    })?;
    let (reply, started) = oneshot::channel();
    let reply = Mutex::new(Some(reply));
    let handler = RcBlock::new(move |error: *mut NSError| {
        answer(
            &reply,
            unsafe { error.as_ref() }.map_or(Ok(()), |error| Err(error.code())),
        );
    });
    unsafe { stream.startCaptureWithCompletionHandler(Some(&handler)) };
    Ok((SendRetained((stream, frames)), queue, latest, started))
}

async fn open(screen: &Screen) -> Result<Feed, StreamError> {
    let display = screen.display.id;
    let size = Size::new(screen.display.pixels.width, screen.display.pixels.height)
        .map_err(|source| StreamError::Read { display, source })?;
    let unanswered = |source| StreamError::Unanswered { display, source };
    let offered = list()
        .await
        .map_err(unanswered)?
        .map_err(|code| StreamError::List { code })?;
    let (stream, queue, latest, started) = start(&offered, screen)?;
    drop(offered);
    let feed = Feed {
        stream,
        _queue: queue,
        latest,
        surfaces: Surfaces::new(size),
        number: screen.number,
        pixels: screen.display.pixels,
        used: Instant::now(),
    };
    started
        .await
        .map_err(unanswered)?
        .map_err(|code| StreamError::Stream {
            step: "start capture",
            display,
            code,
        })?;
    let mut arrived = feed.latest.arrived.subscribe();
    timeout(FIRST_FRAME, arrived.wait_for(|arrived| *arrived > 0))
        .await
        .map_err(|source| StreamError::Silent { display, source })?
        .expect("invariant: the feed keeps its own arrivals open");
    Ok(feed)
}

pub(super) async fn rehearse() -> Result<(), StreamError> {
    let screens = Screens::default().refresh();
    match screens.iter().find(|screen| screen.primary) {
        Some(screen) => open(screen).await.map(drop),
        None => Ok(()),
    }
}

impl Feed {
    fn fits(&self, screen: &Screen) -> bool {
        self.number == screen.number
            && self.pixels == screen.display.pixels
            && self.latest.waiting().ended.is_none()
    }

    fn image(&mut self, display: DisplayId) -> Result<Image, StreamError> {
        self.used = Instant::now();
        let (picture, changed) = {
            let mut waiting = self.latest.waiting();
            (waiting.picture.take(), waiting.changed.take())
        };
        let changed = changed.unwrap_or(Stale::Everything);
        match (picture, self.surfaces.latest()) {
            (None, Some(latest)) => Ok(Image(latest)),
            (Some(_), Some(latest)) if changed.is_empty() => Ok(Image(latest)),
            (None, None) => Err(StreamError::Stream {
                step: "wait for a picture",
                display,
                code: 0,
            }),
            (Some(picture), _) => self.read(display, &picture.0, &changed),
        }
    }

    fn read(
        &mut self,
        display: DisplayId,
        picture: &CVPixelBuffer,
        changed: &Stale,
    ) -> Result<Image, StreamError> {
        let measured = (
            CVPixelBufferGetWidth(picture),
            CVPixelBufferGetHeight(picture),
        );
        if measured != (self.pixels.width as usize, self.pixels.height as usize) {
            return Err(StreamError::Stream {
                step: "match the picture size",
                display,
                code: 0,
            });
        }
        let locked =
            unsafe { CVPixelBufferLockBaseAddress(picture, CVPixelBufferLockFlags::ReadOnly) };
        if locked != 0 {
            return Err(StreamError::Memory {
                display,
                code: locked,
            });
        }
        let stride = CVPixelBufferGetBytesPerRow(picture);
        let painted = self.surfaces.paint(
            changed,
            Pixels {
                bytes: unsafe {
                    std::slice::from_raw_parts(
                        CVPixelBufferGetBaseAddress(picture).cast::<u8>(),
                        stride * measured.1,
                    )
                },
                stride,
            },
        );
        let unlocked =
            unsafe { CVPixelBufferUnlockBaseAddress(picture, CVPixelBufferLockFlags::ReadOnly) };
        if unlocked != 0 {
            let error = StreamError::Memory {
                display,
                code: unlocked,
            };
            tracing::warn!(error = %diagnostics::chain(&error), "release a picture");
        }
        painted
            .map(Image)
            .map_err(|source| StreamError::Read { display, source })
    }
}

type Feeds = Arc<Mutex<BTreeMap<DisplayId, Feed>>>;

pub struct MacCapture {
    shared: Arc<Shared>,
    feeds: Feeds,
    sweep: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for MacCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacCapture").finish_non_exhaustive()
    }
}

impl Drop for MacCapture {
    fn drop(&mut self) {
        self.sweep.abort();
    }
}

fn lock(feeds: &Feeds) -> MutexGuard<'_, BTreeMap<DisplayId, Feed>> {
    feeds.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn sweep(feeds: std::sync::Weak<Mutex<BTreeMap<DisplayId, Feed>>>) {
    while let Some(feeds) = {
        tokio::time::sleep(UNUSED).await;
        feeds.upgrade()
    } {
        lock(&feeds).retain(|_, feed| feed.used.elapsed() < UNUSED);
    }
}

impl MacCapture {
    pub(super) fn open(shared: Arc<Shared>) -> Self {
        let feeds = Feeds::default();
        let sweep = tokio::spawn(sweep(Arc::downgrade(&feeds)));
        Self {
            shared,
            feeds,
            sweep,
        }
    }

    fn ready(&self, screen: &Screen) -> Option<Result<Image, StreamError>> {
        let display = screen.display.id;
        let mut feeds = lock(&self.feeds);
        if feeds.get(&display).is_some_and(|feed| !feed.fits(screen)) {
            feeds.remove(&display);
        }
        feeds.get_mut(&display).map(|feed| feed.image(display))
    }
}

impl Capture for MacCapture {
    fn arrivals(&self, display: DisplayId) -> Option<watch::Receiver<u64>> {
        lock(&self.feeds)
            .get(&display)
            .map(|feed| feed.latest.arrived.subscribe())
    }

    async fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        let screen = self
            .shared
            .screens
            .find(display)
            .ok_or(CaptureFailure::DisplayGone { display })?;
        if screen.asleep {
            return Err(CaptureFailure::Blocked(Obstacle::DisplayAsleep));
        }
        if permissions::screen_recording() == Grant::Missing {
            return Err(CaptureFailure::Blocked(Obstacle::Permission(
                Permission::ScreenRecording,
            )));
        }
        let image = match self.ready(&screen) {
            Some(image) => image,
            None => match open(&screen).await {
                Ok(mut feed) => {
                    let image = feed.image(display);
                    lock(&self.feeds).insert(display, feed);
                    image
                }
                Err(error) => Err(error),
            },
        };
        image.map_err(|error| {
            lock(&self.feeds).remove(&display);
            tracing::warn!(error = %diagnostics::chain(&error), "capture a display");
            CaptureFailure::Failed
        })
    }
}
