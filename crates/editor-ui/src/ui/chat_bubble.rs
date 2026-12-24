use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, DisplayItem, GradientColorSpace, Insets, Point,
    Rect, Transform2D,
    vector::{FillRule, PathCommand, PathPaint, VectorPath},
};
use aqua_ui::{
    element::{Canvas, Container, Element},
    style::{ClipPath, Length, Style},
};
use std::sync::Arc;

mod arrival;

pub use arrival::MessageArrival;

use super::{
    carved::face::Outline,
    chrome::card,
    kit::{Surface, TextRole},
    sticker::Sticker,
    theme::ArtisanTheme,
};

pub const SURFACE: Surface = Surface::Bubble;
const MESSAGE_RADIUS: f32 = 20.0;
const MESSAGE_TAIL_HEIGHT: f32 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentPosition {
    Single,
    Stacked(StackRow),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackRow {
    index: usize,
    count: usize,
}

impl SegmentPosition {
    pub const fn for_index(index: usize, count: usize) -> Self {
        if count <= 1 {
            Self::Single
        } else {
            assert!(
                index < count,
                "invariant: bubble row must be inside the message"
            );
            Self::Stacked(StackRow { index, count })
        }
    }

    #[must_use]
    pub const fn first(self) -> bool {
        matches!(
            self,
            Self::Single | Self::Stacked(StackRow { index: 0, .. })
        )
    }

    const fn last(self) -> bool {
        match self {
            Self::Single => true,
            Self::Stacked(row) => row.index + 1 == row.count,
        }
    }

    const fn outline_span(self) -> (f32, f32) {
        let start = if self.first() { 0.0 } else { 0.5 };
        let end = if self.last() { 1.0 } else { 0.5 };
        (start, end)
    }

    fn polar_face(self, bounds: Rect) -> DisplayItem {
        match self {
            Self::Single => card::polar_face(bounds, 0.0, 0.0),
            Self::Stacked(row) => card::polar_slice(bounds, row.index, row.count),
        }
    }
}

fn segment_outline(theme: &ArtisanTheme, position: SegmentPosition) -> Outline {
    let (from, to) = position.outline_span();
    Outline::of(theme).section(from, to)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Speaker {
    User,
    Outgoing,
    Answer,
    Assistant,
}

#[derive(Debug)]
pub struct ChatBubbleSegment {
    theme: ArtisanTheme,
    position: SegmentPosition,
    content: Element,
    speaker: Speaker,
    selector: Option<String>,
    sticker: Option<Sticker>,
    arrival: Option<MessageArrival>,
}

impl ChatBubbleSegment {
    pub const MAX_WIDTH: f32 = 576.0;
    const SIDE: f32 = 16.0;

    #[must_use]
    pub fn content_width(available: f32) -> f32 {
        2.0f32.mul_add(-Self::SIDE, available.min(Self::MAX_WIDTH))
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the bubble segment stores this theme copy and paints from it when built"
    )]
    pub fn new(theme: ArtisanTheme, position: SegmentPosition, content: Element) -> Self {
        Self {
            theme,
            position,
            content,
            speaker: Speaker::User,
            selector: None,
            sticker: None,
            arrival: None,
        }
    }

    #[must_use]
    pub const fn outgoing(mut self) -> Self {
        self.speaker = Speaker::Outgoing;
        self
    }

    #[must_use]
    pub const fn assistant(mut self) -> Self {
        self.speaker = Speaker::Assistant;
        self
    }

    #[must_use]
    pub const fn answer(mut self) -> Self {
        self.speaker = Speaker::Answer;
        self
    }

    #[must_use]
    pub fn arrival(mut self, arrival: Option<MessageArrival>) -> Self {
        self.arrival = arrival;
        self
    }

    pub fn build(self) -> Element {
        let first = self.position.first();
        let last = self.position.last();
        let tail_height = if last { MESSAGE_TAIL_HEIGHT } else { 0.0 };
        let fills_column =
            self.speaker == Speaker::Answer || self.position != SegmentPosition::Single;
        let width = if fills_column {
            Style::new()
                .width(Length::Pct(100.0))
                .min_width(Length::Px(0.0))
                .max_width(Length::Px(Self::MAX_WIDTH))
        } else {
            Style::new()
                .min_width(Length::Px(0.0))
                .max_width(Length::Pct(100.0))
        };
        let column = Container::column()
            .style(width.align(aqua_ui::AlignItems::STRETCH))
            .child(message_face(
                &self.theme,
                self.position,
                self.arrival,
                self.speaker,
            ));
        let pad = SURFACE.padding_px();
        let corners = CornerRadii {
            top_left: if first { MESSAGE_RADIUS } else { 0.0 },
            top_right: if first { MESSAGE_RADIUS } else { 0.0 },
            bottom_left: if last { MESSAGE_RADIUS } else { 0.0 },
            bottom_right: if last { MESSAGE_RADIUS } else { 0.0 },
        };
        let mut style = Style::new()
            .min_width(Length::Px(0.0))
            .max_width(Length::Px(Self::MAX_WIDTH))
            .corners(corners)
            .padding_insets(Insets {
                left: Self::SIDE,
                right: Self::SIDE,
                top: if first { pad } else { 0.0 },
                bottom: if last { pad + tail_height } else { 0.0 },
            })
            .text_style(TextRole::Prose.style(&self.theme))
            .hsl_text_color(self.theme.colors.text.to_reference_text_color())
            .text_wrap(true);
        if self.position != SegmentPosition::Single {
            style = style.width(Length::Pct(100.0));
        }
        if self.speaker == Speaker::Answer {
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
    speaker: Speaker,
) -> Element {
    let fill = match speaker {
        Speaker::Outgoing => BackgroundPaint::Solid(card::POLAR_INK.to_reference_paint()),
        Speaker::User | Speaker::Answer | Speaker::Assistant => {
            message_fill(theme, position.first())
        }
    };
    let outline = segment_outline(theme, position);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let bounds = arrival.map_or(bounds, |frame| frame.bounds(bounds, position));
            let Some(commands_local) = message_path(bounds, position, 0.0, true, speaker) else {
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
            let stroke = |path| DisplayItem::VectorPath {
                transformed_window_logical_bounds: bounds,
                path,
            };
            let mut items = if speaker == Speaker::Outgoing {
                vec![
                    DisplayItem::PushPathClip { bounds, path },
                    position.polar_face(bounds),
                    DisplayItem::PopClip,
                ]
            } else {
                vec![stroke(path)]
            };
            items.extend(
                outline
                    .paths(bounds, |inset| {
                        message_path(bounds, position, inset, false, speaker)
                    })
                    .map(stroke),
            );
            items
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
        commands: message_path(bounds, SegmentPosition::Single, 0.0, true, Speaker::User)?.into(),
    })
}

pub(crate) fn message_rim(theme: &ArtisanTheme) -> Element {
    let outline = segment_outline(theme, SegmentPosition::Single);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            outline
                .paths(bounds, |inset| {
                    message_path(bounds, SegmentPosition::Single, inset, false, Speaker::User)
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
    speaker: Speaker,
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
    let point = |x, y| {
        Point::new(
            if speaker == Speaker::Assistant {
                bounds.w - x
            } else {
                x
            },
            y,
        )
    };
    let arc = |x, y| Arc {
        radii: Point::new(radius, radius),
        rotation_radians: 0.0,
        large: false,
        sweep: speaker != Speaker::Assistant,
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

fn message_fill(theme: &ArtisanTheme, first: bool) -> BackgroundPaint {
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
