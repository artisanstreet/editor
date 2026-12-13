use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, DisplayItem, GradientColorSpace, Insets, Point,
    Rect, Transform2D,
    vector::{FillRule, PathCommand, PathPaint, VectorPath},
};
use aqua_ui::{
    element::{Canvas, Container, Element},
    style::{ClipPath, Length, Style},
};
use std::{cell::Cell, rc::Rc, sync::Arc};

mod arrival;

pub use arrival::MessageArrival;

use super::{
    carved::face::Outline,
    kit::{Surface, TextRole},
    sticker::Sticker,
    theme::ArtisanTheme,
};

pub const SURFACE: Surface = Surface::Bubble;
const LIP: &str = "artisan-message-slip-lip";
const MESSAGE_RADIUS: f32 = 20.0;
const MESSAGE_TAIL_HEIGHT: f32 = 7.0;

#[derive(Clone, Copy, Debug)]
enum Face {
    Slip,
    Message,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentPosition {
    Single,
    Head,
    Body,
    Tail,
}

impl SegmentPosition {
    pub const fn for_index(index: usize, count: usize) -> Self {
        match (index == 0, index + 1 >= count) {
            (true, true) => Self::Single,
            (true, false) => Self::Head,
            (false, true) => Self::Tail,
            (false, false) => Self::Body,
        }
    }

    const fn first(self) -> bool {
        matches!(self, Self::Single | Self::Head)
    }

    const fn last(self) -> bool {
        matches!(self, Self::Single | Self::Tail)
    }

    const fn outline_span(self) -> (f32, f32) {
        match self {
            Self::Single => (0.0, 1.0),
            Self::Head => (0.0, 0.5),
            Self::Body => (0.5, 0.5),
            Self::Tail => (0.5, 1.0),
        }
    }
}

fn segment_outline(theme: &ArtisanTheme, position: SegmentPosition) -> Outline {
    let (from, to) = position.outline_span();
    Outline::of(theme).section(from, to)
}

#[derive(Debug)]
pub struct ChatBubbleSegment {
    theme: ArtisanTheme,
    position: SegmentPosition,
    content: Element,
    answer: bool,
    lip: Option<Element>,
    selector: Option<String>,
    sticker: Option<Sticker>,
    arrival: Option<MessageArrival>,
    face: Face,
}

impl ChatBubbleSegment {
    pub const MAX_WIDTH: f32 = 576.0;

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the bubble segment stores this theme copy and paints from it when built"
    )]
    pub fn new(theme: ArtisanTheme, position: SegmentPosition, content: Element) -> Self {
        Self {
            theme,
            position,
            content,
            answer: false,
            lip: None,
            selector: None,
            sticker: None,
            arrival: None,
            face: Face::Slip,
        }
    }

    #[must_use]
    pub const fn answer(mut self) -> Self {
        self.answer = true;
        self
    }

    #[must_use]
    pub fn lip(mut self, lip: Option<Element>) -> Self {
        self.lip = lip;
        self
    }

    #[must_use]
    pub fn arrival(mut self, arrival: Option<MessageArrival>) -> Self {
        self.arrival = arrival;
        self
    }

    #[must_use]
    pub const fn message(mut self) -> Self {
        self.face = Face::Message;
        self
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one bubble build with its layers, segment corners and content insets"
    )]
    pub fn build(self) -> Element {
        let first = self.position.first();
        let last = self.position.last();
        let (face, radius, leading_space, tail_height) = match self.face {
            Face::Slip => (
                slip_face(&self.theme, self.position),
                SURFACE.radius_px(),
                22.0,
                0.0,
            ),
            Face::Message => (
                message_face(&self.theme, self.position, self.arrival),
                MESSAGE_RADIUS,
                16.0,
                if last { MESSAGE_TAIL_HEIGHT } else { 0.0 },
            ),
        };
        let mut column = Container::column()
            .style(
                Style::new()
                    .max_width(Length::Px(Self::MAX_WIDTH))
                    .align(aqua_ui::AlignItems::STRETCH),
            )
            .child(face);
        if self.answer || self.position != SegmentPosition::Single {
            column = column.style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .min_width(Length::Px(0.0)),
            );
        }
        if let Some(lip) = self.lip {
            column = column.child(
                Container::new()
                    .style(
                        Style::new()
                            .align_self(aqua_ui::AlignSelf::END)
                            .min_height(Length::Px(30.0))
                            .max_width(Length::Pct(100.0))
                            .margin_insets(Insets {
                                left: 24.0,
                                ..Insets::default()
                            })
                            .padding_insets(Insets {
                                top: 5.0,
                                right: 10.0,
                                bottom: 4.0,
                                left: 10.0,
                            })
                            .align(aqua_ui::AlignItems::CENTER),
                    )
                    .child(lip)
                    .build()
                    .debug_selector(LIP),
            );
        }
        let pad = SURFACE.padding_px();
        let corners = CornerRadii {
            top_left: if first { radius } else { 0.0 },
            top_right: if first { radius } else { 0.0 },
            bottom_left: if last { radius } else { 0.0 },
            bottom_right: if last { radius } else { 0.0 },
        };
        let mut style = Style::new()
            .max_width(Length::Px(Self::MAX_WIDTH))
            .corners(corners)
            .padding_insets(Insets {
                left: leading_space,
                right: 16.0,
                top: if first { pad } else { 0.0 },
                bottom: if last { pad + tail_height } else { 0.0 },
            })
            .text_style(TextRole::Prose.style(&self.theme))
            .hsl_text_color(self.theme.colors.text.to_reference_text_color())
            .text_wrap(true);
        if self.position != SegmentPosition::Single {
            style = style.width(Length::Pct(100.0));
        }
        if self.answer {
            style = style.width(Length::Pct(100.0)).min_width(Length::Px(0.0));
        }
        let mut frame = Container::new().style(style).child(self.content);
        if let Some(arrival) = self.arrival {
            frame = frame.style(arrival.content_style(self.position));
        }
        if let Some(sticker) = &self.sticker {
            let layers = sticker.layers(&self.theme, corners, last);
            frame = if tail_height > 0.0 {
                frame.child(
                    Container::new()
                        .style(Style::new().absolute_at(
                            Some(0.0),
                            Some(0.0),
                            Some(0.0),
                            Some(tail_height),
                        ))
                        .children(layers)
                        .build()
                        .exclude_from_hit_testing(),
                )
            } else {
                frame.children(layers)
            };
        }
        let element = column.child(frame.build()).build();
        let element = match &self.sticker {
            Some(sticker) => element.style(sticker.style()),
            None => element,
        };
        if let Some(selector) = self.selector {
            element.debug_selector(selector)
        } else {
            element
        }
    }
}

fn message_face(
    theme: &ArtisanTheme,
    position: SegmentPosition,
    arrival: Option<MessageArrival>,
) -> Element {
    let fill = slip_fill(theme, position.first());
    let outline = segment_outline(theme, position);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let bounds = arrival.map_or(bounds, |frame| frame.bounds(bounds, position));
            let Some(commands_local) = message_path(bounds, position, 0.0, true) else {
                return Vec::new();
            };
            let path = Arc::new(VectorPath {
                commands_local,
                origin_window_logical: bounds.origin(),
                element_transform: Transform2D::IDENTITY,
                style: PathPaint::Fill {
                    rule: FillRule::NonZero,
                },
                background: fill,
            });
            std::iter::once(path)
                .chain(outline.paths(bounds, |inset| message_path(bounds, position, inset, false)))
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
pub(crate) fn message_clip(width: f32, height: f32) -> Option<ClipPath> {
    if width.min(height - MESSAGE_TAIL_HEIGHT) < 2.0 * MESSAGE_TAIL_HEIGHT {
        return None;
    }
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        w: width,
        h: height,
    };
    Some(ClipPath {
        size: aqua_core::Size::new(width, height),
        commands: message_path(bounds, SegmentPosition::Single, 0.0, true)?.into(),
    })
}

pub(crate) fn message_rim(theme: &ArtisanTheme) -> Element {
    let outline = segment_outline(theme, SegmentPosition::Single);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            outline
                .paths(bounds, |inset| {
                    message_path(bounds, SegmentPosition::Single, inset, false)
                })
                .map(|path| DisplayItem::VectorPath {
                    transformed_window_logical_bounds: bounds,
                    path,
                })
                .collect()
        })
        .build()
        .exclude_from_hit_testing()
}

fn message_path(
    bounds: Rect,
    position: SegmentPosition,
    inset: f32,
    fill: bool,
) -> Option<Vec<PathCommand>> {
    use PathCommand::{Arc, Close, Cubic, Line, Move};
    let top = if position.first() { inset } else { 0.0 };
    let right = bounds.w - inset;
    let bottom = if position.last() {
        bounds.h - MESSAGE_TAIL_HEIGHT - inset
    } else {
        bounds.h
    };
    let radius = (MESSAGE_RADIUS - inset)
        .min((right - inset) * 0.5)
        .min((bottom - top) * 0.5);
    if radius <= 0.0 {
        return None;
    }
    let point = Point::new;
    let arc = |x, y| Arc {
        radii: point(radius, radius),
        rotation_radians: 0.0,
        large: false,
        sweep: true,
        to: point(x, y),
    };
    let mut path = if position.first() {
        vec![
            Move(point(inset + radius, top)),
            Line(point(right - radius, top)),
            arc(right, top + radius),
        ]
    } else if fill {
        vec![Move(point(inset, top)), Line(point(right, top))]
    } else {
        vec![Move(point(right, top))]
    };
    if position.last() {
        let tail = |x: f32, y: f32| point(x.mul_add(-radius, right), bottom + y);
        path.extend([
            Line(point(right, bottom - radius)),
            Cubic {
                first: tail(0.0, -radius * 0.55),
                second: tail(0.12, -radius * 0.30),
                to: tail(0.27, -radius * 0.18),
            },
            Cubic {
                first: tail(0.43, -1.0),
                second: tail(0.26, 5.0 - inset),
                to: tail(0.35, MESSAGE_TAIL_HEIGHT - inset),
            },
            Cubic {
                first: tail(0.61, 7.0 - inset),
                second: tail(0.76, 1.0),
                to: tail(1.0, 0.0),
            },
            Line(point(inset + radius, bottom)),
            arc(inset, bottom - radius),
        ]);
    } else {
        path.push(Line(point(right, bottom)));
        path.push(if fill {
            Line(point(inset, bottom))
        } else {
            Move(point(inset, bottom))
        });
    }
    if position.first() {
        path.extend([Line(point(inset, top + radius)), arc(inset + radius, top)]);
    } else {
        path.push(Line(point(inset, top)));
    }
    if fill {
        path.push(Close);
    }
    Some(path)
}

fn slip_face(theme: &ArtisanTheme, position: SegmentPosition) -> Element {
    let (first, last) = (position.first(), position.last());
    let fill = slip_fill(theme, first);
    let outline = segment_outline(theme, position);
    let lip = Rc::new(Cell::new(None));
    let measured = Rc::clone(&lip);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_prepaint(move |tree, canvas| {
            measured.set(
                tree.get(canvas)
                    .and_then(|record| record.parent)
                    .and_then(|parent| tree.get(parent))
                    .and_then(|parent| {
                        parent.children.iter().copied().find(|node| {
                            tree.get(*node)
                                .and_then(|record| record.debug_selector.as_deref())
                                == Some(LIP)
                        })
                    })
                    .and_then(|node| tree.rect(node)),
            );
        })
        .on_paint(move |bounds| {
            let (lip_width, lip_height) = lip.get().map_or((0.0, 0.0), |lip: Rect| (lip.w, lip.h));
            let shape = SlipShape {
                width: bounds.w,
                height: bounds.h,
                lip_width,
                lip_height,
                first,
                last,
            };
            if !bounds.w.is_finite()
                || !bounds.h.is_finite()
                || bounds.w <= 0.0
                || bounds.h <= lip_height
            {
                return Vec::new();
            }
            let path = Arc::new(VectorPath {
                commands_local: shape.trace(0.0, true),
                origin_window_logical: bounds.origin(),
                element_transform: Transform2D::IDENTITY,
                style: PathPaint::Fill {
                    rule: FillRule::NonZero,
                },
                background: fill,
            });
            std::iter::once(path)
                .chain(outline.paths(bounds, |inset| Some(shape.trace(inset, false))))
                .map(|path| DisplayItem::VectorPath {
                    transformed_window_logical_bounds: bounds,
                    path,
                })
                .collect()
        })
        .build()
        .exclude_from_hit_testing()
}

fn slip_fill(theme: &ArtisanTheme, first: bool) -> BackgroundPaint {
    let foot = if theme.colors.mode.is_dark() { 4 } else { 3 };
    let top = theme.colors.gray.step(if first { foot + 1 } else { foot });
    let bottom = theme.colors.gray.step(foot);
    BackgroundPaint::LinearGradient {
        angle: 180.0,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: top.to_reference_paint(),
            },
            BackgroundStop {
                percentage: 1.0,
                color: bottom.to_reference_paint(),
            },
        ],
    }
}

struct SlipShape {
    width: f32,
    height: f32,
    lip_width: f32,
    lip_height: f32,
    first: bool,
    last: bool,
}

impl SlipShape {
    #[expect(
        clippy::while_float,
        reason = "the tooth count is a rounded whole number of at least three, so the countdown ends on 0.0 exactly"
    )]
    fn trace(&self, inset: f32, fill: bool) -> Vec<PathCommand> {
        use PathCommand::{Close, Line, Move};
        let outer_top = self.lip_height;
        let outer_span = self.height - outer_top;
        let body_top = outer_top + if self.first { inset } else { 0.0 };
        let bottom = (self.height - if self.last { inset } else { 0.0 }).max(body_top);
        let right = (self.width - inset).max(inset);
        let teeth = (outer_span / 8.0).round().max(3.0);
        let stride = outer_span / teeth;
        let slope = 4.0 / (stride * 0.5).max(0.25);
        let peak = inset * slope.hypot(1.0);
        let valley = 4.0 + peak;
        let edge = inset.mul_add(-slope, valley);
        let radius = (10.0 - inset)
            .min((bottom - body_top) * 0.5)
            .min(right * 0.5);
        let line = |x, y| Line(Point::new(x, y));
        let arc = |radius, sweep, x, y| {
            if radius > 0.0 {
                PathCommand::Arc {
                    radii: Point::new(radius, radius),
                    rotation_radians: 0.0,
                    large: false,
                    sweep,
                    to: Point::new(x, y),
                }
            } else {
                line(x, y)
            }
        };
        let mut path = Vec::new();
        if self.first && outer_top > 0.0 {
            let top = inset;
            let lip_left = (self.width - self.lip_width + inset)
                .max(valley + 8.0)
                .min(right);
            let cap = (9.5 - inset)
                .min((right - lip_left) * 0.5)
                .min(outer_top * 0.5);
            let shoulder = (9.0 + inset)
                .min((lip_left - edge).max(0.0))
                .min(outer_top - cap);
            path.extend([
                Move(Point::new(edge, body_top)),
                line(lip_left - shoulder, body_top),
                arc(shoulder, false, lip_left, body_top - shoulder),
                line(lip_left, top + cap),
                arc(cap, true, lip_left + cap, top),
                line(right - cap, top),
                arc(cap, true, right, top + cap),
            ]);
        } else if self.first {
            path.extend([
                Move(Point::new(edge, body_top)),
                line(right - radius, body_top),
                arc(radius, true, right, body_top + radius),
            ]);
        } else if fill {
            path.extend([Move(Point::new(edge, body_top)), line(right, body_top)]);
        } else {
            path.push(Move(Point::new(right, body_top)));
        }
        if self.last {
            path.extend([
                line(right, bottom - radius),
                arc(radius, true, right - radius, bottom),
                line(edge, bottom),
            ]);
        } else if fill {
            path.extend([line(right, bottom), line(edge, bottom)]);
        } else {
            path.extend([line(right, bottom), Move(Point::new(edge, bottom))]);
        }
        let mut tooth = teeth;
        while tooth > 0.0 {
            let crest = (tooth - 0.5).mul_add(stride, outer_top);
            let root = (tooth - 1.0).mul_add(stride, outer_top);
            if crest < bottom && crest > body_top {
                path.push(line(peak, crest));
            }
            if root > body_top && root < bottom {
                path.push(line(valley, root));
            }
            tooth -= 1.0;
        }
        path.push(line(edge, body_top));
        if fill {
            path.push(Close);
        }
        path
    }
}
