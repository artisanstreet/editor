use std::rc::Rc;

use aqua_core::{Role, Size};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Key, Scroll},
    style::{Axis, Length, Style},
};
use editor_assets::AssetId;

use super::{
    kit::{
        Finish, IconButton, IconButtonSize, Space, Spaced, Surface, TextRole, surface,
        surface::backdrop as backdrop_style,
    },
    page,
    theme::ArtisanTheme,
};

const MARGIN: Space = Space::S16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DialogDismissReason {
    Escape,
    Backdrop,
    CloseButton,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Backdrop {
    Shade,
    Soft { controls: Size },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Frame {
    Bare,
    Panel,
    Stacked,
}

impl Frame {
    const fn heading_inset(self) -> Option<Space> {
        match self {
            Self::Panel => Some(Space::S4),
            Self::Stacked => Some(Space::S12),
            Self::Bare => None,
        }
    }
}

pub struct Dialog {
    id: Key,
    theme: ArtisanTheme,
    title: String,
    description: Option<String>,
    content: Element,
    dismiss: Option<Rc<dyn Fn(DialogDismissReason)>>,
    max_width: f32,
    viewport_width: Option<(f32, f32)>,
    dismissible: bool,
    frame: Frame,
    backdrop: Backdrop,
}

impl std::fmt::Debug for Dialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dialog").finish_non_exhaustive()
    }
}

impl Dialog {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the dialog stores this theme copy and paints from it when built"
    )]
    pub fn new(
        id: impl Into<Key>,
        theme: ArtisanTheme,
        title: impl Into<String>,
        content: Element,
    ) -> Self {
        Self {
            id: id.into(),
            theme,
            title: title.into(),
            description: None,
            content,
            dismiss: None,
            max_width: 560.0,
            viewport_width: None,
            dismissible: true,
            frame: Frame::Panel,
            backdrop: Backdrop::Shade,
        }
    }
    #[must_use]
    pub const fn dismissible(mut self, value: bool) -> Self {
        self.dismissible = value;
        self
    }
    #[must_use]
    pub const fn bare(mut self) -> Self {
        self.frame = Frame::Bare;
        self
    }
    #[must_use]
    pub const fn stacked(mut self) -> Self {
        self.frame = Frame::Stacked;
        self
    }
    #[must_use]
    pub const fn soft_backdrop(mut self, controls: Size) -> Self {
        self.backdrop = Backdrop::Soft { controls };
        self
    }
    #[must_use]
    pub const fn max_width(mut self, width: f32) -> Self {
        self.max_width = width;
        self.viewport_width = None;
        self
    }
    #[must_use]
    pub const fn viewport_max_width(mut self, inset: f32, maximum: f32) -> Self {
        self.viewport_width = Some((inset, maximum));
        self
    }
    #[must_use]
    pub fn on_dismiss(mut self, handler: impl Fn(DialogDismissReason) + 'static) -> Self {
        self.dismiss = Some(Rc::new(handler));
        self
    }

    fn heading(&self) -> Element {
        let theme = self.theme;
        let title = TextRole::Heading
            .text(&theme, self.title.clone())
            .style(Style::new().min_width(Length::Px(0.0)).flex_grow(1.0))
            .build()
            .role(Role::Heading(1));
        let mut close = IconButton::new(
            "dialog-close",
            theme,
            AssetId::TABLER_X,
            "Close",
            IconButtonSize::Md,
            Finish::Plain,
        )
        .disabled(!self.dismissible);
        if let Some(dismiss) = self.dismiss.clone() {
            close = close.on_activate(move |_| dismiss(DialogDismissReason::CloseButton));
        }
        let heading = Container::new().spaced(Space::S12);
        self.frame
            .heading_inset()
            .into_iter()
            .fold(heading, Spaced::padded)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::SPACE_BETWEEN),
            )
            .child(title)
            .child(close.build())
            .build()
    }

    pub fn build_panel(self, viewport: Size) -> Element {
        let theme = self.theme;
        let margin = 2.0 * MARGIN.px();
        let requested = self
            .viewport_width
            .map_or(self.max_width, |(inset, maximum)| {
                (viewport.w - inset).max(1.0).min(maximum)
            });
        let width = requested.min((viewport.w - margin).max(1.0));
        let heading = self.heading();
        let mut body = Container::column().spaced(Space::S16);
        if let Some(description) = self.description {
            body = body.child(page::note(&theme, description).build());
        }
        let body = body.child(self.content);
        let panel = match self.frame {
            Frame::Bare => body.build(),
            Frame::Panel => Surface::Dialog.build(
                &theme,
                vec![
                    Container::column()
                        .spaced(Space::S16)
                        .child(heading)
                        .child(body.build())
                        .build(),
                ],
            ),
            Frame::Stacked => {
                surface::framed(&theme, heading, vec![body.padded(Space::S6).build()])
            }
        };
        Scroll::new()
            .width(width)
            .style(
                Style::new()
                    .axis(Axis::Column)
                    .max_height(Length::Px((viewport.h - margin).max(1.0))),
            )
            .style(TextRole::Label.inherit(&theme))
            .child(panel)
            .build()
            .with_key(self.id)
            .role(Role::Dialog)
            .aria_label(self.title)
    }
}

#[must_use]
pub fn popup_options() -> aqua_ui::popup::PopupOptions {
    let mut options = aqua_ui::popup::PopupOptions::dialog();
    options.kind = aqua_ui::overlay::OverlayKind::Popover;
    options.placement.margin = 0.0;
    options.focus = aqua_ui::popup::PopupFocus::Root;
    options
}

pub struct DialogHost {
    overlay: aqua_ui::overlay::OverlayId,
    pending: Rc<std::cell::Cell<Option<DialogDismissReason>>>,
    closing: Rc<std::cell::Cell<Option<DialogDismissReason>>>,
    theme: Rc<std::cell::Cell<ArtisanTheme>>,
    rebuild: DialogRebuild,
}

impl std::fmt::Debug for DialogHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialogHost").finish_non_exhaustive()
    }
}

type DialogRebuild = Rc<dyn Fn(Element, Size) -> Element>;

#[derive(Debug, thiserror::Error)]
pub enum DialogError {
    #[error("open the dialog")]
    Open(#[source] aqua_runtime::PopupError),
    #[error("refresh the dialog {overlay:?}")]
    Refresh {
        overlay: aqua_ui::overlay::OverlayId,
        #[source]
        source: aqua_runtime::PopupError,
    },
}

impl DialogHost {
    pub fn open(
        app: &mut aqua::UiApp,
        owner: aqua_core::NodeId,
        mut dialog: Dialog,
    ) -> Result<Self, DialogError> {
        use aqua_ui::overlay::{CloseReason, DismissPolicy};
        let viewport = app.viewport();
        let theme = Rc::new(std::cell::Cell::new(dialog.theme));
        let frame = dialog.frame;
        let backdrop = dialog.backdrop;
        let dismissible = dialog.dismissible;
        let callback = dialog.dismiss.take();
        let pending = Rc::new(std::cell::Cell::new(None));
        let closing = Rc::new(std::cell::Cell::new(None));
        let id = dialog.id.clone();
        let title = dialog.title.clone();
        let description = dialog.description.clone();
        let max_width = dialog.max_width;
        let viewport_width = dialog.viewport_width;
        let render_pending = Rc::clone(&pending);
        let render_theme = Rc::clone(&theme);
        let rebuild: DialogRebuild = Rc::new(move |content, viewport| {
            let queue = Rc::clone(&render_pending);
            let dialog = Dialog {
                id: id.clone(),
                theme: render_theme.get(),
                title: title.clone(),
                description: description.clone(),
                content,
                dismiss: Some(Rc::new(move |reason| queue.set(Some(reason)))),
                max_width,
                viewport_width,
                dismissible,
                frame,
                backdrop,
            };
            dialog_root(dialog, viewport, Rc::clone(&render_pending))
        });
        let root = rebuild(dialog.content, viewport);
        let reason = Rc::clone(&closing);
        let mut options = popup_options();
        options.at = Some(aqua_core::Point::ZERO);
        options.placement.centered = false;
        options.placement.align = aqua_ui::overlay::Align::Start;
        options.dismiss = if dismissible {
            DismissPolicy::ESCAPE_ONLY
        } else {
            DismissPolicy::MANUAL
        };
        options.on_close = Some(Rc::new(move |closed| {
            let resolved = match closed {
                CloseReason::Escape => Some(DialogDismissReason::Escape),
                CloseReason::Requested => reason.take(),
                CloseReason::OutsidePress
                | CloseReason::AncestorClosed
                | CloseReason::OwnerRemoved => None,
            };
            if let (Some(reason), Some(callback)) = (resolved, &callback) {
                callback(reason);
            }
        }));
        let overlay = app
            .open_popup(owner, root, options)
            .map_err(DialogError::Open)?;
        Ok(Self {
            overlay,
            pending,
            closing,
            theme,
            rebuild,
        })
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the dialog host's theme cell stores this copy for its next rebuild"
    )]
    pub fn set_theme(&self, theme: ArtisanTheme) {
        self.theme.set(theme);
    }

    pub fn refresh_content(
        &self,
        app: &mut aqua::UiApp,
        content: Element,
    ) -> Result<(), DialogError> {
        let viewport = app.viewport();
        app.refresh_popup(self.overlay, (self.rebuild)(content, viewport))
            .map_err(|source| DialogError::Refresh {
                overlay: self.overlay,
                source,
            })
    }

    pub fn dispose(self, app: &mut aqua::UiApp) {
        self.pending.set(None);
        self.closing.set(None);
        app.close_popup(self.overlay);
    }

    pub fn sync(&self, app: &mut aqua::UiApp) {
        if let Some(reason) = self.pending.take() {
            self.closing.set(Some(reason));
            if !app.close_popup(self.overlay) {
                self.closing.set(None);
            }
        }
    }

    pub fn is_open(&self, app: &aqua::UiApp) -> bool {
        app.host().is_open(self.overlay)
    }
}

fn dialog_root(
    dialog: Dialog,
    viewport: Size,
    pending: Rc<std::cell::Cell<Option<DialogDismissReason>>>,
) -> Element {
    use aqua_core::DisplayItem;
    use aqua_ui::element::Canvas;
    let theme = dialog.theme;
    let bare = dialog.frame == Frame::Bare;
    let backdrop = dialog.backdrop;
    let dismissible = dialog.dismissible;
    let panel = dialog.build_panel(viewport);
    let shade = Style::new().background_paint(aqua::style::BackgroundPaint::Solid(
        theme
            .colors
            .black
            .at(super::theme::Opacity::Shade)
            .to_reference_paint(),
    ));
    let mut root = Container::new().width(viewport.w).height(viewport.h).style(
        Style::new()
            .align(AlignItems::CENTER)
            .justify(JustifyContent::CENTER),
    );
    match backdrop {
        Backdrop::Shade => {
            root = root.style(if bare { shade } else { backdrop_style(&theme) });
        }
        Backdrop::Soft { controls } => {
            let shade = theme
                .colors
                .black
                .at(super::theme::Opacity::SettingsBackdrop)
                .to_paint();
            for area in blurred_areas(viewport, controls) {
                let pane = Canvas::new()
                    .style(Style::new().absolute_at(Some(area.x), Some(area.y), None, None))
                    .width(area.w)
                    .height(area.h)
                    .on_paint(move |bounds| {
                        vec![
                            DisplayItem::BackdropBlur {
                                bounds,
                                radius: 4.0,
                            },
                            DisplayItem::Rect {
                                bounds,
                                radius: 0.0,
                                fill: shade,
                                border_width: 0.0,
                                border_color: aqua_core::Oklch::TRANSPARENT,
                                shadow: None,
                            },
                        ]
                    })
                    .build();
                root = root.child(if dismissible {
                    backdrop_events(pane, Rc::clone(&pending))
                } else {
                    pane
                });
            }
        }
    }
    let mut root = root.child(panel).build();
    if dismissible {
        root = backdrop_events(root, pending);
    }
    root
}

#[must_use]
pub fn blurred_areas(viewport: Size, controls: Size) -> Vec<aqua_core::Rect> {
    let controls = Size {
        w: controls.w.clamp(0.0, viewport.w),
        h: controls.h.clamp(0.0, viewport.h),
    };
    let beside = aqua_core::Rect {
        x: 0.0,
        y: 0.0,
        w: viewport.w - controls.w,
        h: controls.h,
    };
    let below = aqua_core::Rect {
        x: 0.0,
        y: controls.h,
        w: viewport.w,
        h: viewport.h - controls.h,
    };
    [beside, below]
        .into_iter()
        .filter(|area| area.w > 0.0 && area.h > 0.0)
        .collect()
}

fn backdrop_events(
    element: Element,
    pending: Rc<std::cell::Cell<Option<DialogDismissReason>>>,
) -> Element {
    use aqua_core::{InputEvent, PointerButton};
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
    let pressed = Rc::new(std::cell::Cell::new(false));
    let down = Rc::clone(&pressed);
    element
        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
            if event.target == event.current_target
                && matches!(
                    &event.input,
                    RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Primary))
                )
            {
                down.set(true);
            }
            InputResponse::default()
        })
        .on_input(InputKind::PointerUp, EventPhase::Bubble, move |event| {
            if pressed.replace(false)
                && event.target == event.current_target
                && matches!(
                    &event.input,
                    RoutedInput::Native(InputEvent::PointerUp(_, PointerButton::Primary))
                )
            {
                pending.set(Some(DialogDismissReason::Backdrop));
            }
            InputResponse::default()
        })
}
