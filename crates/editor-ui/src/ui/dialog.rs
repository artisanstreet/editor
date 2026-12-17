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
        Finish, IconButton, IconButtonSize, Space, Spaced, Surface, TextRole,
        surface::backdrop as backdrop_style,
    },
    page,
    theme::ArtisanTheme,
};

const SURFACE: Surface = Surface::Dialog;
const MARGIN: Space = Space::S16;
const PHONE_MARGIN: Space = Space::S8;
const PHONE_SHEET_MARGIN: Space = Space::S4;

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

pub struct Companion {
    pub element: Element,
    pub strip: aqua_core::Insets,
}

impl std::fmt::Debug for Companion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Companion")
            .field("strip", &self.strip)
            .finish_non_exhaustive()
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
    bare: bool,
    backdrop: Backdrop,
    companion: Option<Companion>,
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
            bare: false,
            backdrop: Backdrop::Shade,
            companion: None,
        }
    }
    #[must_use]
    pub const fn dismissible(mut self, value: bool) -> Self {
        self.dismissible = value;
        self
    }
    #[must_use]
    pub const fn bare(mut self) -> Self {
        self.bare = true;
        self
    }
    #[must_use]
    pub const fn soft_backdrop(mut self, controls: Size) -> Self {
        self.backdrop = Backdrop::Soft { controls };
        self
    }
    #[must_use]
    pub fn companion(mut self, companion: Option<Companion>) -> Self {
        self.companion = companion;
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
        Container::new()
            .spaced(Space::S12)
            .padded(Space::S4)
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
        let margin = 2.0
            * match (theme.form.phone(), self.viewport_width) {
                (false, _) => MARGIN,
                (true, None) => PHONE_MARGIN,
                (true, Some(_)) => PHONE_SHEET_MARGIN,
            }
            .px();
        let requested = self
            .viewport_width
            .map_or(self.max_width, |(inset, maximum)| {
                let inset = if theme.form.phone() { margin } else { inset };
                (viewport.w - inset).max(1.0).min(maximum)
            });
        let width = requested.min((viewport.w - margin).max(1.0));
        let heading = (!self.bare).then(|| self.heading());
        let mut frame = Container::column().spaced(Space::S16).children(heading);
        if let Some(description) = self.description {
            frame = frame.child(page::note(&theme, description).build());
        }
        let frame = frame.child(self.content).build();
        let panel = if self.bare {
            frame
        } else {
            SURFACE.build(&theme, vec![frame])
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
    options.placement.centered = false;
    options.placement.align = aqua_ui::overlay::Align::Start;
    options.at = Some(aqua_core::Point::ZERO);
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

type DialogRebuild = Rc<dyn Fn(Element, Option<Companion>, DialogSpace) -> Element>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogSpace {
    pub window: Size,
    pub area: aqua_core::Rect,
}

impl DialogSpace {
    #[must_use]
    pub fn of(app: &aqua::UiApp) -> Self {
        Self {
            window: app.viewport(),
            area: app.overlay_area(),
        }
    }

    #[must_use]
    pub fn root(self) -> Container {
        Container::new()
            .width(self.window.w)
            .height(self.window.h)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER)
                    .padding_insets(self.insets()),
            )
    }

    fn insets(self) -> aqua_core::Insets {
        aqua_core::Insets {
            left: self.area.x,
            right: self.window.w - self.area.right(),
            top: self.area.y,
            bottom: self.window.h - self.area.bottom(),
        }
    }
}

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
        let space = DialogSpace::of(app);
        let theme = Rc::new(std::cell::Cell::new(dialog.theme));
        let bare = dialog.bare;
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
        let rebuild: DialogRebuild = Rc::new(move |content, companion, space| {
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
                bare,
                backdrop,
                companion,
            };
            dialog_root(dialog, space, Rc::clone(&render_pending))
        });
        let root = rebuild(dialog.content, dialog.companion, space);
        let reason = Rc::clone(&closing);
        let mut options = popup_options();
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
        app.set_popup_uncontained(overlay, true)
            .expect("invariant: a dialog that just opened is mounted");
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
        self.refresh_beside(app, content, None)
    }

    pub fn refresh_beside(
        &self,
        app: &mut aqua::UiApp,
        content: Element,
        companion: Option<Companion>,
    ) -> Result<(), DialogError> {
        let space = DialogSpace::of(app);
        app.refresh_popup(self.overlay, (self.rebuild)(content, companion, space))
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
    mut dialog: Dialog,
    space: DialogSpace,
    pending: Rc<std::cell::Cell<Option<DialogDismissReason>>>,
) -> Element {
    use aqua_core::DisplayItem;
    use aqua_ui::element::Canvas;
    let theme = dialog.theme;
    let bare = dialog.bare;
    let backdrop = dialog.backdrop;
    let dismissible = dialog.dismissible;
    let viewport = space.window;
    let companion = dialog.companion.take();
    let strip = companion
        .as_ref()
        .map_or_else(aqua_core::Insets::default, |companion| companion.strip);
    let panel = dialog.build_panel(space.area.size());
    let shade = Style::new().background_paint(aqua::style::BackgroundPaint::Solid(
        theme
            .colors
            .black
            .at(super::theme::Opacity::Shade)
            .to_reference_paint(),
    ));
    let mut root = space.root();
    match backdrop {
        Backdrop::Shade => {
            root = root.style(if bare { shade } else { backdrop_style(&theme) });
        }
        Backdrop::Soft { controls } => {
            root = root.fill(aqua_core::Oklch::TRANSPARENT);
            let shade = theme
                .colors
                .black
                .at(super::theme::Opacity::SettingsBackdrop)
                .to_paint();
            for area in blurred_areas(viewport, controls)
                .into_iter()
                .filter_map(|area| beside_strip(area, viewport, strip))
            {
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
    let mut root = root
        .children(companion.map(|companion| companion.element))
        .child(panel)
        .build();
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

#[must_use]
pub fn beside_strip(
    area: aqua_core::Rect,
    viewport: Size,
    strip: aqua_core::Insets,
) -> Option<aqua_core::Rect> {
    let x = area.x.max(strip.left);
    let y = area.y.max(strip.top);
    let w = area.right().min(viewport.w - strip.right) - x;
    let h = area.bottom().min(viewport.h - strip.bottom) - y;
    (w > 0.0 && h > 0.0).then_some(aqua_core::Rect { x, y, w, h })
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
