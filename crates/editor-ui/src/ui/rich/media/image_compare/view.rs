use std::{
    num::NonZeroUsize,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use aqua::images::{ImageHandle, ImageStatus};
use aqua_core::{InputEvent, Key, NamedKey, PointerButton};
use aqua_ui::input::{CaptureRequest, FocusRequest, InputKind, InputResponse, RoutedInput};
use artisan_api::ImageSize;

use super::{ImageCompare, Mode};
use crate::ui::kit::{
    Button, ButtonSize, ButtonTone, IconSize, Media, Space, Spaced, Surface, TextRole,
};
use crate::ui::media::{
    image::{ImageError, ImageLoader, Images, cache_key},
    source::{MediaFailure, MediaFetcher, MediaLoadError, MediaSource},
};

static NEXT_WAITER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Side {
    Before,
    After,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    NeedsConsent,
    Invalid,
    Fetch(MediaFailure),
    Undecodable,
    TooLarge,
}

impl Failure {
    fn of(error: ImageError) -> Self {
        match error {
            ImageError::NeedsConsent => Self::NeedsConsent,
            ImageError::Load(MediaLoadError::Invalid) => Self::Invalid,
            ImageError::Load(MediaLoadError::Fetch(error)) => Self::Fetch(error),
            ImageError::Load(MediaLoadError::TooLarge) => Self::TooLarge,
            ImageError::Decode => Self::Undecodable,
        }
    }

    const fn retryable(&self) -> bool {
        matches!(self, Self::Fetch(_) | Self::Undecodable)
    }

    fn title(&self) -> &'static str {
        match self {
            Self::NeedsConsent => "Remote image",
            Self::Invalid => "Not a valid image path",
            Self::Fetch(MediaFailure::Missing) => "File not found",
            Self::Fetch(MediaFailure::ForgeUnreachable(_)) => "Forge didn't answer",
            Self::Fetch(MediaFailure::ServerUnreachable(_)) => "The image's server didn't answer",
            Self::Fetch(MediaFailure::Unreadable(_)) => "Couldn't read the file",
            Self::Undecodable => "Not a supported image",
            Self::TooLarge => "Too large to preview",
        }
    }
}

enum ImageState {
    Loading,
    Decoding(ImageHandle, ImageSize),
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Mode(usize),
    Press { x: f32, width: f32, clicks: usize },
    Move { x: f32, width: f32 },
    Release,
    Key { key: Key, shift: bool },
    Split(f32),
    Retry(Side),
}

#[derive(Clone)]
struct Interaction {
    mode: Mode,
    split: f32,
    showing_after: bool,
    consent: bool,
    before: String,
    after: String,
    emit: Rc<dyn Fn(Action)>,
}

pub(crate) struct CompareState {
    mode: Mode,
    split: f32,
    showing_after: bool,
    dragging: bool,
    before: MediaSource,
    after: MediaSource,
    fetcher: MediaFetcher,
    loader: Images,
    size: ImageSize,
    images: [ImageState; 2],
    observed: [Option<ImageStatus>; 2],
    waiters: [u64; 2],
    wake: aqua::mailbox::Mailbox<()>,
}

impl CompareState {
    pub(crate) fn new(
        model: &ImageCompare,
        fetcher: MediaFetcher,
        loader: Images,
        size: ImageSize,
    ) -> Self {
        let mut state = Self {
            mode: model.mode,
            split: 0.5,
            showing_after: false,
            dragging: false,
            before: model.before.src.clone(),
            after: model.after.src.clone(),
            fetcher,
            loader,
            size,
            images: [ImageState::Loading, ImageState::Loading],
            observed: [None, None],
            waiters: [
                NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
                NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
            ],
            wake: aqua::mailbox::Mailbox::new(NonZeroUsize::MIN),
        };
        state.refresh();
        state
    }

    pub(crate) fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        &self.wake
    }

    fn index(side: Side) -> usize {
        match side {
            Side::Before => 0,
            Side::After => 1,
        }
    }

    const fn part(side: Side) -> &'static str {
        match side {
            Side::Before => "before",
            Side::After => "after",
        }
    }

    fn source(&self, side: Side) -> &MediaSource {
        match side {
            Side::Before => &self.before,
            Side::After => &self.after,
        }
    }

    fn failure(&self, side: Side) -> Option<Failure> {
        match &self.images[Self::index(side)] {
            ImageState::Loading => None,
            ImageState::Failed(failure) => Some(failure.clone()),
            ImageState::Decoding(image, _) => match image.status() {
                ImageStatus::Ready { .. } | ImageStatus::Pending => None,
                ImageStatus::Failed(_) | ImageStatus::Cancelled => Some(Failure::Undecodable),
            },
        }
    }

    fn retry(&mut self, side: Side) -> bool {
        if !self.failure(side).as_ref().is_some_and(Failure::retryable) {
            return false;
        }
        let key = cache_key(
            &self.fetcher,
            self.source(side),
            Self::part(side),
            self.size,
        );
        self.fetcher.resources().forget::<ImageLoader>(&key);
        let index = Self::index(side);
        self.images[index] = ImageState::Loading;
        self.observed[index] = None;
        self.refresh();
        true
    }

    pub(crate) fn resize(&mut self, size: ImageSize) -> bool {
        if self.size.covers(size) {
            return false;
        }
        for side in [Side::Before, Side::After] {
            let source = self.source(side);
            let outgrown = cache_key(&self.fetcher, source, Self::part(side), self.size);
            if outgrown != cache_key(&self.fetcher, source, Self::part(side), size) {
                self.fetcher.resources().forget::<ImageLoader>(&outgrown);
            }
        }
        self.size = size;
        self.refresh()
    }

    pub(crate) fn refresh(&mut self) -> bool {
        self.wake.drain();
        let mut changed = false;
        for side in [Side::Before, Side::After] {
            let index = Self::index(side);
            match &self.images[index] {
                ImageState::Decoding(image, asked) if asked.covers(self.size) => {
                    let status = Some(image.status());
                    if self.observed[index] != status {
                        self.observed[index] = status;
                        changed = true;
                    }
                    continue;
                }
                ImageState::Failed(
                    Failure::Invalid | Failure::Fetch(_) | Failure::Undecodable | Failure::TooLarge,
                ) => continue,
                ImageState::Decoding(..)
                | ImageState::Loading
                | ImageState::Failed(Failure::NeedsConsent) => {}
            }
            let source = match side {
                Side::Before => &self.before,
                Side::After => &self.after,
            };
            let wake = crate::ui::media::wake_on(&self.wake);
            let part = Self::part(side);
            let result = self.loader.request(
                &self.fetcher,
                source,
                part,
                self.size,
                self.waiters[index],
                wake,
            );
            let next = match (result, &self.images[index]) {
                (None, ImageState::Decoding(shown, asked)) => {
                    ImageState::Decoding(shown.clone(), *asked)
                }
                (Some(Err(_)), ImageState::Decoding(shown, _)) => {
                    ImageState::Decoding(shown.clone(), self.size)
                }
                (None, ImageState::Loading | ImageState::Failed(_)) => ImageState::Loading,
                (Some(Ok(image)), _) => ImageState::Decoding(image, self.size),
                (Some(Err(error)), ImageState::Loading | ImageState::Failed(_)) => {
                    ImageState::Failed(Failure::of(error))
                }
            };
            let same = match (&self.images[index], &next) {
                (ImageState::Loading, ImageState::Loading) => true,
                (ImageState::Failed(a), ImageState::Failed(b)) => a == b,
                (ImageState::Decoding(a, _), ImageState::Decoding(b, _)) => a.id() == b.id(),
                _ => false,
            };
            let status = match &next {
                ImageState::Decoding(image, _) => Some(image.status()),
                ImageState::Loading | ImageState::Failed(_) => None,
            };
            if !same || self.observed[index] != status {
                changed = true;
            }
            self.observed[index] = status;
            self.images[index] = next;
        }
        changed
    }

    pub(crate) fn reconcile(
        &mut self,
        model: &ImageCompare,
        fetcher: MediaFetcher,
        scope_changed: bool,
        size: ImageSize,
    ) -> bool {
        if !scope_changed
            && self.before.raw() == model.before.src.raw()
            && self.after.raw() == model.after.src.raw()
        {
            return false;
        }
        self.before = model.before.src.clone();
        self.after = model.after.src.clone();
        self.fetcher = fetcher;
        if !self.size.covers(size) {
            self.size = size;
        }
        self.images = [ImageState::Loading, ImageState::Loading];
        self.observed = [None, None];
        self.refresh();
        true
    }

    fn set_split(&mut self, split: f32) -> bool {
        let split = split.clamp(0.0, 1.0);
        let moved = (split - self.split).abs() > f32::EPSILON;
        self.split = split;
        moved
    }

    fn follow(&mut self, x: f32, width: f32) -> bool {
        width.is_finite() && width > 0.0 && x.is_finite() && self.set_split(x / width)
    }

    fn waits_for_consent(&self) -> bool {
        self.images
            .iter()
            .any(|image| matches!(image, ImageState::Failed(Failure::NeedsConsent)))
    }

    pub(crate) fn dispatch(&mut self, action: Action) -> bool {
        if self.waits_for_consent()
            && matches!(
                action,
                Action::Press { .. }
                    | Action::Key {
                        key: Key::Char(' ') | Key::Named(NamedKey::Enter),
                        ..
                    }
            )
        {
            self.fetcher.allow_remote();
            self.refresh();
            return true;
        }
        match action {
            Action::Retry(side) => self.retry(side),
            Action::Mode(index) => {
                let Some(mode) = Mode::ALL.get(index).copied() else {
                    return false;
                };
                if self.mode == mode {
                    return false;
                }
                self.mode = mode;
                self.dragging = false;
                true
            }
            Action::Press { x, width, clicks } => match self.mode {
                Mode::SideBySide => false,
                Mode::Toggle => {
                    self.showing_after = !self.showing_after;
                    true
                }
                Mode::Slider | Mode::Blend if clicks >= 2 => self.set_split(0.5),
                Mode::Slider | Mode::Blend => {
                    self.dragging = true;
                    self.follow(x, width);
                    true
                }
            },
            Action::Move { x, width } => self.dragging && self.follow(x, width),
            Action::Release => std::mem::take(&mut self.dragging),
            Action::Split(split) => {
                split.is_finite()
                    && matches!(self.mode, Mode::Slider | Mode::Blend)
                    && self.set_split(split)
            }
            Action::Key { key, shift } => {
                let step = if shift { 0.01 } else { 0.05 };
                match (self.mode, key) {
                    (
                        Mode::Toggle,
                        Key::Char(' ')
                        | Key::Named(NamedKey::Enter | NamedKey::Left | NamedKey::Right),
                    ) => {
                        self.showing_after = !self.showing_after;
                        true
                    }
                    (Mode::Slider | Mode::Blend, Key::Named(NamedKey::Left)) => {
                        self.set_split(self.split - step)
                    }
                    (Mode::Slider | Mode::Blend, Key::Named(NamedKey::Right)) => {
                        self.set_split(self.split + step)
                    }
                    (Mode::Slider | Mode::Blend, Key::Named(NamedKey::Home)) => self.set_split(0.0),
                    (Mode::Slider | Mode::Blend, Key::Named(NamedKey::End)) => self.set_split(1.0),
                    _ => false,
                }
            }
        }
    }
}

impl CompareState {
    #[expect(
        clippy::too_many_lines,
        reason = "one comparison view: both sides, the divider, mode switch and failures"
    )]
    pub(crate) fn view(
        &self,
        model: &ImageCompare,
        theme: &crate::ui::theme::ArtisanTheme,
        id: &str,
        available_width: f32,
        emit: Rc<dyn Fn(Action)>,
    ) -> Result<aqua_ui::element::Element, &'static str> {
        use crate::ui::segmented_control::{Segment, SegmentedControl};
        use aqua_ui::{
            AlignItems,
            element::Container,
            style::{Length, Style},
        };
        if !available_width.is_finite() || available_width <= 0.0 {
            return Err("Image comparison needs its measured content width.");
        }
        let (aspect, max_width) = frame_size(&self.images, model.hint);
        let before_label = model.before.label_or("Before");
        let after_label = model.after.label_or("After");
        let view = if self.mode == Mode::SideBySide {
            let consent = self.waits_for_consent().then(|| Interaction {
                mode: self.mode,
                split: self.split,
                showing_after: self.showing_after,
                consent: true,
                before: before_label.clone(),
                after: after_label.clone(),
                emit: Rc::clone(&emit),
            });
            let width = available_width.min(max_width.mul_add(2.0, 8.0));
            let half = ((width - 8.0) / 2.0).max(0.0);
            Container::new()
                .width(width)
                .spaced(Space::S8)
                .child(frame(
                    theme,
                    half,
                    aspect,
                    self.layer(Side::Before, theme, id, half, half / aspect, &emit),
                    vec![corner(theme, before_label, true, false, half)],
                    consent.clone(),
                ))
                .child(frame(
                    theme,
                    half,
                    aspect,
                    self.layer(Side::After, theme, id, half, half / aspect, &emit),
                    vec![corner(theme, after_label, true, false, half)],
                    consent,
                ))
                .build()
        } else {
            let width = available_width.min(max_width);
            let height = width / aspect;
            let interaction = Interaction {
                mode: self.mode,
                split: self.split,
                showing_after: self.showing_after,
                consent: self.waits_for_consent(),
                before: before_label.clone(),
                after: after_label.clone(),
                emit: Rc::clone(&emit),
            };
            let mut layers = Vec::new();
            match self.mode {
                Mode::Slider => {
                    layers.push(self.layer(Side::After, theme, id, width, height, &emit));
                    layers.push(
                        Container::new()
                            .width(width * self.split)
                            .height(height)
                            .clip(true)
                            .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
                            .child(self.layer(Side::Before, theme, id, width, height, &emit))
                            .build(),
                    );
                    layers.push(corner(theme, before_label, true, self.dragging, width));
                    layers.push(corner(theme, after_label, false, self.dragging, width));
                    layers.extend(divider(theme, self.split, width, height));
                }
                Mode::Toggle => {
                    let (side, label, left) = if self.showing_after {
                        (Side::After, after_label, false)
                    } else {
                        (Side::Before, before_label, true)
                    };
                    layers.push(self.layer(side, theme, id, width, height, &emit));
                    layers.push(corner(theme, label, left, false, width));
                }
                Mode::Blend => {
                    layers.push(self.layer(Side::Before, theme, id, width, height, &emit));
                    layers.push(
                        Container::new()
                            .width(width)
                            .height(height)
                            .opacity(self.split)
                            .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
                            .child(self.layer(Side::After, theme, id, width, height, &emit))
                            .build(),
                    );
                    let text = format!(
                        "{} {:.0}% · {} {:.0}%",
                        before_label,
                        (1.0 - self.split) * 100.0,
                        after_label,
                        self.split * 100.0
                    );
                    layers.push(
                        Container::new()
                            .width(width)
                            .style(
                                Style::new()
                                    .justify(aqua_ui::JustifyContent::CENTER)
                                    .absolute_at(Some(0.0), None, None, Some(8.0)),
                            )
                            .child(pill(theme, text))
                            .build(),
                    );
                }
                Mode::SideBySide => {
                    unreachable!("invariant: side-by-side mode is drawn by its own branch")
                }
            }
            let frame = frame(
                theme,
                width,
                aspect,
                Container::new().build(),
                layers,
                Some(interaction),
            );
            frame.with_key(format!("{id}-frame"))
        };
        let mode_index = Mode::ALL
            .iter()
            .position(|mode| *mode == self.mode)
            .unwrap_or(0);
        let switch_emit = emit;
        let control = SegmentedControl::new(
            format!("{id}-modes"),
            *theme,
            "Comparison mode",
            mode_index,
            Segment::new(0, Mode::ALL[0].label()),
        )
        .options(
            Mode::ALL[1..]
                .iter()
                .enumerate()
                .map(|(index, mode)| Segment::new(index + 1, mode.label())),
        )
        .on_change(move |index| switch_emit(Action::Mode(index)))
        .build();
        Ok(Container::column()
            .width(Length::Pct(100.0))
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::CENTER))
            .child(view)
            .child(control)
            .build())
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "image dimensions are bounded by the decoder"
)]
fn frame_size(images: &[ImageState; 2], hint: super::super::SizeHint) -> (f32, f32) {
    let widest = images
        .iter()
        .filter_map(|image| match image {
            ImageState::Decoding(image, _) => match image.status() {
                ImageStatus::Ready { width, height } if width > 0 && height > 0 => Some((
                    (width as f32 / height as f32).clamp(0.05, 20.0),
                    width as f32,
                )),
                ImageStatus::Pending
                | ImageStatus::Ready { .. }
                | ImageStatus::Failed(_)
                | ImageStatus::Cancelled => None,
            },
            ImageState::Loading | ImageState::Failed(_) => None,
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let (aspect, natural) = widest.map_or_else(
        || (hint.aspect().unwrap_or(16.0 / 9.0), hint.width),
        |(aspect, width)| (aspect, Some(width)),
    );
    let cap = 480.0 * aspect;
    (
        aspect,
        natural.map_or(cap, |width| width.min(cap)).max(48.0),
    )
}

impl CompareState {
    fn layer(
        &self,
        side: Side,
        theme: &crate::ui::theme::ArtisanTheme,
        id: &str,
        width: f32,
        height: f32,
        emit: &Rc<dyn Fn(Action)>,
    ) -> aqua_ui::element::Element {
        let retry = self.failure(side).filter(Failure::retryable).map(|_| {
            let retry = Rc::clone(emit);
            let part = Self::part(side);
            aqua_ui::element::Container::new()
                .child(
                    Button::text(
                        format!("{id}-retry-{part}"),
                        *theme,
                        ButtonTone::Neutral,
                        "Try again",
                    )
                    .size(ButtonSize::Sm)
                    .on_activate(move |_| retry(Action::Retry(side)))
                    .build(),
                )
                .build()
                .on_input(
                    InputKind::PointerDown,
                    aqua_ui::input::EventPhase::Bubble,
                    |_| InputResponse {
                        stop_propagation: true,
                        ..InputResponse::default()
                    },
                )
                .on_input(
                    InputKind::KeyDown,
                    aqua_ui::input::EventPhase::Bubble,
                    |_| InputResponse {
                        stop_propagation: true,
                        ..InputResponse::default()
                    },
                )
        });
        image_layer(
            &self.images[Self::index(side)],
            theme,
            self.source(side).raw(),
            width,
            height,
            retry,
        )
    }
}

fn image_layer(
    image: &ImageState,
    theme: &crate::ui::theme::ArtisanTheme,
    source: &str,
    width: f32,
    height: f32,
    retry: Option<aqua_ui::element::Element>,
) -> aqua_ui::element::Element {
    use aqua_ui::{
        AlignItems, JustifyContent,
        element::{Container, Media, Text},
        style::{Length, Style},
    };
    let status = match image {
        ImageState::Loading => None,
        ImageState::Failed(error) => Some(error.clone()),
        ImageState::Decoding(image, _) => match image.status() {
            ImageStatus::Ready { .. } => {
                return Media::new(image.clone())
                    .width(width)
                    .height(height)
                    .fit(aqua_core::image::ImageFit::Contain)
                    .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
                    .build();
            }
            ImageStatus::Pending => None,
            ImageStatus::Failed(_) | ImageStatus::Cancelled => Some(Failure::Undecodable),
        },
    };
    let mut panel = Container::column()
        .width(width)
        .height(height)
        .spaced(Space::S4)
        .padded(Space::S12)
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .background_paint(aqua::style::BackgroundPaint::Solid(
                    theme.colors.surface.to_reference_paint(),
                )),
        );
    let text = |value: String, color: crate::ui::theme::Oklch| {
        Text::new(value)
            .text_style(TextRole::Label.style(theme))
            .hsl_color(color.to_reference_text_color())
            .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
            .style(
                Style::new()
                    .min_width(Length::Px(0.0))
                    .max_width(Length::Pct(100.0)),
            )
            .build()
    };
    if let Some(error) = status {
        let (icon, hint) = match error {
            Failure::NeedsConsent => (
                editor_assets::AssetId::TABLER_WORLD,
                Some("Load remote images"),
            ),
            Failure::Invalid | Failure::TooLarge | Failure::Fetch(_) | Failure::Undecodable => {
                (editor_assets::AssetId::TABLER_FILE_OFF, None)
            }
        };
        panel = panel
            .child(IconSize::Lg.glyph(icon, theme.colors.text_muted.to_reference_paint()))
            .child(text(error.title().to_owned(), theme.colors.text))
            .child(text(source.trim().to_owned(), theme.colors.text_muted));
        if let Some(hint) = hint {
            panel = panel.child(text(hint.to_owned(), theme.colors.text_muted));
        }
        panel = panel.children(retry);
    } else {
        panel = panel.child(text("Loading image…".to_owned(), theme.colors.text_muted));
    }
    panel.build()
}

fn pill(theme: &crate::ui::theme::ArtisanTheme, text: String) -> aqua_ui::element::Element {
    let height = 2.0f32.mul_add(
        Surface::Pill(0.0).padding_px(),
        TextRole::Caption.line_px(theme),
    );
    Surface::Pill(height).build(
        theme,
        vec![TextRole::Caption.text(theme, text).wrap(false).build()],
    )
}

fn corner(
    theme: &crate::ui::theme::ArtisanTheme,
    text: String,
    left: bool,
    hidden: bool,
    _width: f32,
) -> aqua_ui::element::Element {
    use aqua_ui::{element::Container, style::Style};
    Container::new()
        .opacity(if hidden { 0.0 } else { 1.0 })
        .style(Style::new().absolute_at(
            left.then(|| Space::S8.px()),
            Some(Space::S8.px()),
            if left { None } else { Some(Space::S8.px()) },
            None,
        ))
        .child(pill(theme, text))
        .build()
}

fn divider(
    theme: &crate::ui::theme::ArtisanTheme,
    split: f32,
    width: f32,
    height: f32,
) -> Vec<aqua_ui::element::Element> {
    use crate::ui::theme::Opacity;
    use aqua_ui::{AlignItems, JustifyContent, element::Container, style::Style};
    let x = split * width;
    let line = Container::new()
        .width(1.0)
        .height(height)
        .style(
            Style::new()
                .absolute_at(Some(x - 0.5), Some(0.0), None, None)
                .background_paint(aqua::style::BackgroundPaint::Solid(
                    theme
                        .colors
                        .background
                        .at(Opacity::Backdrop)
                        .to_reference_paint(),
                )),
        )
        .build();
    let edge = 2.0 * (IconSize::Sm.px() + Surface::Pill(0.0).padding_px());
    let handle = Surface::Pill(edge)
        .build(
            theme,
            vec![
                Container::row()
                    .style(
                        Style::new()
                            .align(AlignItems::CENTER)
                            .justify(JustifyContent::CENTER),
                    )
                    .child(IconSize::Sm.glyph(
                        editor_assets::AssetId::TABLER_CHEVRON_LEFT,
                        theme.colors.text.to_reference_paint(),
                    ))
                    .child(IconSize::Sm.glyph(
                        editor_assets::AssetId::TABLER_CHEVRON_RIGHT,
                        theme.colors.text.to_reference_paint(),
                    ))
                    .build(),
            ],
        )
        .style(
            Style::new()
                .width(aqua_ui::style::Length::Px(edge))
                .absolute_at(
                    Some(x - edge / 2.0),
                    Some(height / 2.0 - edge / 2.0),
                    None,
                    None,
                ),
        );
    vec![line, handle]
}

#[expect(
    clippy::too_many_lines,
    reason = "one comparison frame with its slider semantics, drag and keyboard input"
)]
fn frame(
    theme: &crate::ui::theme::ArtisanTheme,
    width: f32,
    aspect: f32,
    base: aqua_ui::element::Element,
    layers: Vec<aqua_ui::element::Element>,
    interactive: Option<Interaction>,
) -> aqua_ui::element::Element {
    use aqua_ui::{input::EventPhase, style::Style};
    let mut children = vec![base];
    children.extend(layers);
    let root = Surface::Media(Media::Frame).build(theme, children).style(
        Style::new()
            .width(aqua_ui::style::Length::Px(width))
            .height(aqua_ui::style::Length::Px(width / aspect)),
    );
    let Some(interaction) = interactive else {
        return root;
    };
    let Interaction {
        mode,
        split,
        consent,
        ref emit,
        ..
    } = interaction;
    let emit = Rc::clone(emit);
    let press = Rc::clone(&emit);
    let drag = Rc::clone(&emit);
    let release = Rc::clone(&emit);
    let request = Rc::clone(&emit);
    let activate = Rc::clone(&emit);
    described(root, &interaction)
        .on_accessibility_request(move |access| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the split is a fraction in 0..=1"
            )]
            let action = match access {
                aqua_ui::tree::AccessibilityRequest::SetValue(percent) => {
                    Action::Split((percent / 100.0) as f32)
                }
                aqua_ui::tree::AccessibilityRequest::Increment => Action::Key {
                    key: Key::Named(NamedKey::Right),
                    shift: false,
                },
                aqua_ui::tree::AccessibilityRequest::Decrement => Action::Key {
                    key: Key::Named(NamedKey::Left),
                    shift: false,
                },
                aqua_ui::tree::AccessibilityRequest::ShowContextMenu => return,
            };
            request(action);
        })
        .on_accessibility_activate(move || {
            if consent || mode == Mode::Toggle {
                activate(Action::Key {
                    key: Key::Named(NamedKey::Enter),
                    shift: false,
                });
            }
        })
        .focusable(true)
        .cursor(if consent || mode == Mode::Toggle {
            aqua_core::CursorIcon::Pointer
        } else {
            aqua_core::CursorIcon::ColResize
        })
        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
            if !matches!(
                &event.input,
                RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Primary))
            ) {
                return InputResponse::default();
            }
            let Some(position) = event.local_position else {
                return InputResponse::default();
            };
            press(Action::Press {
                x: position.x,
                width: event.bounds.w,
                clicks: event.click_count.unwrap_or(1),
            });
            InputResponse {
                focus: FocusRequest::Focus,
                pointer_capture: CaptureRequest::Capture,
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
        .on_input(InputKind::PointerMove, EventPhase::Bubble, move |event| {
            if let Some(position) = event.local_position {
                drag(Action::Move {
                    x: position.x,
                    width: event.bounds.w,
                });
            }
            InputResponse::default()
        })
        .on_input(InputKind::PointerUp, EventPhase::Bubble, move |_| {
            release(Action::Release);
            InputResponse {
                pointer_capture: CaptureRequest::Release,
                ..InputResponse::default()
            }
        })
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                return InputResponse::default();
            };
            let allows = consent && matches!(key.key, Key::Char(' ') | Key::Named(NamedKey::Enter));
            let changed = allows
                || match (mode, key.key) {
                    (
                        Mode::Toggle,
                        Key::Char(' ')
                        | Key::Named(NamedKey::Enter | NamedKey::Left | NamedKey::Right),
                    ) => true,
                    (Mode::Slider | Mode::Blend, Key::Named(NamedKey::Left | NamedKey::Home)) => {
                        split > 0.0
                    }
                    (Mode::Slider | Mode::Blend, Key::Named(NamedKey::Right | NamedKey::End)) => {
                        split < 1.0
                    }
                    _ => false,
                };
            if !changed {
                return InputResponse::default();
            }
            emit(Action::Key {
                key: key.key,
                shift: key.modifiers.contains(aqua_core::Modifiers::SHIFT),
            });
            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
}

fn described(
    root: aqua_ui::element::Element,
    interaction: &Interaction,
) -> aqua_ui::element::Element {
    let Interaction {
        mode,
        split,
        showing_after,
        consent,
        before,
        after,
        ..
    } = interaction;
    let percent = f64::from(*split) * 100.0;
    let range = aqua_core::NumericRangeSemantics {
        min: 0.0,
        max: 100.0,
        value: percent,
        step: 5.0,
    };
    match (consent, mode) {
        (true, _) => root
            .role(aqua_core::Role::Button)
            .aria_label(format!("Compare {before} and {after}. Load remote images")),
        (false, Mode::Slider) => root
            .role(aqua_core::Role::Slider)
            .aria_label(format!("Split between {before} and {after}"))
            .aria_range(range)
            .aria_value(format!("{percent:.0}% {before}")),
        (false, Mode::Blend) => root
            .role(aqua_core::Role::Slider)
            .aria_label(format!("Blend from {before} to {after}"))
            .aria_range(range)
            .aria_value(format!("{percent:.0}% {after}")),
        (false, Mode::Toggle) => root
            .role(aqua_core::Role::Switch)
            .aria_label(format!("Show {after} instead of {before}"))
            .aria_checked(*showing_after),
        (false, Mode::SideBySide) => root,
    }
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/image_compare.rs"]
mod tests;
