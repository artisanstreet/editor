use std::{
    num::NonZeroUsize,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use aqua::images::{ImageHandle, ImageStatus};
use aqua_core::{InputEvent, Key, NamedKey, Point, PointerButton, Size};
use aqua_ui::input::{CaptureRequest, FocusRequest, InputKind, InputResponse, RoutedInput};
use artisan_api::ImageSize;

use super::ImageCompare;
use crate::ui::kit::{
    Button, ButtonSize, ButtonTone, IconSize, Media, Space, Spaced, Surface, TextRole,
};
use crate::ui::media::{
    image::{ImageError, ImageLoader, Images, cache_key},
    source::{MediaFailure, MediaFetcher, MediaLoadError, MediaSource},
};

static NEXT_WAITER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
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
pub enum Action {
    Press(Point),
    Move { at: Point, bounds: Size },
    Release,
    Key { key: Key, shift: bool },
    Split(f32),
    Retry(Side),
}

#[derive(Clone)]
struct Interaction {
    split: f32,
    consent: bool,
    before: String,
    after: String,
    emit: Rc<dyn Fn(Action)>,
}

#[derive(Clone, Copy, Default)]
enum Gesture {
    #[default]
    Idle,
    Pressed(Point),
    Dragging {
        offset: Point,
    },
}

pub(crate) struct CompareState {
    position: Rc<std::cell::Cell<Point>>,
    gesture: Gesture,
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
            position: Rc::new(std::cell::Cell::new(Point::new(0.5, 0.5))),
            gesture: Gesture::Idle,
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
    ) -> bool {
        if !scope_changed
            && self.before.raw() == model.before.src.raw()
            && self.after.raw() == model.after.src.raw()
        {
            return false;
        }
        self.position = Rc::new(std::cell::Cell::new(Point::new(0.5, 0.5)));
        self.gesture = Gesture::Idle;
        self.before = model.before.src.clone();
        self.after = model.after.src.clone();
        self.fetcher = fetcher;
        self.images = [ImageState::Loading, ImageState::Loading];
        self.observed = [None, None];
        self.refresh();
        true
    }

    fn set_position(&self, x: f32, y: f32) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        let next = Point::new(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        self.position.replace(next) != next
    }

    fn drag(&mut self, at: Point, bounds: Size) -> bool {
        if !(bounds.w > 0.0 && bounds.h > 0.0 && at.x.is_finite() && at.y.is_finite()) {
            return false;
        }
        let position = self.position.get();
        let offset = match self.gesture {
            Gesture::Idle => return false,
            Gesture::Pressed(start) => {
                if (at.x - start.x).hypot(at.y - start.y) < 4.0 {
                    return false;
                }
                let dx = position.x.mul_add(-bounds.w, start.x);
                let dy = start.y - grip_y(position.y, bounds.h);
                let offset = if dx.abs() <= 20.0 && dy.abs() <= 20.0 {
                    Point::new(dx, dy)
                } else {
                    Point::new(0.0, position.y.mul_add(-bounds.h, start.y))
                };
                self.gesture = Gesture::Dragging { offset };
                offset
            }
            Gesture::Dragging { offset } => offset,
        };
        self.set_position((at.x - offset.x) / bounds.w, (at.y - offset.y) / bounds.h)
    }

    pub(crate) fn opens(&self, action: Action) -> bool {
        let activation = match action {
            Action::Release => matches!(self.gesture, Gesture::Pressed(_)),
            Action::Key {
                key: Key::Char(' ') | Key::Named(NamedKey::Enter),
                ..
            } => true,
            Action::Key { .. }
            | Action::Move { .. }
            | Action::Press(_)
            | Action::Retry(_)
            | Action::Split(_) => false,
        };
        activation
            && self.images.iter().all(|side| {
                matches!(side,
            ImageState::Decoding(image, _) if matches!(image.status(), ImageStatus::Ready { .. }))
            })
    }

    pub(crate) fn expanded(&self, model: &ImageCompare) -> Self {
        let mut full = Self::new(model, self.fetcher.clone(), self.loader.clone(), self.size);
        full.position = Rc::clone(&self.position);
        for (to, from) in full.images.iter_mut().zip(&self.images) {
            if let ImageState::Decoding(image, size) = from {
                *to = ImageState::Decoding(image.clone(), *size);
            }
        }
        full.resize(ImageSize::Original);
        full
    }

    pub(crate) fn release_originals(&self) {
        for side in [Side::Before, Side::After] {
            let source = self.source(side);
            if crate::ui::media::image::sized_by_forge(source) {
                let key = cache_key(&self.fetcher, source, Self::part(side), ImageSize::Original);
                self.fetcher.resources().forget::<ImageLoader>(&key);
            }
        }
    }

    pub(crate) fn aspect(&self, model: &ImageCompare) -> f32 {
        frame_size(&self.images, model.hint).0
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
                Action::Press(_)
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
            Action::Press(at) => {
                self.gesture = Gesture::Pressed(at);
                false
            }
            Action::Move { at, bounds } => self.drag(at, bounds),
            Action::Release => {
                matches!(std::mem::take(&mut self.gesture), Gesture::Dragging { .. })
            }
            Action::Split(split) => self.set_position(split, self.position.get().y),
            Action::Key { key, shift } => {
                let step = if shift { 0.01 } else { 0.05 };
                let Point { x, y } = self.position.get();
                match key {
                    Key::Named(NamedKey::Left) => self.set_position(x - step, y),
                    Key::Named(NamedKey::Right) => self.set_position(x + step, y),
                    Key::Named(NamedKey::Up) => self.set_position(x, y - step),
                    Key::Named(NamedKey::Down) => self.set_position(x, y + step),
                    Key::Named(NamedKey::Home) => self.set_position(0.0, y),
                    Key::Named(NamedKey::End) => self.set_position(1.0, y),
                    Key::Char(_) | Key::Named(_) => false,
                }
            }
        }
    }

    pub(crate) fn view(
        &self,
        model: &ImageCompare,
        theme: &crate::ui::theme::ArtisanTheme,
        id: &str,
        available_width: f32,
        emit: Rc<dyn Fn(Action)>,
    ) -> Result<aqua_ui::element::Element, &'static str> {
        use aqua_ui::{
            AlignItems,
            element::Container,
            style::{Length, Style},
        };
        if !available_width.is_finite() || available_width <= 0.0 {
            return Err("Image comparison needs its measured content width.");
        }
        let (_, max_width) = frame_size(&self.images, model.hint);
        let view = self.slider(model, theme, id, available_width.min(max_width), emit);
        Ok(Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().align(AlignItems::CENTER))
            .child(view)
            .build())
    }

    pub(crate) fn slider(
        &self,
        model: &ImageCompare,
        theme: &crate::ui::theme::ArtisanTheme,
        id: &str,
        width: f32,
        emit: Rc<dyn Fn(Action)>,
    ) -> aqua_ui::element::Element {
        use aqua_ui::{element::Container, style::Style};
        let aspect = self.aspect(model);
        let height = width / aspect;
        let position = self.position.get();
        let interaction = Interaction {
            split: position.x,
            consent: self.waits_for_consent(),
            before: model.before.label_or("Before"),
            after: model.after.label_or("After"),
            emit,
        };
        let dragging = matches!(self.gesture, Gesture::Dragging { .. });
        let mut layers = vec![
            Container::new()
                .width(width * (1.0 - position.x))
                .height(height)
                .clip(true)
                .style(Style::new().absolute_at(Some(width * position.x), Some(0.0), None, None))
                .child(
                    Container::new()
                        .width(width)
                        .height(height)
                        .style(Style::new().absolute_at(
                            Some(-width * position.x),
                            Some(0.0),
                            None,
                            None,
                        ))
                        .child(self.layer(Side::After, theme, id, width, height, &interaction.emit))
                        .build(),
                )
                .build(),
            Container::new()
                .width(width * position.x)
                .height(height)
                .clip(true)
                .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
                .child(self.layer(Side::Before, theme, id, width, height, &interaction.emit))
                .build(),
            corner(theme, interaction.before.clone(), true, dragging, width),
            corner(theme, interaction.after.clone(), false, dragging, width),
        ];
        layers.extend(divider(theme, position, width, height));
        frame(theme, width, aspect, layers, interaction).with_key(format!("{id}-frame"))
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
            .child(text(error.title().to_owned(), theme.colors.text));
        if let Some(hint) = hint {
            panel = panel
                .child(text(source.trim().to_owned(), theme.colors.text_muted))
                .child(text(hint.to_owned(), theme.colors.text_muted));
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

fn grip_y(fraction: f32, height: f32) -> f32 {
    let inset = (height * 0.5).min(12.0);
    (height * fraction).clamp(inset, height - inset)
}

fn divider(
    theme: &crate::ui::theme::ArtisanTheme,
    position: Point,
    width: f32,
    height: f32,
) -> Vec<aqua_ui::element::Element> {
    use crate::ui::theme::Opacity;
    use aqua_ui::{AlignItems, JustifyContent, element::Container, style::Style};
    let x = position.x * width;
    let line = Container::new()
        .width(1.0)
        .height(height)
        .style(
            Style::new()
                .absolute_at(Some(x - 0.5), Some(0.0), None, None)
                .background_paint(aqua::style::BackgroundPaint::Solid(
                    theme.colors.text.at(Opacity::Shade).to_reference_paint(),
                )),
        )
        .build();
    let edge = 24.0;
    let handle = Container::row()
        .width(edge)
        .height(20.0)
        .radius(10.0)
        .opacity(0.78)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .background_paint(aqua::style::BackgroundPaint::Solid(
                    theme.colors.surface.to_reference_paint(),
                ))
                .absolute_at(
                    Some(x - edge / 2.0),
                    Some(grip_y(position.y, height) - 10.0),
                    None,
                    None,
                ),
        )
        .child(IconSize::Sm.glyph(
            editor_assets::AssetId::TABLER_CHEVRON_LEFT,
            theme.colors.text.to_reference_paint(),
        ))
        .child(IconSize::Sm.glyph(
            editor_assets::AssetId::TABLER_CHEVRON_RIGHT,
            theme.colors.text.to_reference_paint(),
        ))
        .build();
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
    layers: Vec<aqua_ui::element::Element>,
    interaction: Interaction,
) -> aqua_ui::element::Element {
    use aqua_ui::{input::EventPhase, style::Style};
    let root = Surface::Media(Media::Frame).build(theme, layers).style(
        Style::new()
            .width(aqua_ui::style::Length::Px(width))
            .height(aqua_ui::style::Length::Px(width / aspect)),
    );
    let consent = interaction.consent;
    let root = described(root, &interaction);
    let emit = interaction.emit;
    let press = Rc::clone(&emit);
    let drag = Rc::clone(&emit);
    let release = Rc::clone(&emit);
    let finish = Rc::clone(&emit);
    let request = Rc::clone(&emit);
    let activate = Rc::clone(&emit);
    root.on_accessibility_request(move |access| {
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
        activate(Action::Key {
            key: Key::Named(NamedKey::Enter),
            shift: false,
        });
    })
    .focusable(true)
    .cursor(if consent {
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
        press(Action::Press(position));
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
                at: position,
                bounds: Size::new(event.bounds.w, event.bounds.h),
            });
        }
        InputResponse::default()
    })
    .on_input(InputKind::PointerUp, EventPhase::Bubble, move |event| {
        if !matches!(
            event.input,
            RoutedInput::Native(InputEvent::PointerUp(_, PointerButton::Primary))
        ) {
            return InputResponse::default();
        }
        if let Some(at) = event.local_position {
            finish(Action::Move {
                at,
                bounds: Size::new(event.bounds.w, event.bounds.h),
            });
        }
        release(Action::Release);
        InputResponse {
            stop_propagation: true,
            pointer_capture: CaptureRequest::Release,
            ..InputResponse::default()
        }
    })
    .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
        let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
            return InputResponse::default();
        };
        if !matches!(
            key.key,
            Key::Char(' ')
                | Key::Named(
                    NamedKey::Enter
                        | NamedKey::Left
                        | NamedKey::Right
                        | NamedKey::Up
                        | NamedKey::Down
                        | NamedKey::Home
                        | NamedKey::End
                )
        ) {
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
        split,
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
    match consent {
        true => root
            .role(aqua_core::Role::Button)
            .aria_label(format!("Compare {before} and {after}. Load remote images")),
        false => root
            .role(aqua_core::Role::Slider)
            .aria_label(format!("Split between {before} and {after}"))
            .aria_range(range)
            .aria_value(format!("{percent:.0}% {before}")),
    }
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/image_compare.rs"]
mod tests;
