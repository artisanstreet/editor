use crate::ui::kit::{Space, Spaced, Surface, TextRole, Tone, Tooltip};
use crate::ui::rich::narrative::callout::{text, text_with_wrap};
use crate::ui::theme::{ArtisanTheme, Oklch, Opacity, RadiusStep, RadiusTokens};
use aqua_core::{Hsla, Insets};
use aqua_text::FontWeight;
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};

#[derive(Clone)]
pub(crate) struct Tick {
    pub at: f32,
    pub label: String,
}
#[derive(Clone)]
pub(crate) struct ReadoutRow {
    pub color: Option<Hsla>,
    pub label: String,
    pub value: String,
}
pub(crate) struct PlotFrame {
    pub x_ticks: Vec<Tick>,
    pub y_ticks: Vec<Tick>,
    pub y_title: Option<String>,
    pub x_title: Option<String>,
    pub y_axis_width: f32,
    pub height: f32,
}

pub(crate) fn mark_text(
    theme: &ArtisanTheme,
    value: &str,
    size: f32,
    line: f32,
    weight: FontWeight,
    color: Oklch,
    wrap: bool,
) -> Element {
    let style = aqua_text::TextStyle {
        size_px: size,
        line_height_px: line,
        weight,
        ..TextRole::Caption.style(theme)
    };
    let paint = color.to_reference_text_color();
    ui::Text::new(value.to_owned())
        .text_style(style.clone())
        .hsl_color(paint)
        .spans(vec![aqua_text::StyledSpan::new(value, style).hsl_color([
            paint.hue_degrees,
            paint.saturation,
            paint.lightness,
            paint.alpha,
        ])])
        .wrap(wrap)
        .build()
}

pub(crate) fn empty(theme: &ArtisanTheme, label: &str) -> Element {
    Surface::Callout(Tone::Neutral)
        .build(
            theme,
            vec![text(theme, label, TextRole::Label, theme.colors.text_muted)],
        )
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .min_width(Length::Px(0.0))
                .min_height(Length::Px(72.0))
                .align(aqua_ui::AlignItems::CENTER)
                .justify(aqua_ui::JustifyContent::CENTER),
        )
}

pub(crate) fn navigation(content: Element, ring: Hsla) -> Element {
    content.focus_visible_style(Style::new().hsla_border(Insets::uniform(1.0), ring, false))
}

pub(crate) fn plot_label_positioned(
    theme: &ArtisanTheme,
    x: f32,
    y: f32,
    label: &str,
    color: Hsla,
    below: bool,
) -> Element {
    let style = TextRole::Caption.style(theme);
    let label = ui::Container::new()
        .radius(RadiusTokens::value(RadiusStep::Xs))
        .style(
            Style::new()
                .max_width(Length::Px(220.0))
                .clip(true)
                .padding_insets(Insets {
                    left: 4.0,
                    right: 4.0,
                    ..Insets::default()
                })
                .background_paint(aqua::style::BackgroundPaint::Solid(
                    theme
                        .colors
                        .background
                        .at(Opacity::LabelBacking)
                        .to_reference_paint(),
                )),
        )
        .child(
            ui::Text::new(label.to_owned())
                .text_style(style)
                .hsla_color(color)
                .wrap(false)
                .build(),
        )
        .build();
    let x = x.clamp(0.0, 1.0);
    let mut row = ui::Container::row().width(Length::Pct(100.0)).style(
        Style::new().absolute_at(
            Some(0.0),
            Some(
                y.clamp(0.0, 1.0)
                    .mul_add(240.0, if below { 3.0 } else { -18.0 }),
            ),
            None,
            None,
        ),
    );
    if x > 0.7 {
        row = row.child(
            ui::Container::row()
                .width(Length::Pct(x * 100.0))
                .style(
                    Style::new()
                        .justify(aqua_ui::JustifyContent::END)
                        .padding_insets(Insets {
                            right: 2.0,
                            ..Insets::default()
                        }),
                )
                .child(label)
                .build(),
        );
    } else {
        row = row
            .child(
                ui::Container::new()
                    .width(Length::Pct(x * 100.0))
                    .style(Style::new().flex_shrink(0.0))
                    .build(),
            )
            .child(
                ui::Container::new()
                    .style(Style::new().padding_insets(Insets {
                        left: 2.0,
                        ..Insets::default()
                    }))
                    .child(label)
                    .build(),
            );
    }
    row.build()
}

pub(crate) fn readout(theme: &ArtisanTheme, x: f32, heading: &str, value: &str) -> Element {
    readout_row(theme, x, heading, "Value", value, None)
}

pub(crate) fn readout_row(
    theme: &ArtisanTheme,
    x: f32,
    heading: &str,
    label: &str,
    value: &str,
    swatch: Option<Hsla>,
) -> Element {
    readout_rows(
        theme,
        x,
        heading,
        vec![ReadoutRow {
            color: swatch,
            label: label.to_owned(),
            value: value.to_owned(),
        }],
    )
}

pub(crate) fn readout_rows(
    theme: &ArtisanTheme,
    x: f32,
    heading: &str,
    rows: Vec<ReadoutRow>,
) -> Element {
    readout_rows_at(theme, x, heading, rows, false)
}

#[expect(
    clippy::too_many_lines,
    reason = "one readout layout placing every row's swatch, label and value"
)]
pub(crate) fn readout_rows_at(
    theme: &ArtisanTheme,
    x: f32,
    heading: &str,
    rows: Vec<ReadoutRow>,
    low: bool,
) -> Element {
    let mut rendered_rows = Vec::with_capacity(rows.len());
    for item in rows {
        let swatch = item.color;
        let label = &item.label;
        let value = &item.value;
        let mut row = ui::Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(aqua_ui::AlignItems::CENTER));
        if let Some(color) = swatch {
            row = row.child(
                ui::Container::new()
                    .width(8.0)
                    .height(8.0)
                    .radius(RadiusTokens::value(RadiusStep::Xs))
                    .style(
                        Style::new()
                            .flex_shrink(0.0)
                            .background_paint(aqua::style::BackgroundPaint::Solid(color)),
                    )
                    .build(),
            );
        }
        let row = row
            .child(
                ui::Container::new()
                    .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                    .child(text_with_wrap(
                        theme,
                        label,
                        TextRole::Caption,
                        theme.colors.text_muted,
                        false,
                    ))
                    .build(),
            )
            .child(text_with_wrap(
                theme,
                value,
                TextRole::Caption,
                theme.colors.text,
                false,
            ))
            .build();
        rendered_rows.push(row);
    }
    let mut content = ui::Container::column().spaced(Space::S4);
    if !heading.is_empty() {
        content = content.child(text_with_wrap(
            theme,
            heading,
            TextRole::Title,
            theme.colors.text_muted,
            false,
        ));
    }
    for row in rendered_rows {
        content = content.child(row);
    }
    let content = content.build();
    let card = Surface::Tooltip(Tooltip::Card)
        .build(theme, vec![content])
        .style(
            Style::new()
                .min_width(Length::Px(140.0))
                .max_width(Length::Px(280.0))
                .flex_shrink(0.0),
        );
    let x = x.clamp(0.0, 1.0);
    let mut wrapper = ui::Container::row().style(
        Style::new()
            .absolute_at(
                Some(0.0),
                if low { None } else { Some(6.0) },
                Some(0.0),
                low.then_some(6.0),
            )
            .width(Length::Pct(100.0)),
    );
    if x > 0.55 {
        wrapper = wrapper.child(
            ui::Container::row()
                .style(
                    Style::new()
                        .width(Length::Pct(x * 100.0))
                        .justify(aqua_ui::JustifyContent::END)
                        .padding_insets(Insets {
                            right: 10.0,
                            ..Insets::default()
                        }),
                )
                .child(card)
                .build(),
        );
    } else {
        wrapper = wrapper
            .child(
                ui::Container::new()
                    .width(Length::Pct(x * 100.0))
                    .style(Style::new().flex_shrink(0.0))
                    .build(),
            )
            .child(
                ui::Container::new()
                    .style(Style::new().padding_insets(Insets {
                        left: 10.0,
                        ..Insets::default()
                    }))
                    .child(card)
                    .build(),
            );
    }
    wrapper.build().exclude_from_hit_testing()
}

pub(crate) fn tick_strip(theme: &ArtisanTheme, ticks: Vec<Tick>) -> Element {
    let mut strip = ui::Container::new().width(Length::Pct(100.0)).height(16.0);
    for tick in ticks {
        let label = ui::Container::new()
            .width(88.0)
            .height(16.0)
            .style(
                Style::new()
                    .absolute_at(Some(-44.0), Some(0.0), None, None)
                    .justify(aqua_ui::JustifyContent::CENTER)
                    .clip(true),
            )
            .child(text_with_wrap(
                theme,
                &tick.label,
                TextRole::Caption,
                theme.colors.text_muted,
                false,
            ))
            .build();
        let anchor = ui::Container::row()
            .width(Length::Pct(100.0))
            .height(16.0)
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
            .child(
                ui::Container::new()
                    .width(Length::Pct(tick.at * 100.0))
                    .style(Style::new().flex_shrink(0.0))
                    .build(),
            )
            .child(
                ui::Container::new()
                    .width(0.0)
                    .height(16.0)
                    .child(label)
                    .build(),
            )
            .build();
        strip = strip.child(anchor);
    }
    strip.build()
}

#[expect(
    clippy::too_many_lines,
    reason = "one numeric frame laying out both axes, ticks, labels and the plot area"
)]
pub(crate) fn numeric_frame_with_labels(
    theme: &ArtisanTheme,
    plot: Element,
    frame: PlotFrame,
    labels: Vec<(f32, String, Hsla)>,
) -> Element {
    let gutter_width = if labels.is_empty() { 12.0 } else { 104.0 };
    let mut gutter = ui::Container::new()
        .width(gutter_width)
        .height(frame.height)
        .style(Style::new().flex_shrink(0.0));
    for (y, value, color) in labels {
        let style = TextRole::Caption.style(theme);
        gutter = gutter.child(
            ui::Container::new()
                .height(16.0)
                .style(
                    Style::new()
                        .absolute_at(
                            Some(8.0),
                            Some(y.mul_add(frame.height, -8.0)),
                            Some(0.0),
                            None,
                        )
                        .clip(true),
                )
                .child(
                    ui::Text::new(value)
                        .text_style(style)
                        .hsla_color(color)
                        .wrap(false)
                        .build(),
                )
                .build(),
        );
    }
    let mut y_axis = ui::Container::new()
        .width(frame.y_axis_width)
        .height(frame.height)
        .style(Style::new().flex_shrink(0.0));
    for tick in frame.y_ticks {
        y_axis = y_axis.child(
            ui::Container::new()
                .height(16.0)
                .style(
                    Style::new()
                        .absolute_at(
                            Some(0.0),
                            Some(tick.at.mul_add(frame.height, -8.0)),
                            Some(8.0),
                            None,
                        )
                        .justify(aqua_ui::JustifyContent::END)
                        .clip(true),
                )
                .child(text_with_wrap(
                    theme,
                    &tick.label,
                    TextRole::Caption,
                    theme.colors.text_muted,
                    false,
                ))
                .build(),
        );
    }
    let title = |value: &str| {
        text_with_wrap(
            theme,
            value,
            TextRole::Caption,
            theme.colors.text_muted,
            false,
        )
    };
    let mut outer = ui::Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S4);
    if let Some(value) = frame.y_title {
        outer = outer.child(title(&value));
    }
    outer = outer
        .child(
            ui::Container::row()
                .width(Length::Pct(100.0))
                .height(frame.height)
                .child(y_axis.build())
                .child(
                    ui::Container::new()
                        .style(
                            Style::new()
                                .flex_grow(1.0)
                                .min_width(Length::Px(0.0))
                                .height(Length::Pct(100.0)),
                        )
                        .child(plot)
                        .build(),
                )
                .child(gutter.build())
                .build(),
        )
        .child(
            ui::Container::row()
                .width(Length::Pct(100.0))
                .child(
                    ui::Container::new()
                        .width(frame.y_axis_width)
                        .style(Style::new().flex_shrink(0.0))
                        .build(),
                )
                .child(
                    ui::Container::new()
                        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                        .child(tick_strip(theme, frame.x_ticks))
                        .build(),
                )
                .child(
                    ui::Container::new()
                        .width(gutter_width)
                        .style(Style::new().flex_shrink(0.0))
                        .build(),
                )
                .build(),
        );
    if let Some(value) = frame.x_title {
        outer = outer.child(
            ui::Container::new()
                .width(Length::Pct(100.0))
                .style(Style::new().justify(aqua_ui::JustifyContent::END))
                .child(title(&value))
                .build(),
        );
    }
    outer.build()
}

pub(crate) fn stats_hint(theme: &ArtisanTheme, heading: &str, body: &str, left: f32) -> Element {
    let content = ui::Container::column()
        .spaced(Space::S4)
        .child(text(theme, heading, TextRole::Title, theme.colors.text))
        .child(text(
            theme,
            body,
            TextRole::Caption,
            theme.colors.text_muted,
        ))
        .build();
    let card = Surface::Tooltip(Tooltip::Card)
        .build(theme, vec![content])
        .style(Style::new().width(Length::Px(260.0)));
    ui::Container::new()
        .width(260.0)
        .height(0.0)
        .style(Style::new().absolute_at(Some(left), None, None, Some(0.0)))
        .child(
            ui::Container::new()
                .width(260.0)
                .style(Style::new().absolute_at(Some(0.0), Some(8.0), None, None))
                .child(card)
                .build(),
        )
        .build()
}
