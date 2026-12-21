use std::{cell::Cell, rc::Rc};

use aqua_core::{InputEvent, Key as InputKey, NamedKey, NodeId, Role};
use aqua_ui::{
    element::{Container, Element, Key},
    overlay::OverlayId,
    style::{Axis, Length, Style},
    tree::hash_key,
};
use editor_assets::AssetId;

use super::{
    asset::source_asset_glyph,
    kit::{Divider, IconSize, Row, RowItem, Surface},
    popover::{AnimatedPickerHost, Popover, PopoverError},
    rich::actions::{CopyKind, ShowCopyMenu},
    theme::ArtisanTheme,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorCopyEffect {
    Clipboard(String),
    Quote(String),
    Search(String),
    RequestFrame,
    Dismissed,
}

struct Panel {
    menu: ShowCopyMenu,
    search_icon: Option<aqua::ImageHandle>,
    theme: ArtisanTheme,
    effect: Rc<dyn Fn(ColorCopyEffect)>,
    alive: Rc<Cell<bool>>,
    pending_close: Rc<Cell<bool>>,
}

impl Panel {
    fn rows(&self) -> Element {
        let theme = self.theme;
        let mut rows =
            Container::new().style(Style::new().axis(Axis::Column).min_width(Length::Px(160.0)));
        for (index, entry) in self.menu.entries.iter().enumerate() {
            let kind = entry.kind;
            if index > 0 && !same_section(self.menu.entries[index - 1].kind, kind) {
                rows = rows.child(Divider::Rule.build(&theme, Surface::Menu.padding_px()));
            }
            let icon = Container::new()
                .width(IconSize::Md.px())
                .height(IconSize::Md.px())
                .style(Style::new().flex_shrink(0.0));
            let glyph = |asset| {
                source_asset_glyph(
                    asset,
                    IconSize::Md.px(),
                    theme.colors.text_muted.to_reference_paint(),
                )
            };
            let icon = match (kind, &self.search_icon) {
                (CopyKind::Primary, _) => icon.child(glyph(AssetId::TABLER_COPY)),
                (CopyKind::Quote, _) => icon.child(glyph(AssetId::TABLER_QUOTE)),
                (CopyKind::Search, Some(image)) => icon.child(
                    aqua_ui::element::Media::new(image.clone())
                        .width(IconSize::Md.px())
                        .height(IconSize::Md.px())
                        .fit(aqua_core::image::ImageFit::Contain)
                        .build(),
                ),
                (CopyKind::Search, None) => icon.child(glyph(AssetId::TABLER_SEARCH)),
                (CopyKind::Alternative, _) => icon,
            };
            let text = entry.text.clone();
            let select_alive = Rc::clone(&self.alive);
            let select_pending = Rc::clone(&self.pending_close);
            let select_effect = Rc::clone(&self.effect);
            let hover_alive = Rc::clone(&self.alive);
            let hover_effect = Rc::clone(&self.effect);
            let row = RowItem::new(
                format!("copy-value-{index}"),
                theme,
                Row::MenuItem,
                Surface::Menu,
                entry.label.clone(),
            )
            .leading(icon.build())
            .role(Role::MenuItem)
            .on_activate(move || {
                if select_alive.get() && !select_pending.get() {
                    select_effect(match kind {
                        CopyKind::Primary | CopyKind::Alternative => {
                            ColorCopyEffect::Clipboard(text.clone())
                        }
                        CopyKind::Quote => ColorCopyEffect::Quote(text.clone()),
                        CopyKind::Search => ColorCopyEffect::Search(text.clone()),
                    });
                    select_pending.set(true);
                    select_effect(ColorCopyEffect::RequestFrame);
                }
            })
            .on_hover(move |_| {
                if hover_alive.get() {
                    hover_effect(ColorCopyEffect::RequestFrame);
                }
            })
            .build()
            .focusable(true);
            rows = rows.child(row);
        }
        rows.build().with_key("copy-menu-rows")
    }

    fn popover(&self, viewport: aqua_core::Size) -> Popover {
        let dismiss_pending = Rc::clone(&self.pending_close);
        let dismiss_alive = Rc::clone(&self.alive);
        let dismiss_effect = Rc::clone(&self.effect);
        Popover::new(
            "copy-menu",
            "Copy value",
            self.menu.position,
            self.theme,
            self.rows(),
            viewport,
            move || {
                if dismiss_alive.get() {
                    dismiss_pending.set(true);
                    dismiss_effect(ColorCopyEffect::RequestFrame);
                }
            },
        )
    }
}

pub struct ColorCopyMenuHost {
    overlay: OverlayId,
    panel: Panel,
    popup: AnimatedPickerHost,
    return_focus: Option<NodeId>,
}

impl std::fmt::Debug for ColorCopyMenuHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColorCopyMenuHost").finish_non_exhaustive()
    }
}

impl ColorCopyMenuHost {
    #[expect(
        clippy::too_many_arguments,
        reason = "opening the menu needs its owner, colour, search icon, theme, motion and effect sink"
    )]
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the open colour menu keeps this theme copy to rebuild its rows"
    )]
    pub fn open(
        app: &mut aqua::UiApp,
        owner: NodeId,
        menu: ShowCopyMenu,
        search_icon: Option<aqua::ImageHandle>,
        theme: ArtisanTheme,
        reduced_motion: bool,
        now: f64,
        effect: impl Fn(ColorCopyEffect) + 'static,
    ) -> Result<Option<Self>, PopoverError> {
        if menu.entries.is_empty() {
            return Ok(None);
        }
        let panel = Panel {
            menu,
            search_icon,
            theme,
            effect: Rc::new(effect),
            alive: Rc::new(Cell::new(true)),
            pending_close: Rc::new(Cell::new(false)),
        };
        let (element, mut options) = panel.popover(app.viewport()).into_parts();
        options.focus = aqua_ui::popup::PopupFocus::Preserve;
        let closed_alive = Rc::clone(&panel.alive);
        let closed_effect = Rc::clone(&panel.effect);
        options.on_close = Some(Rc::new(move |_| {
            if closed_alive.replace(false) {
                closed_effect(ColorCopyEffect::Dismissed);
            }
        }));
        let return_focus = app.tree().focused();
        let mut popup = AnimatedPickerHost::open_options(app, owner, element, options, now)?;
        popup.set_reduced_motion(reduced_motion);
        let overlay = popup.overlay();
        (panel.effect)(ColorCopyEffect::RequestFrame);
        let mut host = Self {
            overlay,
            panel,
            popup,
            return_focus,
        };
        host.advance(app, now)?;
        Ok(Some(host))
    }

    fn left_behind(&self, app: &aqua::UiApp, event: &InputEvent) -> Option<bool> {
        let outside = |at: aqua_core::Point| {
            app.host()
                .service()
                .bounds(self.overlay)
                .is_none_or(|bounds| !bounds.contains(at))
        };
        match event {
            InputEvent::PointerDown(pointer, button)
                if *button != aqua_core::PointerButton::Primary && outside(pointer.position) =>
            {
                Some(true)
            }
            InputEvent::Scroll { at, .. } if outside(*at) => Some(false),
            InputEvent::Focused(false) => Some(false),
            InputEvent::PointerDown(..)
            | InputEvent::Scroll { .. }
            | InputEvent::PointerLeft
            | InputEvent::Gesture { .. }
            | InputEvent::Focused(true)
            | InputEvent::PointerMove(_)
            | InputEvent::PointerUp(..)
            | InputEvent::PointerCancel { .. }
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. } => None,
        }
    }

    fn root(&self, app: &aqua::UiApp) -> Option<NodeId> {
        app.host().popup_root(self.overlay)
    }

    pub fn is_open(&self, app: &aqua::UiApp) -> bool {
        self.panel.alive.get() && app.host().is_open(self.overlay)
    }

    pub fn dispose(self, app: &mut aqua::UiApp) {
        let focused_inside = self.holds_focus(app);
        self.popup.dispose(app);
        self.panel.alive.set(false);
        if focused_inside {
            give_back_focus(app, self.return_focus);
        }
    }

    fn holds_focus(&self, app: &aqua::UiApp) -> bool {
        let Some(root) = self.root(app) else {
            return false;
        };
        std::iter::successors(app.tree().focused(), |node| {
            app.tree().get(*node).and_then(|record| record.parent)
        })
        .any(|node| node == root)
    }

    pub fn intercept(
        &mut self,
        app: &mut aqua::UiApp,
        event: &InputEvent,
        now: f64,
    ) -> Result<bool, PopoverError> {
        if self.popup.is_closing() || app.host().service().topmost() != Some(self.overlay) {
            return Ok(false);
        }
        if self.popup.request_dismissal(app, event, now)? {
            (self.panel.effect)(ColorCopyEffect::RequestFrame);
            return Ok(true);
        }
        if let Some(consumed) = self.left_behind(app, event) {
            self.popup.begin_close(app, now)?;
            (self.panel.effect)(ColorCopyEffect::RequestFrame);
            return Ok(consumed);
        }
        let InputEvent::KeyDown(key) = event else {
            return Ok(false);
        };
        let backwards = match key.key {
            InputKey::Named(NamedKey::Down) => false,
            InputKey::Named(NamedKey::Up) => true,
            InputKey::Char(_) | InputKey::Named(_) => return Ok(false),
        };
        let Some(root) = self.root(app) else {
            return Ok(false);
        };
        let entries = self.panel.menu.entries.len();
        let mut stack = vec![root];
        let mut nodes = vec![None; entries];
        while let Some(node) = stack.pop() {
            if let Some(record) = app.tree().get(node) {
                stack.extend(record.children.iter().copied());
                for (index, slot) in nodes.iter_mut().enumerate() {
                    if record.key == Some(hash_key(Key::from(format!("copy-value-{index}")))) {
                        *slot = Some(node);
                    }
                }
            }
        }
        let focused = app.tree().focused();
        let current = nodes
            .iter()
            .position(|node| *node == focused && node.is_some());
        let next = match (current, backwards) {
            (Some(0) | None, true) => entries - 1,
            (Some(index), true) => index - 1,
            (Some(index), false) => (index + 1) % entries,
            (None, false) => 0,
        };
        Ok(nodes[next].is_some_and(|node| app.tree_mut().set_focused(Some(node))))
    }

    pub fn handle_input(
        &mut self,
        app: &mut aqua::UiApp,
        event: &InputEvent,
        now: f64,
    ) -> Result<bool, PopoverError> {
        if self.intercept(app, event, now)? {
            return Ok(true);
        }
        if app.host().service().topmost() != Some(self.overlay) {
            return Ok(false);
        }
        let handled = app.handle_input(event);
        self.advance(app, now)?;
        Ok(handled)
    }

    pub fn advance(&mut self, app: &mut aqua::UiApp, now: f64) -> Result<bool, PopoverError> {
        let focused_inside = self.holds_focus(app);
        if self.panel.pending_close.replace(false) && self.is_open(app) {
            self.popup.begin_close(app, now)?;
        } else if self.popup.is_open(app) {
            self.popup.advance(app, now)?;
        }
        if focused_inside && !self.popup.is_open(app) {
            give_back_focus(app, self.return_focus);
        }
        Ok(self.root(app).is_some() && self.popup.is_animating(app))
    }
}

fn same_section(previous: CopyKind, next: CopyKind) -> bool {
    matches!(
        (previous, next),
        (
            CopyKind::Primary | CopyKind::Quote,
            CopyKind::Primary | CopyKind::Quote
        )
    ) || previous == next
}

fn give_back_focus(app: &mut aqua::UiApp, return_focus: Option<NodeId>) {
    if let Some(node) = return_focus.filter(|node| app.tree().get(*node).is_some()) {
        app.tree_mut().set_focused(Some(node));
    }
}
