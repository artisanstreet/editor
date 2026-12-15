use super::Surface;
use crate::ui::carved::face::Outline;
use crate::ui::chrome::card::Surfaces;
use crate::ui::kit::divider::Divider;
use crate::ui::kit::hover::Hover;
use crate::ui::kit::row::{Row, RowKind};
use crate::ui::theme::ArtisanTheme;
use aqua_core::geometry::CornerRadii;
use aqua_core::{BackgroundPaint, DisplayItem, Insets, Point, Rect, vector::PathCommand};
use aqua_ui::element::{Canvas, Container, Element};
use aqua_ui::style::{Length, Style};

const CARD: Surface = Surface::Card;
const HIGHLIGHT: f32 = 2.0;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Band {
    Only,
    First,
    Middle,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sides {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Sides {
    #[must_use]
    pub fn apply_padding(self, style: Style) -> Style {
        style.padding_insets(Insets {
            left: self.left,
            right: self.right,
            top: self.top,
            bottom: self.bottom,
        })
    }
}

impl Band {
    #[must_use]
    pub const fn of(first: bool, last: bool) -> Self {
        match (first, last) {
            (true, true) => Self::Only,
            (true, false) => Self::First,
            (false, true) => Self::Last,
            (false, false) => Self::Middle,
        }
    }

    #[must_use]
    const fn opens(self) -> bool {
        matches!(self, Self::Only | Self::First)
    }

    #[must_use]
    const fn closes(self) -> bool {
        matches!(self, Self::Only | Self::Last)
    }

    #[must_use]
    pub fn inset(self, depth: f32) -> Sides {
        let end = |closed: bool| if closed { depth } else { 0.0 };
        Sides {
            top: end(self.opens()),
            right: depth,
            bottom: end(self.closes()),
            left: depth,
        }
    }

    #[must_use]
    pub fn padding(self) -> Sides {
        self.inset(CARD.padding_px())
    }

    #[must_use]
    pub fn corners(self, radius: f32) -> CornerRadii {
        let top = if self.opens() { radius } else { 0.0 };
        let bottom = if self.closes() { radius } else { 0.0 };
        CornerRadii {
            top_left: top,
            top_right: top,
            bottom_left: bottom,
            bottom_right: bottom,
        }
    }

    fn trace(self, bounds: Rect, inset: f32) -> Option<Vec<PathCommand>> {
        use PathCommand::{Line, Move};
        let left = inset;
        let right = bounds.w - inset;
        let top = if self.opens() { inset } else { 0.0 };
        let bottom = bounds.h - if self.closes() { inset } else { 0.0 };
        if right <= left || bottom <= top {
            return None;
        }
        let radius = (CARD.radius_px() - inset)
            .max(0.0)
            .min((right - left) * 0.5)
            .min((bottom - top) * 0.5);
        let arc = |x, y| {
            let to = Point::new(x, y);
            if radius <= 0.0 {
                return Line(to);
            }
            PathCommand::Arc {
                radii: Point::new(radius, radius),
                rotation_radians: 0.0,
                large: false,
                sweep: true,
                to,
            }
        };
        let start = if self.closes() {
            bottom - radius
        } else {
            bottom
        };
        let mut commands = vec![Move(Point::new(left, start))];
        if self.opens() {
            commands.extend([
                Line(Point::new(left, top + radius)),
                arc(left + radius, top),
                Line(Point::new(right - radius, top)),
                arc(right, top + radius),
            ]);
        } else {
            commands.extend([Line(Point::new(left, top)), Move(Point::new(right, top))]);
        }
        commands.push(Line(Point::new(right, start)));
        if self.closes() {
            commands.extend([
                arc(right - radius, bottom),
                Line(Point::new(left + radius, bottom)),
                arc(left, start),
            ]);
        }
        Some(commands)
    }

    fn outline(self, theme: &ArtisanTheme) -> Element {
        let (from, to) = match self {
            Self::Only => (0.0, 1.0),
            Self::First => (0.0, 0.5),
            Self::Middle => (0.5, 0.5),
            Self::Last => (0.5, 1.0),
        };
        let outline = Outline::of(theme).section(from, to);
        Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .scroll_stable()
            .on_paint(move |bounds| {
                outline
                    .paths(bounds, |inset| self.trace(bounds, inset))
                    .map(|path| DisplayItem::VectorPath {
                        transformed_window_logical_bounds: bounds,
                        path,
                    })
                    .collect()
            })
            .build()
            .exclude_from_hit_testing()
    }

    #[must_use]
    pub fn build(self, theme: &ArtisanTheme, selected: bool, content: Element) -> Element {
        let surfaces = Surfaces::of(theme);
        let padding = self.padding();
        let pad = RowKind::Form.pad();
        let fill = selected.then(|| {
            Container::new()
                .style(Hover::Neutral.style(theme))
                .style(
                    Style::new()
                        .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .radius(Length::Px(Row::radius_in(CARD))),
                )
                .build()
                .exclude_from_hit_testing()
        });
        let row = Container::column()
            .style(Style::new().padding_insets(Insets {
                left: pad.x.px(),
                right: pad.x.px(),
                top: pad.y.px(),
                bottom: pad.y.px(),
            }))
            .children(fill)
            .child(content)
            .build();
        let rule = (!self.opens()).then(|| Divider::Rule.build(theme, padding.left - HIGHLIGHT));
        Container::column()
            .width(Length::Pct(100.0))
            .style(
                padding.apply_padding(
                    Style::new()
                        .corners(self.corners(CARD.radius_px()))
                        .background_paint(BackgroundPaint::Solid(surfaces.bg.to_reference_paint())),
                ),
            )
            .children(rule)
            .child(row)
            .child(self.outline(theme))
            .build()
    }
}
