use super::{clipboard::ClipboardItem, held::Action};
use crate::frame::Surface;
use artisan_api::desktop::shared::{
    At, CaptureFailure, ClipboardFailure, DisplayId, Displays, EntryFailure, Extent, Hotspot,
    InputFailure, ShapeId, Stage, VideoCodec,
};
use desktop_service::ipc::{Account, DeviceAccess, HelperRole, ScreenSession};
use std::sync::Arc;
use tokio::sync::watch;

#[cfg(all(any(feature = "platform", test), target_os = "linux"))]
pub mod linux;
#[cfg(all(feature = "helper", target_os = "macos"))]
#[expect(
    unsafe_code,
    reason = "the Mac helper calls the screen capture, input and video frameworks"
)]
mod macos;
#[cfg(all(feature = "helper", windows))]
#[expect(
    unsafe_code,
    reason = "the Windows helper calls the Win32 desktop and Direct3D APIs"
)]
mod windows;

#[cfg(all(feature = "helper", target_os = "linux"))]
pub use linux::Linux as Current;
#[cfg(all(feature = "helper", target_os = "macos"))]
pub use macos::{Macos as Current, run as run_mac_helper};
#[cfg(all(feature = "helper", windows))]
pub use windows::Windows as Current;

#[derive(Clone, Debug)]
pub struct HelperContext {
    pub role: HelperRole,
    pub session: watch::Receiver<ScreenSession>,
    pub forge: Account,
    pub devices: DeviceAccess,
}

#[derive(Clone)]
pub struct Image(pub(crate) Arc<Surface>);

#[cfg(target_os = "linux")]
impl Image {
    #[must_use]
    pub fn extent(&self) -> Extent {
        let (width, height) = self.0.size().dimensions();
        Extent { width, height }
    }

    #[cfg(feature = "platform")]
    #[must_use]
    pub fn bgrx(&self) -> &[u8] {
        self.0.bytes()
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (width, height) = self.0.size().dimensions();
        write!(f, "Image({width}x{height})")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub id: ShapeId,
    pub extent: Extent,
    pub hotspot: Hotspot,
    pub png: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Pointer {
    #[default]
    Hidden,
    Shown {
        at: At,
        shape: Arc<Shape>,
    },
}

#[derive(Clone, Debug)]
pub struct Sight {
    pub stage: Stage,
    pub displays: Option<Displays>,
    pub pointer: Pointer,
    pub touched: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Decline,
}

pub trait Observer: Send + 'static {
    fn next(&mut self) -> impl Future<Output = Result<Sight, CaptureFailure>> + Send;
}

pub trait Capture: Send + 'static {
    fn grab(
        &mut self,
        display: DisplayId,
    ) -> impl Future<Output = Result<Image, CaptureFailure>> + Send;

    fn arrivals(&self, _display: DisplayId) -> Option<watch::Receiver<u64>> {
        None
    }
}

pub trait Input: Send + 'static {
    fn apply(
        &mut self,
        action: Action,
        displays: &Displays,
    ) -> impl Future<Output = Result<(), InputFailure>> + Send;
}

pub trait Clipboard: Send + 'static {
    fn read(&mut self) -> impl Future<Output = Result<ClipboardItem, ClipboardFailure>> + Send;
    fn write(
        &mut self,
        item: ClipboardItem,
    ) -> impl Future<Output = Result<(), ClipboardFailure>> + Send;
}

pub trait Consent: Send + 'static {
    fn ask(&mut self, name: &str) -> impl Future<Output = Result<Decision, EntryFailure>> + Send;
    fn show_sharing(&mut self, viewers: usize) -> impl Future<Output = ()> + Send;
    fn stopped(&mut self) -> impl Future<Output = ()> + Send;
}

pub trait Video: Send + 'static {
    fn codecs(&self) -> &[VideoCodec];
    fn encode(
        &mut self,
        codec: VideoCodec,
        image: &Image,
        key: bool,
        mbps: Option<u32>,
    ) -> Result<Vec<u8>, CaptureFailure>;
}

#[derive(Debug)]
pub struct Parts<S: Source> {
    pub observer: S::Observer,
    pub capture: S::Capture,
    pub input: S::Input,
    pub clipboard: S::Clipboard,
    pub consent: S::Consent,
}

pub trait Source: Sized + 'static {
    type Observer: Observer;
    type Capture: Capture;
    type Input: Input;
    type Clipboard: Clipboard;
    type Consent: Consent;

    fn open(
        context: &HelperContext,
    ) -> impl Future<Output = Result<Parts<Self>, EntryFailure>> + Send;
}

pub trait Desktop: Source {
    type Video: Video;

    fn video() -> Self::Video;
}
