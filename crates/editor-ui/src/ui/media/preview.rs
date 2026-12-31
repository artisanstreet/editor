use std::{
    num::NonZeroUsize,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use web_time::Instant;

use crate::ui::rich::media::image_compare::{
    ImageCompare,
    view::{Action as CompareAction, CompareState, ComparisonLayout},
};
use aqua::images::ImageHandle;
use aqua_core::{InputEvent, Key, NamedKey, PointerButton, Size};
use aqua_ui::{
    element::{Container, Element, Media},
    input::{EventPhase, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
};

use super::{
    image::{ImageError, ImageLoader, Images, cache_key, sized_by_forge},
    source::{MediaFetcher, MediaSource},
};
use crate::ui::{
    kit::{
        Button, ButtonSize, ButtonTone, Finish, IconButton, IconButtonSize, Media as MediaKind,
        Space, Spaced, Surface, TextRole,
    },
    motion::MotionCurve,
    theme::ArtisanTheme,
};
use artisan_api::{BlobHash, ImageSize};
use editor_core::host::{BlobImage, BlobImages};
use editor_core::{Core, HostId, HostInstance};

pub(crate) fn frame_button(
    theme: &ArtisanTheme,
    id: &str,
    icon: editor_assets::AssetId,
    label: &str,
    right: Space,
    activate: impl Fn() + 'static,
) -> Element {
    Container::new()
        .style(Style::new().absolute_at(None, Some(Space::S12.px()), Some(right.px()), None))
        .child(
            IconButton::new(
                id.to_owned(),
                *theme,
                icon,
                label.to_owned(),
                IconButtonSize::Lg,
                Finish::Floating(crate::ui::kit::Underlay::Frame),
            )
            .within(FRAME)
            .on_activate(move |_| activate())
            .build_with_glyph(
                crate::ui::kit::IconSize::Lg.glyph(icon, theme.colors.text.to_reference_paint()),
            ),
        )
        .build()
}

const FRAME: Surface = Surface::Media(MediaKind::Frame);

static NEXT_WAITER: AtomicU64 = AtomicU64::new(1 << 62);

#[derive(Debug, Clone)]
pub struct OpenPreview {
    pub fetcher: MediaFetcher,
    pub(crate) subject: Subject,
    pub(crate) opener_key: String,
}

#[derive(Clone)]
pub(crate) enum Subject {
    #[cfg(not(target_arch = "wasm32"))]
    Video(super::video::Video),
    Gallery {
        sources: Vec<MediaSource>,
        index: usize,
        image: ImageHandle,
    },
    Comparison {
        model: Rc<ImageCompare>,
        state: Rc<std::cell::RefCell<CompareState>>,
        invalidate: Rc<dyn Fn()>,
    },
}

impl std::fmt::Debug for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Video(_) => f.write_str("Video"),
            Self::Gallery { .. } => f.write_str("Gallery"),
            Self::Comparison { .. } => f.write_str("Comparison"),
        }
    }
}

struct FullComparison {
    model: Rc<ImageCompare>,
    state: CompareState,
    invalidate: Rc<dyn Fn()>,
}

impl Drop for FullComparison {
    fn drop(&mut self) {
        (self.invalidate)();
    }
}

#[derive(Debug, Clone)]
pub enum Effect {
    Open(OpenPreview),
    ShowCopyMenu(crate::ui::rich::actions::ShowCopyMenu),
    Clipboard(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Compare(CompareAction),
    Close,
    Navigate(bool),
    Press {
        at: aqua_core::Point,
        picture: bool,
    },
    Drag {
        at: aqua_core::Point,
        viewport: Size,
    },
    Release {
        at: aqua_core::Point,
    },
    Cancel,
    Zoom {
        at: aqua_core::Point,
        factor: f32,
        viewport: Size,
    },
    CycleFocus(bool),
    Retry,
}

#[derive(Clone, Copy)]
enum Press {
    Backdrop {
        at: aqua_core::Point,
    },
    Picture {
        at: aqua_core::Point,
        pan: aqua_core::Point,
    },
}

const MAX_ZOOM: f32 = 8.0;
const ZOOM_PER_NOTCH: f32 = 1.2;
const NOTCH: f32 = 16.0;

fn wheel_zoom(delta: f32) -> f32 {
    ZOOM_PER_NOTCH.powf(-delta / NOTCH)
}
const CLICK_SLOP: f32 = 8.0;
const FADE_SECONDS: f32 = 0.25;

enum Content {
    Local,
    Blob {
        hash: BlobHash,
        images: BlobImages,
    },
    Gallery {
        fetcher: MediaFetcher,
        loader: Images,
        sources: Vec<MediaSource>,
        index: usize,
    },
}

enum Picture {
    #[cfg(not(target_arch = "wasm32"))]
    Video(super::video::Video),
    Comparison(Box<FullComparison>),
    Loading,
    Upgrading(ImageHandle),
    Settled(ImageHandle),
    Failed(ImageError),
}

impl Picture {
    const fn image(&self) -> Option<&ImageHandle> {
        match self {
            Self::Upgrading(image) | Self::Settled(image) => Some(image),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Video(_) => None,
            Self::Comparison(_) | Self::Loading | Self::Failed(_) => None,
        }
    }

    const fn failure(&self) -> Option<&ImageError> {
        match self {
            Self::Failed(error) => Some(error),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Video(_) => None,
            Self::Comparison(_) | Self::Loading | Self::Upgrading(_) | Self::Settled(_) => None,
        }
    }
}

pub struct Preview {
    generation: u64,
    opener_key: Option<String>,
    host: HostId,
    instance: HostInstance,
    content: Content,
    picture: Picture,
    outgoing: Option<(ImageHandle, Instant, bool)>,
    started: Instant,
    slide_started: Option<Instant>,
    closing: Option<Instant>,
    forward: bool,
    press: Option<Press>,
    swipe_offset: f32,
    zoom: f32,
    pan: aqua_core::Point,
    waiter: u64,
    wake: aqua::mailbox::Mailbox<()>,
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preview").finish_non_exhaustive()
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Picture::Video(video) = &self.picture {
            video.collapse();
        }
        match &self.content {
            Content::Local => {}
            Content::Blob { hash, images } => images.release_original(hash),
            Content::Gallery {
                fetcher,
                loader,
                sources,
                index,
            } => loader.release(
                fetcher,
                &sources[*index],
                &format!("image-{index}"),
                ImageSize::Original,
                self.waiter,
            ),
        }
    }
}

impl Preview {
    #[expect(
        clippy::too_many_arguments,
        reason = "a preview starts from its host, fetcher, loader, sources, index, image and clock"
    )]
    fn new(
        generation: u64,
        host: HostId,
        instance: HostInstance,
        fetcher: MediaFetcher,
        loader: Images,
        sources: Vec<MediaSource>,
        index: usize,
        image: ImageHandle,
        now: Instant,
    ) -> Option<Self> {
        (index < sources.len()).then(|| {
            let picture = if sized_by_forge(&sources[index]) {
                Picture::Upgrading(image)
            } else {
                Picture::Settled(image)
            };
            Self::opened(
                generation,
                None,
                host,
                instance,
                Content::Gallery {
                    fetcher,
                    loader,
                    sources,
                    index,
                },
                picture,
                now,
            )
        })
    }

    pub fn from_ready(
        generation: u64,
        host: HostId,
        instance: HostInstance,
        image: ImageHandle,
        opener_key: String,
        now: Instant,
    ) -> Self {
        Self::opened(
            generation,
            Some(opener_key),
            host,
            instance,
            Content::Local,
            Picture::Settled(image),
            now,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a blob preview starts from its host, blob, cache facade, shown image, opener and clock"
    )]
    pub fn from_blob(
        generation: u64,
        host: HostId,
        instance: HostInstance,
        hash: BlobHash,
        images: BlobImages,
        image: ImageHandle,
        opener_key: String,
        now: Instant,
    ) -> Self {
        Self::opened(
            generation,
            Some(opener_key),
            host,
            instance,
            Content::Blob { hash, images },
            Picture::Upgrading(image),
            now,
        )
    }

    fn opened(
        generation: u64,
        opener_key: Option<String>,
        host: HostId,
        instance: HostInstance,
        content: Content,
        picture: Picture,
        now: Instant,
    ) -> Self {
        Self {
            generation,
            opener_key,
            host,
            instance,
            content,
            picture,
            outgoing: None,
            started: now,
            slide_started: None,
            closing: None,
            forward: true,
            press: None,
            swipe_offset: 0.0,
            zoom: 1.0,
            pan: aqua_core::Point { x: 0.0, y: 0.0 },
            waiter: NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
            wake: aqua::mailbox::Mailbox::new(NonZeroUsize::MIN),
        }
    }

    fn gallery_count(&self) -> usize {
        match &self.content {
            Content::Local | Content::Blob { .. } => 1,
            Content::Gallery { sources, .. } => sources.len(),
        }
    }

    fn gallery_index(&self) -> usize {
        match &self.content {
            Content::Local | Content::Blob { .. } => 0,
            Content::Gallery { index, .. } => *index,
        }
    }

    pub fn from_request(
        generation: u64,
        host: HostId,
        instance: HostInstance,
        loader: Images,
        request: OpenPreview,
        now: Instant,
    ) -> Option<Self> {
        let mut preview = match request.subject {
            #[cfg(not(target_arch = "wasm32"))]
            Subject::Video(video) => Self::opened(
                generation,
                None,
                host,
                instance,
                Content::Local,
                Picture::Video(video.expand()),
                now,
            ),
            Subject::Gallery {
                sources,
                index,
                image,
            } => Self::new(
                generation,
                host,
                instance,
                request.fetcher,
                loader,
                sources,
                index,
                image,
                now,
            )?,
            Subject::Comparison {
                model,
                state,
                invalidate,
            } => {
                let state = state.borrow().expanded(&model);
                Self::opened(
                    generation,
                    None,
                    host,
                    instance,
                    Content::Local,
                    Picture::Comparison(Box::new(FullComparison {
                        model,
                        state,
                        invalidate,
                    })),
                    now,
                )
            }
        };
        preview.opener_key = Some(request.opener_key);
        Some(preview)
    }

    pub fn opener_key(&self) -> Option<&str> {
        self.opener_key.as_deref()
    }

    pub fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        if let Picture::Comparison(full) = &self.picture {
            full.state.wake_mailbox()
        } else {
            &self.wake
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_live(&self, core: &Core) -> bool {
        core.host_if_instance(&self.host, self.instance).is_some()
    }

    pub fn refresh(&mut self, core: &Core) -> bool {
        self.wake.drain();
        if !self.is_live(core)
            || self.closing.is_some()
            || matches!(self.picture, Picture::Settled(_) | Picture::Failed(_))
        {
            return false;
        }
        if let Picture::Comparison(full) = &mut self.picture {
            return full.state.refresh();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Picture::Video(video) = &self.picture {
            return video.refresh();
        }
        let shown = self.picture.image().cloned();
        let next = match &self.content {
            Content::Local => shown.map(Picture::Settled),
            Content::Blob { hash, images } => match images.take_original(hash) {
                Some(BlobImage::Loading) => None,
                Some(BlobImage::Ready(original)) => Some(Picture::Settled((*original).clone())),
                Some(BlobImage::Failed(error)) => {
                    tracing::debug!(image = %hash, %error, "the viewer keeps the display copy");
                    shown.map(Picture::Settled)
                }
                None => shown.map(Picture::Settled),
            },
            Content::Gallery {
                fetcher,
                loader,
                sources,
                index,
            } => {
                let wake = crate::ui::media::wake_on(&self.wake);
                match loader.request(
                    fetcher,
                    &sources[*index],
                    &format!("image-{index}"),
                    ImageSize::Original,
                    self.waiter,
                    wake,
                ) {
                    Some(Ok(original)) => Some(Picture::Settled(original)),
                    Some(Err(error)) => {
                        Some(shown.map_or(Picture::Failed(error), Picture::Settled))
                    }
                    None => None,
                }
            }
        };
        match next {
            Some(next) => {
                self.picture = next;
                true
            }
            None => false,
        }
    }

    pub fn dispatch(
        &mut self,
        generation: u64,
        action: Action,
        core: &Core,
        now: Instant,
        reduced_motion: bool,
    ) -> bool {
        if generation != self.generation || !self.is_live(core) || self.closing.is_some() {
            return false;
        }
        match action {
            Action::Compare(event) => match &mut self.picture {
                #[cfg(not(target_arch = "wasm32"))]
                Picture::Video(_) => false,
                Picture::Comparison(full) => {
                    if matches!(event, CompareAction::Press(_)) {
                        self.press = None;
                    }
                    full.state.dispatch(event)
                }
                Picture::Loading
                | Picture::Settled(_)
                | Picture::Upgrading(_)
                | Picture::Failed(_) => false,
            },
            Action::Close => {
                self.closing = Some(now);
                true
            }
            Action::Navigate(forward) => self.navigate(forward, now, reduced_motion),
            Action::Cancel => {
                self.press = None;
                std::mem::replace(&mut self.swipe_offset, 0.0).to_bits() != 0.0_f32.to_bits()
            }
            Action::Press { at, picture } => {
                self.press = Some(if picture {
                    Press::Picture { at, pan: self.pan }
                } else {
                    Press::Backdrop { at }
                });
                self.swipe_offset = 0.0;
                false
            }
            Action::Drag { at, viewport } => match self.press {
                Some(Press::Picture { at: start, pan }) if self.zoom > 1.0 => {
                    let next = self.clamped(
                        aqua_core::Point {
                            x: pan.x + at.x - start.x,
                            y: pan.y + at.y - start.y,
                        },
                        viewport,
                    );
                    std::mem::replace(&mut self.pan, next) != next
                }
                Some(Press::Picture { at: start, .. }) if self.gallery_count() > 1 => {
                    let offset = at.x - start.x;
                    std::mem::replace(&mut self.swipe_offset, offset).to_bits() != offset.to_bits()
                }
                Some(Press::Picture { .. } | Press::Backdrop { .. }) | None => false,
            },
            Action::Release { at } => match self.press.take() {
                Some(Press::Backdrop { at: start }) => {
                    let still = (at.x - start.x).abs() <= CLICK_SLOP
                        && (at.y - start.y).abs() <= CLICK_SLOP;
                    if still {
                        self.closing = Some(now);
                    }
                    still
                }
                Some(Press::Picture { at: start, .. }) => {
                    let dx = at.x - start.x;
                    let dy = at.y - start.y;
                    let moved = std::mem::replace(&mut self.swipe_offset, 0.0).to_bits()
                        != 0.0_f32.to_bits();
                    if self.zoom <= 1.0 && dx.abs() >= 48.0 && dx.abs() > dy.abs() * 1.25 {
                        self.navigate(dx < 0.0, now, reduced_motion) || moved
                    } else {
                        moved
                    }
                }
                None => false,
            },
            #[cfg(not(target_arch = "wasm32"))]
            Action::Zoom { .. } if matches!(self.picture, Picture::Video(_)) => false,
            Action::Zoom {
                at,
                factor,
                viewport,
            } => self.zoom_at(at, factor, viewport),
            Action::CycleFocus(_) => false,
            Action::Retry => self.retry(core),
        }
    }

    fn zoom_at(&mut self, at: aqua_core::Point, factor: f32, viewport: Size) -> bool {
        let zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        if zoom.to_bits() == self.zoom.to_bits() {
            return false;
        }
        let ratio = zoom / self.zoom;
        let centre = aqua_core::Point {
            x: viewport.w / 2.0 + self.pan.x,
            y: viewport.h / 2.0 + self.pan.y,
        };
        self.zoom = zoom;
        self.pan = self.clamped(
            aqua_core::Point {
                x: (at.x - centre.x).mul_add(1.0 - ratio, self.pan.x),
                y: (at.y - centre.y).mul_add(1.0 - ratio, self.pan.y),
            },
            viewport,
        );
        true
    }

    fn retry(&mut self, core: &Core) -> bool {
        let Content::Gallery {
            fetcher,
            sources,
            index,
            ..
        } = &self.content
        else {
            return false;
        };
        if !self.picture.failure().is_some_and(ImageError::retryable) {
            return false;
        }
        let key = cache_key(
            fetcher,
            &sources[*index],
            &format!("image-{index}"),
            ImageSize::Original,
        );
        fetcher.resources().forget::<ImageLoader>(&key);
        self.picture = Picture::Loading;
        self.refresh(core);
        true
    }

    fn clamped(&self, pan: aqua_core::Point, viewport: Size) -> aqua_core::Point {
        let (width, height) = self.picture_size(viewport);
        let reach = |picture: f32, room: f32| (picture.mul_add(self.zoom, -room) / 2.0).max(0.0);
        let (x, y) = (reach(width, viewport.w), reach(height, viewport.h));
        aqua_core::Point {
            x: pan.x.clamp(-x, x),
            y: pan.y.clamp(-y, y),
        }
    }

    fn navigate(&mut self, forward: bool, now: Instant, reduced_motion: bool) -> bool {
        let Content::Gallery {
            fetcher,
            loader,
            sources,
            index,
        } = &mut self.content
        else {
            return false;
        };
        let next = if forward {
            index.saturating_add(1).min(sources.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        if next == *index {
            return false;
        }
        loader.release(
            fetcher,
            &sources[*index],
            &format!("image-{index}"),
            ImageSize::Original,
            self.waiter,
        );
        *index = next;
        self.forward = forward;
        self.zoom = 1.0;
        self.pan = aqua_core::Point { x: 0.0, y: 0.0 };
        let previous = std::mem::replace(&mut self.picture, Picture::Loading);
        self.outgoing = if reduced_motion {
            None
        } else {
            previous.image().cloned().map(|image| (image, now, forward))
        };
        self.slide_started = Some(now);
        true
    }

    pub fn advance(&mut self, now: Instant, reduced_motion: bool) {
        if self.outgoing.as_ref().is_some_and(|(_, started, _)| {
            reduced_motion || now.saturating_duration_since(*started) >= Duration::from_millis(250)
        }) {
            self.outgoing = None;
        }
        if self.slide_started.is_some_and(|started| {
            reduced_motion || now.saturating_duration_since(started) >= Duration::from_millis(250)
        }) {
            self.slide_started = None;
        }
    }

    pub fn finished(&self, now: Instant, reduced_motion: bool) -> bool {
        self.closing.is_some_and(|start| {
            reduced_motion || now.saturating_duration_since(start) >= Duration::from_millis(250)
        })
    }

    pub fn animating(&self, now: Instant, reduced_motion: bool) -> bool {
        !reduced_motion
            && (self.closing.is_some_and(|start| {
                now.saturating_duration_since(start) < Duration::from_millis(250)
            }) || now.saturating_duration_since(self.started) < Duration::from_millis(250)
                || self.outgoing.as_ref().is_some_and(|(_, start, _)| {
                    now.saturating_duration_since(*start) < Duration::from_millis(250)
                }))
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "image dimensions are bounded by the decoder"
    )]
    fn picture_size(&self, viewport: Size) -> (f32, f32) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Picture::Video(video) = &self.picture {
            let aspect = video.aspect();
            let width = (viewport.w - 64.0)
                .min((viewport.h - 112.0) * aspect)
                .max(1.0);
            return (width, width / aspect);
        }
        if let Picture::Comparison(full) = &self.picture {
            let aspect = full.state.aspect(&full.model);
            let width = (viewport.w - 32.0)
                .min((viewport.h - 112.0) * aspect)
                .max(1.0);
            return (width, width / aspect);
        }
        let Some(image) = self.picture.image() else {
            return ((viewport.w - 112.0).clamp(1.0, 320.0), 180.0);
        };
        let aqua::images::ImageStatus::Ready { width, height } = image.status() else {
            return ((viewport.w - 112.0).clamp(1.0, 320.0), 180.0);
        };
        let width = width.max(1) as f32;
        let height = height.max(1) as f32;
        let scale = ((viewport.w - 112.0).clamp(1.0, 960.0) / width)
            .min((viewport.h - 112.0).clamp(1.0, 720.0) / height)
            .min(1.0);
        (width * scale, height * scale)
    }

    #[must_use]
    pub fn presence(&self, now: Instant, reduced_motion: bool) -> f32 {
        if reduced_motion {
            1.0
        } else if let Some(closing) = self.closing {
            1.0 - faded(now, closing)
        } else {
            faded(now, self.started)
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one preview view across its image, controls and load states"
    )]
    pub fn view(
        &self,
        theme: &ArtisanTheme,
        viewport: Size,
        now: Instant,
        reduced_motion: bool,
        emit: Rc<dyn Fn(u64, Action)>,
    ) -> Element {
        let generation = self.generation;
        let emit: Rc<dyn Fn(Action)> = Rc::new(move |action| emit(generation, action));
        let (fitted_width, fitted_height) = self.picture_size(viewport);
        let (width, height) = (fitted_width * self.zoom, fitted_height * self.zoom);
        let pan = self.clamped(self.pan, viewport);
        let left = (viewport.w - width) / 2.0 + pan.x + self.swipe_offset;
        let top = (viewport.h - height) / 2.0 + pan.y;
        let progress = |since| faded(now, since);
        let presence = self.presence(now, reduced_motion);
        let close = Rc::clone(&emit);
        let scale = 0.04_f32.mul_add(presence, 0.96);
        let transform = aqua_core::Transform2D {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: scale,
            tx: (1.0 - scale) * width / 2.0,
            ty: (1.0 - scale) * height / 2.0,
        };
        let slide = self
            .slide_started
            .filter(|_| !reduced_motion)
            .map_or(1.0, progress);
        let comparing = matches!(self.picture, Picture::Comparison(_));
        let (stage_width, stage_height, stage_left, stage_top) = if comparing {
            (
                width.min(viewport.w),
                height.min(viewport.h),
                left.max(0.0),
                top.max(0.0),
            )
        } else {
            (width, height, left, top)
        };
        let mut stage = Container::new()
            .width(stage_width)
            .height(stage_height)
            .style(
                Style::new()
                    .absolute_at(Some(stage_left), Some(stage_top), None, None)
                    .transform(transform),
            );
        stage = stage.child(match &self.picture {
            #[cfg(not(target_arch = "wasm32"))]
            Picture::Video(video) => {
                let collapse = Rc::clone(&emit);
                video.expanded(
                    theme,
                    width,
                    height,
                    Rc::new(move || collapse(Action::Close)),
                )
            }
            Picture::Comparison(full) => {
                let comparison = Rc::clone(&emit);
                full.state
                    .slider(
                        theme,
                        "image-preview-compare",
                        ComparisonLayout {
                            frame: Size::new(stage_width, stage_height),
                            image: aqua_core::Rect {
                                x: left - stage_left,
                                y: top - stage_top,
                                w: width,
                                h: height,
                            },
                            zoomed: self.zoom > 1.0,
                        },
                        &full.model,
                        Rc::new(move |event| comparison(Action::Compare(event))),
                    )
                    .debug_selector(crate::ui::preferences::ZOOMS_ITS_OWN_CONTENT)
            }
            Picture::Settled(image) | Picture::Upgrading(image) => sliding_image(
                image,
                width,
                height,
                slide,
                8.0 * if self.forward { 1.0 } else { -1.0 } * (1.0 - slide),
            ),
            Picture::Failed(_) | Picture::Loading => Container::new()
                .width(width)
                .height(height)
                .style(
                    Style::new()
                        .align(aqua_ui::AlignItems::CENTER)
                        .justify(aqua_ui::JustifyContent::CENTER),
                )
                .layout("column")
                .spaced(Space::S8)
                .child(
                    TextRole::Label
                        .text(
                            theme,
                            self.picture
                                .failure()
                                .map_or("Loading image…", ImageError::summary),
                        )
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .build(),
                )
                .children(
                    self.picture
                        .failure()
                        .filter(|error| error.retryable())
                        .map(|_| {
                            let retry = Rc::clone(&emit);
                            Button::text(
                                "image-preview-retry",
                                *theme,
                                ButtonTone::Neutral,
                                "Try again",
                            )
                            .size(ButtonSize::Sm)
                            .on_activate(move |_| retry(Action::Retry))
                            .build()
                        }),
                )
                .build(),
        });
        if let Some((image, started, forward)) = &self.outgoing {
            let outgoing = if reduced_motion {
                1.0
            } else {
                progress(*started)
            };
            if outgoing < 1.0 {
                stage = stage.child(sliding_image(
                    image,
                    width,
                    height,
                    1.0 - outgoing,
                    8.0 * if *forward { -1.0 } else { 1.0 } * outgoing,
                ));
            }
        }
        let pressing = Rc::clone(&emit);
        #[cfg(not(target_arch = "wasm32"))]
        let video = matches!(self.picture, Picture::Video(_));
        #[cfg(target_arch = "wasm32")]
        let video = false;
        let stage = track(
            stage
                .build()
                .with_key("image-preview-stage")
                .debug_selector(crate::ui::preferences::ZOOMS_ITS_OWN_CONTENT)
                .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
                    if video {
                        return InputResponse {
                            stop_propagation: true,
                            ..InputResponse::default()
                        };
                    }
                    let primary = if let RoutedInput::Native(InputEvent::PointerDown(
                        pointer,
                        PointerButton::Primary,
                    )) = &event.input
                    {
                        pressing(Action::Press {
                            at: pointer.position,
                            picture: true,
                        });
                        true
                    } else {
                        false
                    };
                    InputResponse {
                        stop_propagation: true,
                        pointer_capture: if primary {
                            aqua_ui::input::CaptureRequest::Capture
                        } else {
                            aqua_ui::input::CaptureRequest::None
                        },
                        ..InputResponse::default()
                    }
                }),
            &emit,
            viewport,
        );
        let close_button = frame_button(
            theme,
            "image-preview-close",
            editor_assets::AssetId::TABLER_X,
            "Close preview",
            Space::S24,
            move || close(Action::Close),
        );
        let backdrop = Rc::clone(&emit);
        let pinching = Rc::clone(&emit);
        let zooming = Rc::clone(&emit);
        let keys = Rc::clone(&emit);
        let mut root = Container::new()
            .width(viewport.w)
            .height(viewport.h)
            .opacity(presence)
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), None, None)
                    .flex_shrink(0.0)
                    .focus_ring(0.0, aqua_core::Oklch::TRANSPARENT),
            )
            .child(stage)
            .child(close_button);
        if self.gallery_count() > 1 {
            for forward in [false, true] {
                let nav = Rc::clone(&emit);
                let nav_size = IconButtonSize::Lg;
                let button = IconButton::new(
                    if forward {
                        "image-preview-next"
                    } else {
                        "image-preview-previous"
                    },
                    *theme,
                    if forward {
                        editor_assets::AssetId::TABLER_CHEVRON_RIGHT
                    } else {
                        editor_assets::AssetId::TABLER_CHEVRON_LEFT
                    },
                    if forward {
                        "Next image"
                    } else {
                        "Previous image"
                    },
                    nav_size,
                    Finish::Floating(crate::ui::kit::Underlay::Frame),
                )
                .disabled(if forward {
                    self.gallery_index() + 1 == self.gallery_count()
                } else {
                    self.gallery_index() == 0
                })
                .on_activate(move |_| nav(Action::Navigate(forward)))
                .build();
                root = root.child(
                    Container::new()
                        .style(Style::new().absolute_at(
                            if forward { None } else { Some(Space::S8.px()) },
                            Some((viewport.h - nav_size.edge()) / 2.0),
                            forward.then(|| Space::S8.px()),
                            None,
                        ))
                        .child(button)
                        .build(),
                );
            }
            root = root.child(
                Container::new()
                    .width(Length::Pct(100.0))
                    .style(
                        Style::new()
                            .absolute_at(Some(0.0), None, None, Some(Space::S12.px()))
                            .justify(aqua_ui::JustifyContent::CENTER),
                    )
                    .child(
                        TextRole::Caption
                            .text(
                                theme,
                                format!("{} / {}", self.gallery_index() + 1, self.gallery_count()),
                            )
                            .hsl_color(theme.colors.text_muted.to_reference_text_color())
                            .build(),
                    )
                    .build(),
            );
        }
        track(
            root.build()
                .with_key("image-preview")
                .role(aqua_core::Role::Dialog)
                .aria_label(if video {
                    "Video preview"
                } else {
                    "Image preview"
                })
                .focusable(true)
                .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
                    if let RoutedInput::Native(InputEvent::PointerDown(
                        pointer,
                        PointerButton::Primary,
                    )) = &event.input
                        && event.target == event.current_target
                    {
                        backdrop(Action::Press {
                            at: pointer.position,
                            picture: false,
                        });
                        return InputResponse {
                            pointer_capture: aqua_ui::input::CaptureRequest::Capture,
                            ..InputResponse::default()
                        };
                    }
                    InputResponse::default()
                })
                .on_input(
                    InputKind::Gesture,
                    EventPhase::Bubble,
                    crate::ui::preferences::magnify(move |at, factor| {
                        pinching(Action::Zoom {
                            at,
                            factor,
                            viewport,
                        });
                    }),
                )
                .on_input(InputKind::Scroll, EventPhase::Bubble, move |event| {
                    if let RoutedInput::Native(InputEvent::Scroll { delta, .. }) = &event.input
                        && let Some(at) = event.local_position
                    {
                        zooming(Action::Zoom {
                            at,
                            factor: wheel_zoom(delta.logical().y),
                            viewport,
                        });
                    }
                    InputResponse {
                        stop_propagation: true,
                        ..InputResponse::handled()
                    }
                }),
            &emit,
            viewport,
        )
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            if let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input {
                let action = match key.key {
                    Key::Named(NamedKey::Escape) => Some(Action::Close),
                    Key::Named(
                        NamedKey::Left
                        | NamedKey::Right
                        | NamedKey::Up
                        | NamedKey::Down
                        | NamedKey::Home
                        | NamedKey::End,
                    ) if comparing => Some(Action::Compare(CompareAction::Key {
                        key: key.key,
                        shift: key.modifiers.contains(aqua_core::Modifiers::SHIFT),
                    })),
                    Key::Named(NamedKey::Left) => Some(Action::Navigate(false)),
                    Key::Named(NamedKey::Right) => Some(Action::Navigate(true)),
                    Key::Named(NamedKey::Tab) => Some(Action::CycleFocus(
                        key.modifiers.contains(aqua_core::Modifiers::SHIFT),
                    )),
                    Key::Char(_) | Key::Named(_) => None,
                };
                if let Some(action) = action {
                    keys(action);
                    return InputResponse {
                        stop_propagation: true,
                        ..InputResponse::handled()
                    };
                }
            }
            InputResponse::default()
        })
    }
}

fn faded(now: Instant, since: Instant) -> f32 {
    MotionCurve::SmoothOut.sample_f32(f64::from(
        (now.saturating_duration_since(since).as_secs_f32() / FADE_SECONDS).min(1.0),
    ))
}

fn track(element: Element, emit: &Rc<dyn Fn(Action)>, viewport: Size) -> Element {
    let dragging = Rc::clone(emit);
    let releasing = Rc::clone(emit);
    let cancel = Rc::clone(emit);
    element
        .on_input(InputKind::PointerCancel, EventPhase::Bubble, move |_| {
            cancel(Action::Cancel);
            InputResponse {
                stop_propagation: true,
                ..InputResponse::default()
            }
        })
        .on_input(InputKind::PointerMove, EventPhase::Bubble, move |event| {
            if let RoutedInput::Native(InputEvent::PointerMove(pointer)) = &event.input {
                dragging(Action::Drag {
                    at: pointer.position,
                    viewport,
                });
            }
            InputResponse {
                stop_propagation: true,
                ..InputResponse::default()
            }
        })
        .on_input(InputKind::PointerUp, EventPhase::Bubble, move |event| {
            if let RoutedInput::Native(InputEvent::PointerUp(pointer, PointerButton::Primary)) =
                &event.input
            {
                releasing(Action::Release {
                    at: pointer.position,
                });
            }
            InputResponse {
                stop_propagation: true,
                pointer_capture: aqua_ui::input::CaptureRequest::Release,
                ..InputResponse::default()
            }
        })
}

#[cfg(all(test, feature = "test-support"))]
#[path = "../../../tests/ui/media/preview.rs"]
mod tests;

fn sliding_image(image: &ImageHandle, width: f32, height: f32, shown: f32, offset: f32) -> Element {
    Container::new()
        .width(width)
        .height(height)
        .opacity(shown)
        .style(
            Style::new()
                .absolute_at(Some(offset), Some(0.0), None, None)
                .content_blur(3.0 * (1.0 - shown)),
        )
        .child(
            Container::new()
                .width(width)
                .height(height)
                .clip(true)
                .child(
                    Media::new(image.clone())
                        .width(width)
                        .height(height)
                        .fit(aqua_core::image::ImageFit::Contain)
                        .build(),
                )
                .build(),
        )
        .build()
}
