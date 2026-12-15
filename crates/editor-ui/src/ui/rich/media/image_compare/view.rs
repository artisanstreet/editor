use crate::ui::media::demand::{PreviewDemand, Visibility};
use std::{
    num::NonZeroUsize,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use aqua::images::ImageStatus;
use aqua_core::{InputEvent, Key, NamedKey, Point, PointerButton, Size};
use aqua_ui::input::{CaptureRequest, FocusRequest, InputKind, InputResponse, RoutedInput};
use artisan_api::ImageSize;

use super::ImageCompare;
use crate::ui::kit::{Button, ButtonSize, ButtonTone, IconSize, Space, Spaced, TextRole};
use crate::ui::media::{
    image::{ImageError, ImageLoader, Images, PreviewImage, cache_key},
    source::{MediaFetcher, MediaSource},
};

static NEXT_WAITER: AtomicU64 = AtomicU64::new(1);
const DIVIDER_REACH: f32 = 20.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Before,
    After,
}

enum ImageState {
    Loading(Option<(u32, u32)>),
    Decoding(PreviewImage, ImageSize),
    Failed(ImageError),
}

impl ImageState {
    fn dimensions(&self) -> Option<(u32, u32)> {
        match self {
            Self::Decoding(image, _) => Some(image.dimensions),
            Self::Loading(dimensions) => *dimensions,
            Self::Failed(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Hover(bool),
    Press(Point),
    Move { at: Point, bounds: Size },
    Release,
    Cancel,
    Key { key: Key, shift: bool },
    Split(f32),
    Retry(Side),
}

#[derive(Clone, Copy)]
pub(crate) struct ComparisonLayout {
    pub frame: Size,
    pub image: aqua_core::Rect,
    pub zoomed: bool,
}

#[derive(Clone)]
struct Interaction {
    zoomed: bool,
    split: f32,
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
        offset: f32,
    },
}

pub(crate) struct CompareState {
    position: Rc<std::cell::Cell<f32>>,
    demand: PreviewDemand,
    gesture: Gesture,
    hovered: bool,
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

impl Drop for CompareState {
    fn drop(&mut self) {
        self.release_views(false);
    }
}

impl CompareState {
    pub(crate) fn new(
        model: &ImageCompare,
        fetcher: MediaFetcher,
        loader: Images,
        size: ImageSize,
    ) -> Self {
        Self {
            position: Rc::new(std::cell::Cell::new(0.5)),
            demand: PreviewDemand::default(),
            gesture: Gesture::Idle,
            hovered: false,
            before: model.before.src.clone(),
            after: model.after.src.clone(),
            fetcher,
            loader,
            size,
            images: [ImageState::Loading(None), ImageState::Loading(None)],
            observed: [None, None],
            waiters: [
                NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
                NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
            ],
            wake: aqua::mailbox::Mailbox::new(NonZeroUsize::MIN),
        }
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

    fn failure(&self, side: Side) -> Option<ImageError> {
        match &self.images[Self::index(side)] {
            ImageState::Loading(_) => None,
            ImageState::Failed(failure) => Some(failure.clone()),
            ImageState::Decoding(image, _) => match image.handle.status() {
                ImageStatus::Ready { .. } | ImageStatus::Pending => None,
                ImageStatus::Failed(error) => Some(ImageError::Asset(error)),
                ImageStatus::Cancelled => Some(ImageError::Cancelled),
            },
        }
    }

    fn retry(&mut self, side: Side) -> bool {
        if !self
            .failure(side)
            .as_ref()
            .is_some_and(ImageError::retryable)
        {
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
        self.images[index] = ImageState::Loading(None);
        self.observed[index] = None;
        self.refresh();
        true
    }

    pub(crate) fn resize(&mut self, size: ImageSize) -> bool {
        if self.size.covers(size) {
            return false;
        }
        self.release_views(true);
        self.size = size;
        self.refresh()
    }

    fn release_inline(&mut self) -> bool {
        let mut changed = false;
        self.release_views(false);
        for side in [Side::Before, Side::After] {
            let index = Self::index(side);
            if matches!(
                self.images[index],
                ImageState::Decoding(..)
                    | ImageState::Failed(ImageError::Asset(aqua::ImageAssetError::OverBudget))
            ) {
                self.images[index] = ImageState::Loading(self.images[index].dimensions());
                self.observed[index] = None;
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn refresh(&mut self) -> bool {
        self.wake.drain();
        match self.demand.poll() {
            Visibility::Hidden => return false,
            Visibility::Leaving => return self.release_inline(),
            Visibility::Visible => {}
        }
        let mut changed = false;
        for side in [Side::Before, Side::After] {
            let index = Self::index(side);
            match &self.images[index] {
                ImageState::Decoding(image, asked) if asked.covers(self.size) => {
                    let status = Some(image.handle.status());
                    if self.observed[index] != status {
                        self.observed[index] = status;
                        changed = true;
                    }
                    continue;
                }
                ImageState::Failed(_) => continue,
                ImageState::Decoding(..) | ImageState::Loading(_) => {}
            }
            let source = match side {
                Side::Before => &self.before,
                Side::After => &self.after,
            };
            let wake = crate::ui::media::wake_on(&self.wake);
            let part = Self::part(side);
            let result = self.loader.preview(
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
                (None, ImageState::Loading(_) | ImageState::Failed(_)) => continue,
                (Some(Ok(image)), _) => ImageState::Decoding(image, self.size),
                (Some(Err(error)), ImageState::Loading(_) | ImageState::Failed(_)) => {
                    ImageState::Failed(error)
                }
            };
            let same = match (&self.images[index], &next) {
                (ImageState::Failed(a), ImageState::Failed(b)) => a == b,
                (ImageState::Decoding(a, _), ImageState::Decoding(b, _)) => {
                    a.handle.id() == b.handle.id()
                }
                _ => false,
            };
            let status = match &next {
                ImageState::Decoding(image, _) => Some(image.handle.status()),
                ImageState::Loading(_) | ImageState::Failed(_) => None,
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
        self.release_views(false);
        self.position = Rc::new(std::cell::Cell::new(0.5));
        self.gesture = Gesture::Idle;
        self.before = model.before.src.clone();
        self.after = model.after.src.clone();
        self.fetcher = fetcher;
        self.images = [ImageState::Loading(None), ImageState::Loading(None)];
        self.observed = [None, None];
        self.refresh();
        true
    }

    fn set_position(&self, x: f32) -> bool {
        if !x.is_finite() {
            return false;
        }
        let next = x.clamp(0.0, 1.0);
        self.position.replace(next).to_bits() != next.to_bits()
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
                let dx = position.mul_add(-bounds.w, start.x);
                let offset = if dx.abs() <= DIVIDER_REACH { dx } else { 0.0 };
                self.gesture = Gesture::Dragging { offset };
                offset
            }
            Gesture::Dragging { offset } => offset,
        };
        self.set_position((at.x - offset) / bounds.w)
    }

    pub(crate) fn opens(&self, action: Action) -> bool {
        let activation = match action {
            Action::Release => matches!(self.gesture, Gesture::Pressed(_)),
            Action::Key {
                key: Key::Char(' ') | Key::Named(NamedKey::Enter),
                ..
            } => true,
            Action::Key { .. }
            | Action::Cancel
            | Action::Hover(_)
            | Action::Move { .. }
            | Action::Press(_)
            | Action::Retry(_)
            | Action::Split(_) => false,
        };
        activation
            && self.images.iter().all(|side| {
                matches!(side,
            ImageState::Decoding(image, _) if matches!(image.handle.status(), ImageStatus::Ready { .. }))
            })
    }

    pub(crate) fn expanded(&self, model: &ImageCompare) -> Self {
        let mut full = Self::new(model, self.fetcher.clone(), self.loader.clone(), self.size);
        full.demand.request();
        full.position = Rc::clone(&self.position);
        for (to, from) in full.images.iter_mut().zip(&self.images) {
            if let ImageState::Decoding(image, size) = from {
                *to = ImageState::Decoding(image.clone(), *size);
            }
        }
        full.resize(ImageSize::Original);
        full
    }

    fn release_views(&self, resizing: bool) {
        for side in [Side::Before, Side::After] {
            if resizing && !crate::ui::media::image::sized_by_forge(self.source(side)) {
                continue;
            }
            self.loader.release(
                &self.fetcher,
                self.source(side),
                Self::part(side),
                self.size,
                self.waiters[Self::index(side)],
            );
        }
    }

    pub(crate) fn aspect(&self, model: &ImageCompare) -> f32 {
        frame_size(&self.images, model.hint).0
    }

    fn highlighted(&self) -> bool {
        self.hovered || matches!(self.gesture, Gesture::Dragging { .. })
    }

    pub(crate) fn dispatch(&mut self, action: Action) -> bool {
        let highlighted = self.highlighted();
        let changed = match action {
            Action::Hover(over) => {
                self.hovered = over;
                false
            }
            Action::Retry(side) => self.retry(side),
            Action::Press(at) => {
                self.gesture = Gesture::Pressed(at);
                false
            }
            Action::Move { at, bounds } => self.drag(at, bounds),
            Action::Release | Action::Cancel => {
                matches!(std::mem::take(&mut self.gesture), Gesture::Dragging { .. })
            }
            Action::Split(split) => self.set_position(split),
            Action::Key { key, shift } => {
                let step = if shift { 0.01 } else { 0.05 };
                let x = self.position.get();
                match key {
                    Key::Named(NamedKey::Left) => self.set_position(x - step),
                    Key::Named(NamedKey::Right) => self.set_position(x + step),
                    Key::Named(NamedKey::Home) => self.set_position(0.0),
                    Key::Named(NamedKey::End) => self.set_position(1.0),
                    Key::Char(_) | Key::Named(_) => false,
                }
            }
        };
        changed || highlighted != self.highlighted()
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
        let width = available_width.min(max_width);
        let height = width / self.aspect(model);
        let view = self.slider(
            theme,
            id,
            ComparisonLayout {
                frame: Size::new(width, height),
                image: aqua_core::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: width,
                    h: height,
                },
                zoomed: false,
            },
            model,
            emit,
        );
        Ok(Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().align(AlignItems::CENTER))
            .child(view)
            .build())
    }

    pub(crate) fn slider(
        &self,
        theme: &crate::ui::theme::ArtisanTheme,
        id: &str,
        layout: ComparisonLayout,
        model: &ImageCompare,
        emit: Rc<dyn Fn(Action)>,
    ) -> aqua_ui::element::Element {
        use aqua_ui::{element::Container, style::Style};
        let Size {
            w: width,
            h: height,
        } = layout.frame;
        let image = layout.image;
        let position = self.position.get();
        let interaction = Interaction {
            zoomed: layout.zoomed,
            split: position,
            before: model.before.label_or("Before"),
            after: model.after.label_or("After"),
            emit,
        };
        let pane = |side, left: f32, span| {
            Container::new()
                .width(span)
                .height(height)
                .clip(true)
                .style(Style::new().absolute_at(Some(left), Some(0.0), None, None))
                .child(
                    Container::new()
                        .width(image.w)
                        .height(image.h)
                        .style(Style::new().absolute_at(
                            Some(image.x - left),
                            Some(image.y),
                            None,
                            None,
                        ))
                        .child(self.layer(side, theme, id, image.w, image.h, &interaction.emit))
                        .build(),
                )
                .build()
        };
        let split = width * position;
        let mut layers = vec![
            pane(Side::After, split, width - split),
            pane(Side::Before, 0.0, split),
        ];
        layers.push(self.demand.probe(&self.wake));
        layers.push(crate::ui::kit::Divider::comparison(
            position * width,
            self.highlighted(),
        ));
        if layout.zoomed {
            layers.push(
                Container::new()
                    .width(2.0 * DIVIDER_REACH)
                    .height(height)
                    .style(Style::new().absolute_at(
                        Some(split - DIVIDER_REACH),
                        Some(0.0),
                        None,
                        None,
                    ))
                    .build()
                    .cursor(aqua_core::CursorIcon::ColResize),
            );
        }
        frame(theme, width, height, layers, interaction).with_key(format!("{id}-frame"))
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "image dimensions are bounded by the decoder"
)]
fn frame_size(images: &[ImageState; 2], hint: super::super::SizeHint) -> (f32, f32) {
    let widest = images
        .iter()
        .filter_map(ImageState::dimensions)
        .map(|(width, height)| {
            (
                (width as f32 / height as f32).clamp(0.05, 20.0),
                width as f32,
            )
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
        let retry = self.failure(side).filter(ImageError::retryable).map(|_| {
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
        image_layer(&self.images[Self::index(side)], theme, width, height, retry)
    }
}

fn image_layer(
    image: &ImageState,
    theme: &crate::ui::theme::ArtisanTheme,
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
        ImageState::Loading(_) => None,
        ImageState::Failed(error) => Some(error.clone()),
        ImageState::Decoding(image, _) => match image.handle.status() {
            ImageStatus::Ready { .. } => {
                return Media::new(image.handle.clone())
                    .width(width)
                    .height(height)
                    .fit(aqua_core::image::ImageFit::Contain)
                    .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
                    .build();
            }
            ImageStatus::Pending => None,
            ImageStatus::Failed(error) => Some(ImageError::Asset(error)),
            ImageStatus::Cancelled => Some(ImageError::Cancelled),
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
        panel = panel
            .child(IconSize::Lg.glyph(
                editor_assets::AssetId::TABLER_FILE_OFF,
                theme.colors.text_muted.to_reference_paint(),
            ))
            .child(text(error.summary().to_owned(), theme.colors.text));
        panel = panel.children(retry);
    } else {
        panel = panel.child(text("Loading image…".to_owned(), theme.colors.text_muted));
    }
    panel.build()
}

#[expect(
    clippy::too_many_lines,
    reason = "one comparison frame with its slider semantics, drag and keyboard input"
)]
fn frame(
    theme: &crate::ui::theme::ArtisanTheme,
    width: f32,
    height: f32,
    layers: Vec<aqua_ui::element::Element>,
    interaction: Interaction,
) -> aqua_ui::element::Element {
    use aqua_ui::input::EventPhase;
    let root = crate::ui::media_frame::MediaFrame::bordered(theme, width, height, layers);
    let root = described(root, &interaction);
    let emit = interaction.emit;
    let hover = Rc::clone(&emit);
    let press = Rc::clone(&emit);
    let drag = Rc::clone(&emit);
    let release = Rc::clone(&emit);
    let cancel = Rc::clone(&emit);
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
    .cursor(if interaction.zoomed {
        aqua_core::CursorIcon::Grab
    } else {
        aqua_core::CursorIcon::ColResize
    })
    .on_hover_change(move |over| hover(Action::Hover(over)))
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
        if interaction.zoomed
            && interaction.split.mul_add(-event.bounds.w, position.x).abs() > DIVIDER_REACH
        {
            return InputResponse::default();
        }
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
            stop_propagation: !interaction.zoomed,
            pointer_capture: CaptureRequest::Release,
            ..InputResponse::default()
        }
    })
    .on_input(InputKind::PointerCancel, EventPhase::Bubble, move |_| {
        cancel(Action::Cancel);
        InputResponse::default()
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
    root.role(aqua_core::Role::Slider)
        .aria_label(format!("Split between {before} and {after}"))
        .aria_range(range)
        .aria_value(format!("{percent:.0}% {before}"))
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/image_compare.rs"]
mod tests;
