use crate::shared::{
    Action, ClipboardItem,
    platform::{Capture, Clipboard, Consent, Decision, Image, Input, Observer, Sight},
};
use artisan_api::desktop::shared::{
    CaptureFailure, ClipboardFailure, DisplayId, Displays, EntryFailure, InputFailure,
};

#[derive(Debug)]
pub enum Any<A, B, C, D, E> {
    Drm(A),
    Portal(B),
    Wlroots(C),
    Hyprland(D),
    X11(E),
}

impl<A: Observer, B: Observer, C: Observer, D: Observer, E: Observer> Observer
    for Any<A, B, C, D, E>
{
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        match self {
            Self::Drm(inner) => inner.next().await,
            Self::Portal(inner) => inner.next().await,
            Self::Wlroots(inner) => inner.next().await,
            Self::Hyprland(inner) => inner.next().await,
            Self::X11(inner) => inner.next().await,
        }
    }
}

impl<A: Capture, B: Capture, C: Capture, D: Capture, E: Capture> Capture for Any<A, B, C, D, E> {
    async fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        match self {
            Self::Drm(inner) => inner.grab(display).await,
            Self::Portal(inner) => inner.grab(display).await,
            Self::Wlroots(inner) => inner.grab(display).await,
            Self::Hyprland(inner) => inner.grab(display).await,
            Self::X11(inner) => inner.grab(display).await,
        }
    }
}

impl<A: Input, B: Input, C: Input, D: Input, E: Input> Input for Any<A, B, C, D, E> {
    async fn apply(&mut self, action: Action, displays: &Displays) -> Result<(), InputFailure> {
        match self {
            Self::Drm(inner) => inner.apply(action, displays).await,
            Self::Portal(inner) => inner.apply(action, displays).await,
            Self::Wlroots(inner) => inner.apply(action, displays).await,
            Self::Hyprland(inner) => inner.apply(action, displays).await,
            Self::X11(inner) => inner.apply(action, displays).await,
        }
    }
}

impl<A: Clipboard, B: Clipboard, C: Clipboard, D: Clipboard, E: Clipboard> Clipboard
    for Any<A, B, C, D, E>
{
    async fn read(&mut self) -> Result<ClipboardItem, ClipboardFailure> {
        match self {
            Self::Drm(inner) => inner.read().await,
            Self::Portal(inner) => inner.read().await,
            Self::Wlroots(inner) => inner.read().await,
            Self::Hyprland(inner) => inner.read().await,
            Self::X11(inner) => inner.read().await,
        }
    }

    async fn write(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        match self {
            Self::Drm(inner) => inner.write(item).await,
            Self::Portal(inner) => inner.write(item).await,
            Self::Wlroots(inner) => inner.write(item).await,
            Self::Hyprland(inner) => inner.write(item).await,
            Self::X11(inner) => inner.write(item).await,
        }
    }
}

impl<A: Consent, B: Consent, C: Consent, D: Consent, E: Consent> Consent for Any<A, B, C, D, E> {
    async fn ask(&mut self, name: &str) -> Result<Decision, EntryFailure> {
        match self {
            Self::Drm(inner) => inner.ask(name).await,
            Self::Portal(inner) => inner.ask(name).await,
            Self::Wlroots(inner) => inner.ask(name).await,
            Self::Hyprland(inner) => inner.ask(name).await,
            Self::X11(inner) => inner.ask(name).await,
        }
    }

    async fn show_sharing(&mut self, viewers: usize) {
        match self {
            Self::Drm(inner) => inner.show_sharing(viewers).await,
            Self::Portal(inner) => inner.show_sharing(viewers).await,
            Self::Wlroots(inner) => inner.show_sharing(viewers).await,
            Self::Hyprland(inner) => inner.show_sharing(viewers).await,
            Self::X11(inner) => inner.show_sharing(viewers).await,
        }
    }

    async fn stopped(&mut self) {
        match self {
            Self::Drm(inner) => inner.stopped().await,
            Self::Portal(inner) => inner.stopped().await,
            Self::Wlroots(inner) => inner.stopped().await,
            Self::Hyprland(inner) => inner.stopped().await,
            Self::X11(inner) => inner.stopped().await,
        }
    }
}
