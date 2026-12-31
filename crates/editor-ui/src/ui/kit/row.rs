use crate::ui::kit::bare_button;
use crate::ui::kit::control::focus_ring;
use crate::ui::kit::hover::live;
use crate::ui::kit::surface::Surface;
use crate::ui::kit::tokens::{IconSize, Space, TextRole, concentric};
use crate::ui::theme::{ArtisanTheme, Oklch, Opacity};
use aqua_core::{CursorIcon, Insets, Role};
use aqua_text::overflow::OverflowMode;
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element, Key, Text};
use aqua_ui::style::{Length, Style};

const HINT_DELAY: f64 = 0.5;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Density {
    Regular,
    Dense,
    Tall,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Row {
    MenuItem,
    ListItem(Density),
    Heading,
    ListHeading,
    Key,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RowKind {
    Fixed(Row),
    Form,
}

impl From<Row> for RowKind {
    fn from(row: Row) -> Self {
        Self::Fixed(row)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Pad {
    pub x: Space,
    pub y: Space,
}

impl Row {
    pub fn status_dot(color: Oklch) -> Container {
        let diameter = Space::S6.px();
        Container::new()
            .width(diameter)
            .height(diameter)
            .radius(diameter / 2.0)
            .style(super::surface::solid(color))
    }

    #[must_use]
    pub const fn pad(self) -> Pad {
        RowKind::Fixed(self).pad()
    }

    #[must_use]
    fn lines(self, theme: &ArtisanTheme) -> f32 {
        match self {
            Self::ListItem(Density::Tall) => {
                TextRole::Label.line_px(theme) + TextRole::Caption.line_px(theme)
            }
            Self::MenuItem | Self::ListItem(_) | Self::Heading | Self::ListHeading | Self::Key => {
                RowKind::Fixed(self).title().line_px(theme)
            }
        }
    }

    #[must_use]
    pub const fn interactive(self) -> bool {
        RowKind::Fixed(self).interactive()
    }

    #[must_use]
    pub const fn gap(self) -> Space {
        RowKind::Fixed(self).gap()
    }

    #[must_use]
    pub fn height(self, theme: &ArtisanTheme) -> f32 {
        2.0f32.mul_add(self.pad().y.px(), self.lines(theme))
    }

    #[must_use]
    pub fn radius_in(surface: Surface) -> f32 {
        surface.child_radius().map_or_else(
            || concentric(surface.radius_px(), surface.padding_px()),
            super::tokens::radius::Radius::px,
        )
    }

    #[must_use]
    pub fn text_inset(self, surface: Surface) -> f32 {
        surface.padding_px() + self.pad().x.px()
    }
}

impl RowKind {
    #[must_use]
    pub(crate) const fn pad(self) -> Pad {
        let (x, y) = match self {
            Self::Fixed(Row::MenuItem) => (Space::S12, Space::S8),
            Self::Fixed(Row::ListItem(Density::Regular | Density::Tall)) => (Space::S8, Space::S8),
            Self::Fixed(Row::ListItem(Density::Dense)) => (Space::S4, Space::S4),
            Self::Fixed(Row::Heading | Row::Key) => (Space::S12, Space::S6),
            Self::Fixed(Row::ListHeading) => (Space::S8, Space::S6),
            Self::Form => (Space::S12, Space::S12),
        };
        Pad { x, y }
    }

    #[must_use]
    const fn title(self) -> TextRole {
        match self {
            Self::Fixed(Row::Heading | Row::ListHeading) => TextRole::Caption,
            Self::Fixed(Row::MenuItem | Row::ListItem(_) | Row::Key) | Self::Form => {
                TextRole::Label
            }
        }
    }

    #[must_use]
    const fn interactive(self) -> bool {
        matches!(self, Self::Fixed(Row::MenuItem | Row::ListItem(_)))
    }

    #[must_use]
    const fn wraps(self) -> bool {
        matches!(self, Self::Form)
    }

    #[must_use]
    const fn gap(self) -> Space {
        match self {
            Self::Form => Space::S16,
            Self::Fixed(_) => Space::S8,
        }
    }
}

enum Leading {
    Icon(Element),
    Picture(Element),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ink {
    Plain,
    Destructive,
}

pub struct RowItem {
    key: Key,
    theme: ArtisanTheme,
    row: RowKind,
    radius: f32,
    ink: Ink,
    face: Option<Element>,
    leading: Option<Leading>,
    title: String,
    detail: Option<String>,
    body: Option<Element>,
    trailing: Option<Element>,
    selected: bool,
    disabled: bool,
    role: Role,
    on_activate: Option<Box<dyn Fn()>>,
    on_hover: Option<Box<dyn Fn(bool)>>,
    hint: Option<std::rc::Rc<dyn Fn() -> Element>>,
}

impl std::fmt::Debug for RowItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowItem").finish_non_exhaustive()
    }
}

impl RowItem {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the row stores this theme copy and paints from it when built"
    )]
    pub fn new(
        key: impl Into<Key>,
        theme: ArtisanTheme,
        row: impl Into<RowKind>,
        surface: Surface,
        title: impl Into<String>,
    ) -> Self {
        let row = row.into();
        Self {
            key: key.into(),
            theme,
            row,
            radius: Row::radius_in(surface),
            ink: Ink::Plain,
            face: None,
            leading: None,
            title: title.into(),
            detail: None,
            body: None,
            trailing: None,
            selected: false,
            disabled: false,
            role: match row {
                RowKind::Fixed(Row::MenuItem) => Role::MenuItem,
                RowKind::Fixed(Row::ListItem(_) | Row::Heading | Row::ListHeading | Row::Key)
                | RowKind::Form => Role::Button,
            },
            on_activate: None,
            on_hover: None,
            hint: None,
        }
    }

    #[must_use]
    pub fn nested(mut self, outer_radius: f32, inset: f32) -> Self {
        self.radius = concentric(outer_radius, inset);
        self
    }

    #[must_use]
    pub const fn destructive(mut self) -> Self {
        self.ink = Ink::Destructive;
        self
    }

    #[must_use]
    pub fn face(mut self, face: Element) -> Self {
        self.face = Some(face);
        self
    }

    #[must_use]
    pub fn leading(mut self, element: Element) -> Self {
        self.leading = Some(Leading::Icon(element));
        self
    }

    #[must_use]
    pub(crate) fn picture(mut self, element: Element) -> Self {
        self.leading = Some(Leading::Picture(element));
        self
    }

    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    #[must_use]
    pub fn body(mut self, element: Element) -> Self {
        self.body = Some(element);
        self
    }

    #[must_use]
    pub fn trailing(mut self, element: Element) -> Self {
        self.trailing = Some(element);
        self
    }

    #[must_use]
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub const fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    #[must_use]
    pub fn on_activate(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    #[must_use]
    pub fn on_hover(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.on_hover = Some(Box::new(handler));
        self
    }

    #[must_use]
    pub fn hint(mut self, content: impl Fn() -> Element + 'static) -> Self {
        self.hint = Some(std::rc::Rc::new(content));
        self
    }

    fn text(
        theme: &ArtisanTheme,
        words: String,
        role: TextRole,
        color: Oklch,
        wraps: bool,
    ) -> Element {
        let text = Text::new(words)
            .text_style(role.style(theme))
            .hsl_color(color.to_reference_text_color());
        if wraps {
            text.wrap(true).build()
        } else {
            text.overflow(OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Px(0.0)).text_wrap(false))
                .build()
        }
    }

    fn style(&self) -> Style {
        let pad = self.row.pad();
        let style = Style::new()
            .width(Length::Pct(100.0))
            .align(AlignItems::CENTER)
            .padding_insets(Insets {
                left: pad.x.px(),
                right: pad.x.px(),
                top: pad.y.px(),
                bottom: pad.y.px(),
            })
            .radius(Length::Px(self.radius));
        match self.row {
            RowKind::Fixed(row) => style.height(Length::Px(row.height(&self.theme))),
            RowKind::Form => style,
        }
    }

    fn leading_slot(leading: Leading) -> Element {
        match leading {
            Leading::Icon(icon) => {
                let edge = IconSize::Md.px();
                Container::new()
                    .width(edge)
                    .height(edge)
                    .style(Style::new().flex_shrink(0.0).align(AlignItems::CENTER))
                    .child(icon)
                    .build()
            }
            Leading::Picture(picture) => picture,
        }
    }

    fn ink(&self) -> Oklch {
        match (self.row, self.ink) {
            (RowKind::Fixed(Row::Heading | Row::ListHeading), _) => self.theme.colors.text_muted,
            (_, Ink::Destructive) => self.theme.colors.destructive_text,
            (_, Ink::Plain) => self.theme.colors.text,
        }
    }

    fn label(&mut self) -> Element {
        let grow = Style::new().flex_grow(1.0).min_width(Length::Px(0.0));
        if let Some(body) = self.body.take() {
            return Container::new().style(grow).child(body).build();
        }
        let wraps = self.row.wraps();
        let title = Self::text(
            &self.theme,
            self.title.clone(),
            self.row.title(),
            self.ink(),
            wraps,
        );
        match self.detail.clone() {
            Some(detail) => Container::column()
                .style(grow)
                .child(title)
                .child(Self::text(
                    &self.theme,
                    detail,
                    TextRole::Caption,
                    self.theme.colors.text_muted,
                    wraps,
                ))
                .build(),
            None => Container::new().style(grow).child(title).build(),
        }
    }

    fn build_static(mut self) -> Element {
        let gap = self.row.gap().px();
        let mut row = Container::new().gap(gap).style(self.style());
        if let Some(leading) = self.leading.take() {
            row = row.child(Self::leading_slot(leading));
        }
        row = row.child(self.label());
        if self.disabled {
            row = row.opacity(Opacity::Disabled.alpha());
        }
        if let Some(trailing) = self.trailing {
            row = row.child(
                Container::new()
                    .style(Style::new().flex_shrink(0.0))
                    .child(trailing)
                    .build(),
            );
        }
        let element = row.build().with_key(self.key).aria_label(self.title);
        element.disabled(self.disabled)
    }

    #[must_use]
    pub fn build(mut self) -> Element {
        let hint = self.hint.take();
        let row = if self.row.interactive() {
            self.build_interactive()
        } else {
            self.build_static()
        };
        match hint {
            Some(content) => Container::column()
                .width(Length::Pct(100.0))
                .child(row)
                .build()
                .tooltip_with(HINT_DELAY, crate::ui::hint_card::presence(), move || {
                    content()
                }),
            None => row,
        }
    }

    fn build_interactive(mut self) -> Element {
        let mut button = bare_button().gap(self.row.gap().px()).style(self.style());
        if let Some(face) = self.face.take() {
            button = button.child(face);
        }
        let lit = !self.disabled;
        if lit {
            button = button.child(match self.ink {
                Ink::Plain => live::layer(&self.theme, self.radius, self.selected),
                Ink::Destructive => {
                    live::destructive_layer(&self.theme, self.radius, self.selected)
                }
            });
        }
        if let Some(leading) = self.leading.take() {
            button = button.child(Self::leading_slot(leading));
        }
        button = button.child(self.label());
        if let Some(trailing) = self.trailing {
            button = button.child(trailing);
        }
        if self.disabled {
            button = button.opacity(Opacity::Disabled.alpha());
        } else if let Some(handler) = self.on_activate {
            button = button.on_activate(handler);
        }
        let element = button
            .build()
            .with_key(self.key)
            .aria_label(self.title)
            .disabled(self.disabled);
        let element = element
            .role(self.role)
            .aria_selected(self.selected)
            .focusable(!self.disabled);
        let element = if self.disabled {
            element
        } else {
            live::track(
                element
                    .cursor(CursorIcon::Pointer)
                    .focus_visible_style(focus_ring(&self.theme)),
            )
        };
        match self.on_hover {
            Some(handler) => element.on_hover_change(handler),
            None => element,
        }
    }
}
