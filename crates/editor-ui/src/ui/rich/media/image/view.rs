use crate::ui::kit::{Button, ButtonSize, ButtonTone, IconSize, Space, Spaced, TextRole};
use crate::ui::media::demand::{PreviewDemand, Visibility};
use std::{
    cell::Cell,
    num::NonZeroUsize,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use aqua::images::ImageHandle;
use aqua_core::{InputEvent, PointerButton};
use aqua_ui::{
    element::{Container, Text},
    input::{EventPhase, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
    tree::AccessibilityRequest,
};
use artisan_api::ImageSize;

use super::super::{menu_anchor, opens_context_menu};
use super::{ImageBlock, layout};
use crate::ui::media_frame::MediaFrame;
use crate::ui::{
    media::{
        image::{ImageError, ImageLoader, Images, PreviewImage, cache_key},
        source::{MediaFetcher, MediaLoadError, MediaSource},
    },
    theme::ArtisanTheme,
};
use editor_core::host::ImageSurface;

static NEXT_WAITER: AtomicU64 = AtomicU64::new(1 << 63);

enum Loaded {
    Loading(f32),
    Ready(PreviewImage, ImageSize),
    Failed(ImageError),
}

#[derive(Clone)]
pub(crate) enum Action {
    Open {
        index: usize,
        image: ImageHandle,
    },
    Retry(usize),
    CopyPath {
        index: usize,
        position: aqua_core::Point,
    },
}

#[derive(Default)]
struct Interaction {
    demand: PreviewDemand,
    anchor: Cell<Option<aqua_core::Point>>,
    pressed: Cell<Option<u64>>,
}

pub(crate) struct ImageState {
    loader: Images,
    fetcher: MediaFetcher,
    sources: Vec<MediaSource>,
    size: ImageSize,
    loaded: Vec<Loaded>,
    interactions: Vec<Rc<Interaction>>,
    waiters: Vec<u64>,
    wake: aqua::mailbox::Mailbox<()>,
}

impl Drop for ImageState {
    fn drop(&mut self) {
        self.release_views();
    }
}

impl ImageState {
    fn release(&self, index: usize) {
        self.loader.release(
            &self.fetcher,
            &self.sources[index],
            &format!("image-{index}"),
            self.size,
            self.waiters[index],
        );
    }

    fn release_views(&self) {
        for index in 0..self.sources.len() {
            self.release(index);
        }
    }

    pub(crate) fn new(
        block: &ImageBlock,
        fetcher: MediaFetcher,
        loader: Images,
        size: ImageSize,
    ) -> Self {
        let sources: Vec<_> = block.images.iter().map(|image| image.src.clone()).collect();
        let loading = sources
            .iter()
            .map(|_| Loaded::Loading(16.0 / 9.0))
            .collect();
        let interactions = sources
            .iter()
            .map(|_| Rc::new(Interaction::default()))
            .collect();
        let waiters = sources
            .iter()
            .map(|_| NEXT_WAITER.fetch_add(1, Ordering::Relaxed))
            .collect();
        Self {
            loader,
            fetcher,
            sources,
            size,
            loaded: loading,
            interactions,
            waiters,
            wake: aqua::mailbox::Mailbox::new(NonZeroUsize::MIN),
        }
    }

    pub(crate) fn preview_sources(&self) -> (MediaFetcher, Vec<MediaSource>) {
        (self.fetcher.clone(), self.sources.clone())
    }

    pub(crate) fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        &self.wake
    }

    pub(crate) fn resize(&mut self, size: ImageSize) -> bool {
        if self.size.covers(size) {
            return false;
        }
        for (index, source) in self.sources.iter().enumerate() {
            if crate::ui::media::image::sized_by_forge(source) {
                self.release(index);
            }
        }
        self.size = size;
        self.refresh()
    }

    pub(crate) fn refresh(&mut self) -> bool {
        self.wake.drain();
        let mut changed = false;
        for (index, source) in self.sources.iter().enumerate() {
            match self.interactions[index].demand.poll() {
                Visibility::Hidden => continue,
                Visibility::Leaving => {
                    self.release(index);
                    if matches!(
                        self.loaded[index],
                        Loaded::Ready(..)
                            | Loaded::Failed(ImageError::Asset(aqua::ImageAssetError::OverBudget))
                    ) {
                        self.loaded[index] = Loaded::Loading(image_aspect(&self.loaded[index]));
                        changed = true;
                    }
                    continue;
                }
                Visibility::Visible => {}
            }
            match &self.loaded[index] {
                Loaded::Ready(_, asked) if asked.covers(self.size) => continue,
                Loaded::Failed(_) => continue,
                Loaded::Ready(..) | Loaded::Loading(_) => {}
            }
            let wake = crate::ui::media::wake_on(&self.wake);
            let answer = self.loader.preview(
                &self.fetcher,
                source,
                &format!("image-{index}"),
                self.size,
                self.waiters[index],
                wake,
            );
            let next = match (answer, &self.loaded[index]) {
                (None, Loaded::Ready(shown, asked)) => Loaded::Ready(shown.clone(), *asked),
                (None, Loaded::Loading(_) | Loaded::Failed(_)) => continue,
                (Some(Ok(image)), _) => Loaded::Ready(image, self.size),
                (Some(Err(_)), Loaded::Ready(shown, _)) => Loaded::Ready(shown.clone(), self.size),
                (Some(Err(error)), Loaded::Loading(_) | Loaded::Failed(_)) => Loaded::Failed(error),
            };
            let same = match (&self.loaded[index], &next) {
                (Loaded::Ready(a, _), Loaded::Ready(b, _)) => a.handle.id() == b.handle.id(),
                (Loaded::Failed(a), Loaded::Failed(b)) => a == b,
                _ => false,
            };
            changed |= !same;
            self.loaded[index] = next;
        }
        changed
    }

    pub(crate) fn retry(&mut self, index: usize) -> bool {
        let Some(source) = self.sources.get(index) else {
            return false;
        };
        if !matches!(&self.loaded[index], Loaded::Failed(error) if error.retryable()) {
            return false;
        }
        let key = cache_key(&self.fetcher, source, &format!("image-{index}"), self.size);
        self.fetcher.resources().forget::<ImageLoader>(&key);
        self.loaded[index] = Loaded::Loading(16.0 / 9.0);
        self.refresh();
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one image view across its load, failure and open states"
    )]
    pub(crate) fn view(
        &self,
        block: &ImageBlock,
        theme: &ArtisanTheme,
        id: &str,
        width: f32,
        emit: &Rc<dyn Fn(Action)>,
    ) -> Result<aqua_ui::element::Element, &'static str> {
        if !width.is_finite() || width <= 0.0 {
            return Err("Image gallery needs its measured content width.");
        }
        let aspects: Vec<_> = self.loaded.iter().map(image_aspect).collect();
        let mut root = Container::column()
            .width(Length::Pct(100.0))
            .spaced(Space::S8);
        let mut index = 0;
        for line in layout::rows(&aspects, width, Space::S8.px()) {
            let mut row = Container::new().width(width).spaced(Space::S8);
            for shown_width in line.widths {
                let height = line.height;
                let picture = &block.images[index];
                let loaded = &self.loaded[index];
                let alt = Some(picture.alt.as_str())
                    .filter(|alt| !alt.trim().is_empty())
                    .unwrap_or_else(|| match loaded {
                        Loaded::Failed(error) => error.summary(),
                        Loaded::Ready(..) | Loaded::Loading(_) => picture.src.raw(),
                    });
                let slot = index;
                let retry =
                    matches!(loaded, Loaded::Failed(error) if error.retryable()).then(|| {
                        let retry = Rc::clone(emit);
                        Button::text(
                            format!("{id}-retry-{index}"),
                            *theme,
                            ButtonTone::Neutral,
                            "Try again",
                        )
                        .size(ButtonSize::Sm)
                        .on_activate(move |_| retry(Action::Retry(slot)))
                        .build()
                    });
                let surface = match loaded {
                    Loaded::Ready(image, _) => image.surface,
                    Loaded::Loading(_) | Loaded::Failed(_) => ImageSurface::Opaque,
                };
                let mut frame = MediaFrame::picture(
                    theme,
                    surface,
                    shown_width,
                    height,
                    content(loaded, theme, shown_width, height, retry),
                )
                .with_key(format!("{id}-image-{index}"))
                .role(aqua_core::Role::Image)
                .aria_label(alt.to_owned());
                let activation = match loaded {
                    Loaded::Ready(image, _) => Some(Action::Open {
                        index: slot,
                        image: image.handle.clone(),
                    }),
                    Loaded::Loading(_) | Loaded::Failed(_) => None,
                };
                let opens_on_press = matches!(loaded, Loaded::Ready(..));
                let interaction = &self.interactions[index];
                let down = Rc::clone(interaction);
                let menu = Rc::clone(interaction);
                let key_anchor = Rc::clone(interaction);
                let entered = Rc::clone(interaction);
                let keyed = Rc::clone(emit);
                let requested = Rc::clone(emit);
                let copied = Rc::clone(emit);
                frame =
                    frame
                        .on_input(InputKind::PointerEnter, EventPhase::Bubble, move |event| {
                            entered.anchor.set(Some(menu_anchor(event.bounds)));
                            InputResponse::default()
                        })
                        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                            let position = menu_anchor(event.bounds);
                            key_anchor.anchor.set(Some(position));
                            let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                                return InputResponse::default();
                            };
                            let action = if opens_context_menu(key) {
                                Some(Action::CopyPath {
                                    index: slot,
                                    position,
                                })
                            } else if matches!(
                                key.key,
                                aqua_core::Key::Char(' ')
                                    | aqua_core::Key::Named(aqua_core::NamedKey::Enter)
                            ) {
                                activation.clone()
                            } else {
                                None
                            };
                            let Some(action) = action else {
                                return InputResponse::default();
                            };
                            keyed(action);
                            InputResponse {
                                stop_propagation: true,
                                ..InputResponse::handled()
                            }
                        })
                        .on_accessibility_request(move |request| {
                            if request == AccessibilityRequest::ShowContextMenu {
                                requested(Action::CopyPath {
                                    index: slot,
                                    position: menu.anchor.get().unwrap_or(aqua_core::Point::ZERO),
                                });
                            }
                        })
                        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
                            match &event.input {
                                RoutedInput::Native(InputEvent::PointerDown(
                                    pointer,
                                    PointerButton::Secondary,
                                )) => {
                                    copied(Action::CopyPath {
                                        index: slot,
                                        position: pointer.position,
                                    });
                                    InputResponse {
                                        stop_propagation: true,
                                        ..InputResponse::handled()
                                    }
                                }
                                RoutedInput::Native(InputEvent::PointerDown(
                                    pointer,
                                    PointerButton::Primary,
                                )) if opens_on_press => {
                                    down.pressed.set(Some(pointer.contact));
                                    InputResponse {
                                        focus: aqua_ui::input::FocusRequest::Focus,
                                        stop_propagation: true,
                                        ..InputResponse::handled()
                                    }
                                }
                                RoutedInput::ClipboardPaste(_)
                                | RoutedInput::ClipboardCut
                                | RoutedInput::TextVertical { .. }
                                | RoutedInput::TextMotion { .. }
                                | RoutedInput::Native(_)
                                | RoutedInput::PointerEnter(_)
                                | RoutedInput::PointerLeave(_)
                                | RoutedInput::TextPointer { .. }
                                | RoutedInput::TextContext { .. }
                                | RoutedInput::TextRangeActivated { .. }
                                | RoutedInput::FilesDropped { .. }
                                | RoutedInput::DragEnter { .. }
                                | RoutedInput::DragOver { .. }
                                | RoutedInput::DragLeave { .. }
                                | RoutedInput::Drop { .. }
                                | RoutedInput::DragEnd { .. } => InputResponse::default(),
                            }
                        });
                match loaded {
                    Loaded::Ready(image, _) => {
                        let image = image.handle.clone();
                        let cancelled = Rc::clone(interaction);
                        let left = Rc::clone(interaction);
                        let released = Rc::clone(interaction);
                        let activate = Rc::clone(emit);
                        let access = Rc::clone(emit);
                        let accessible_image = image.clone();
                        frame = frame
                            .role(aqua_core::Role::Button)
                            .aria_label(format!("{alt}. Open image preview"))
                            .focusable(true)
                            .cursor(aqua_core::CursorIcon::Pointer)
                            .on_accessibility_activate(move || {
                                access(Action::Open {
                                    index: slot,
                                    image: accessible_image.clone(),
                                });
                            })
                            .on_input(InputKind::PointerLeave, EventPhase::Bubble, move |_| {
                                left.pressed.set(None);
                                InputResponse::default()
                            })
                            .on_input(InputKind::PointerCancel, EventPhase::Bubble, move |_| {
                                cancelled.pressed.set(None);
                                InputResponse::default()
                            })
                            .on_input(InputKind::PointerUp, EventPhase::Bubble, move |event| {
                                let pressed = released.pressed.take();
                                if let RoutedInput::Native(InputEvent::PointerUp(
                                    pointer,
                                    PointerButton::Primary,
                                )) = &event.input
                                    && pressed == Some(pointer.contact)
                                    && event.bounds.contains(pointer.position)
                                {
                                    activate(Action::Open {
                                        index: slot,
                                        image: image.clone(),
                                    });
                                    return InputResponse::handled();
                                }
                                InputResponse::default()
                            });
                    }
                    Loaded::Failed(
                        ImageError::Load(MediaLoadError::Fetch(_))
                        | ImageError::Asset(_)
                        | ImageError::Cancelled,
                    ) => {
                        frame = frame.role(aqua_core::Role::Group);
                    }
                    Loaded::Loading(_)
                    | Loaded::Failed(ImageError::Load(
                        MediaLoadError::Invalid | MediaLoadError::TooLarge,
                    )) => {}
                }
                row = row.child(
                    Container::column()
                        .width(shown_width)
                        .child(frame)
                        .child(interaction.demand.probe(&self.wake))
                        .build(),
                );
                index += 1;
            }
            root = root.child(row.build());
        }
        Ok(root.build())
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "image dimensions are bounded by the decoder"
)]
fn image_aspect(image: &Loaded) -> f32 {
    match image {
        Loaded::Loading(aspect) => *aspect,
        Loaded::Ready(image, _) => {
            let (width, height) = image.dimensions;
            width as f32 / height as f32
        }
        Loaded::Failed(_) => 16.0 / 9.0,
    }
}

fn content(
    image: &Loaded,
    theme: &ArtisanTheme,
    width: f32,
    height: f32,
    retry: Option<aqua_ui::element::Element>,
) -> aqua_ui::element::Element {
    match image {
        Loaded::Ready(image, _) => MediaFrame::image_content(image.handle.clone()),
        Loaded::Loading(_) | Loaded::Failed(_) => {
            let mut panel = Container::column()
                .width(width)
                .height(height)
                .spaced(Space::S4)
                .padded(Space::S12)
                .style(
                    Style::new()
                        .align(aqua_ui::AlignItems::CENTER)
                        .justify(aqua_ui::JustifyContent::CENTER)
                        .background_paint(aqua::style::BackgroundPaint::Solid(
                            theme.colors.surface.to_reference_paint(),
                        )),
                );
            let text = |value: String, color: crate::ui::theme::Oklch| {
                Text::new(value)
                    .text_style(TextRole::Label.style(theme))
                    .hsl_color(color.to_reference_text_color())
                    .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                    .build()
            };
            if let Loaded::Failed(error) = image {
                let title = error.summary();
                panel = panel
                    .child(IconSize::Lg.glyph(
                        editor_assets::AssetId::TABLER_FILE_OFF,
                        theme.colors.text_muted.to_reference_paint(),
                    ))
                    .child(text(title.to_owned(), theme.colors.text));
                panel = panel.children(retry);
            } else {
                panel = panel.child(text("Loading image…".to_owned(), theme.colors.text_muted));
            }
            panel.build()
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/image.rs"]
mod tests;
