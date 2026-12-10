use aqua_core::{
    BackgroundPaint, DisplayItem, Point, Transform2D,
    vector::{LineCap, LineJoin, PathCommand, PathPaint, VectorPath},
};
use aqua_ui::{
    AlignItems,
    element::{Canvas, Container, Element, Text},
    style::{Length, Style},
};
use editor_ui::{
    kit::{Space, Spaced, TextRole},
    theme::ArtisanTheme,
};
use std::sync::Arc;

const LABEL: &str = "New";
const ROLE: TextRole = TextRole::Label;
const WAVE_HEIGHT: f32 = 6.0;
const WAVE_LENGTH: f32 = 10.0;
const WAVE_SWING: f32 = 4.0;

fn wave_commands(width: f32) -> Vec<PathCommand> {
    let middle = WAVE_HEIGHT / 2.0;
    let half = WAVE_LENGTH / 2.0;
    let starts = std::iter::successors(Some(0.0_f32), |start| Some(start + half))
        .take_while(|start| start + half <= width);
    std::iter::once(PathCommand::Move(Point::new(0.0, middle)))
        .chain(
            starts
                .zip([-WAVE_SWING, WAVE_SWING].into_iter().cycle())
                .map(|(start, swing)| PathCommand::Quadratic {
                    control: Point::new(start + half / 2.0, middle + swing),
                    to: Point::new(start + half, middle),
                }),
        )
        .collect()
}

fn wave(theme: &ArtisanTheme) -> Element {
    let color = theme.colors.unread;
    Canvas::new()
        .height(WAVE_HEIGHT)
        .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
        .on_paint(move |bounds| {
            vec![DisplayItem::VectorPath {
                transformed_window_logical_bounds: bounds,
                path: Arc::new(VectorPath {
                    commands_local: wave_commands(bounds.w),
                    origin_window_logical: bounds.origin(),
                    element_transform: Transform2D::IDENTITY,
                    style: PathPaint::Stroke {
                        width: 1.0,
                        cap: LineCap::Round,
                        join: LineJoin::Round,
                        dash: Vec::new(),
                        dash_offset: 0.0,
                    },
                    background: BackgroundPaint::Solid(color.to_reference_paint()),
                }),
            }]
        })
        .build()
}

pub(crate) fn divider(theme: &ArtisanTheme) -> Element {
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S12)
        .style(ROLE.inherit(theme))
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .align(AlignItems::CENTER),
        )
        .child(wave(theme))
        .child(
            Text::new(LABEL.to_owned())
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .style(Style::new().text_wrap(false))
                .build(),
        )
        .child(wave(theme))
        .build()
        .debug_selector("unread")
}
