use crate::conversation::compaction::{CompactionFrame, CompactionPhase, eased};
use aqua_core::{DisplayItem, Rect, scene::TextShimmer};
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element, Text},
    style::{Length, Style},
};
use artisan_api::{Item, ItemKind, ModelSwitch, NamedModel, Status};
use editor_ui::{
    form::Form,
    kit::{IconSize, Space, Spaced, TextRole},
    motion::MotionCurve,
    shimmer_text::sweep,
    theme::ArtisanTheme,
};

const SHIMMER_KEY: &str = "compaction-shimmer";
const RULE_LINE: f32 = 1.0;
const PULSE_LENGTH: f32 = 56.0;
const ROLE: TextRole = TextRole::Prose;
const MODEL_MIN: f32 = 60.0;

#[expect(
    clippy::disallowed_types,
    reason = "the compaction rule is an animated painted guide: it draws in and carries a travelling pulse"
)]
fn rule(frame: CompactionFrame, left: bool, theme: &ArtisanTheme) -> Element {
    let theme = *theme;
    Canvas::new()
        .height(RULE_LINE)
        .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
        .on_paint(move |bounds| {
            let line = |x, width, color| DisplayItem::BackgroundPaint {
                bounds: Rect {
                    x,
                    y: bounds.y,
                    w: width,
                    h: RULE_LINE,
                },
                corners: aqua_core::CornerRadii::uniform(0.0),
                background: aqua::style::BackgroundPaint::Solid(color),
            };
            let length = bounds.w * frame.draw;
            let start = if left {
                bounds.x + bounds.w - length
            } else {
                bounds.x
            };
            let mut result = vec![line(start, length, theme.colors.line.to_reference_paint())];
            if let Some(pulse) = frame.pulse {
                let travel = eased(MotionCurve::SmoothOut, pulse);
                let alpha = 0.55 * (std::f32::consts::PI * pulse).sin();
                let span = (bounds.w - PULSE_LENGTH).max(0.0);
                let x = if left {
                    span.mul_add(1.0 - travel, bounds.x)
                } else {
                    span.mul_add(travel, bounds.x)
                };
                result.push(line(
                    x,
                    PULSE_LENGTH,
                    theme.colors.text.fade(alpha).to_reference_paint(),
                ));
            }
            result
        })
        .build()
}

fn text(value: impl Into<String>, theme: &ArtisanTheme) -> Element {
    Text::new(value.into())
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .style(Style::new().text_wrap(false).flex_shrink(0.0))
        .build()
}

fn shimmering(style: Style, shimmer: Option<TextShimmer>) -> Style {
    match shimmer {
        Some(shimmer) => style.text_shimmer(shimmer),
        None => style,
    }
}

fn switch_line(
    switch: &ModelSwitch,
    shimmer: Option<TextShimmer>,
    theme: &ArtisanTheme,
) -> Element {
    let intro = match theme.form {
        Form::Narrow => "From",
        Form::Short | Form::Desktop => "Changed from",
    };
    let model = |model: &NamedModel| {
        Container::new()
            .spaced(Space::S4)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .min_width(Length::Px(MODEL_MIN)),
            )
            .child(
                Container::new()
                    .style(Style::new().flex_shrink(0.0))
                    .child(IconSize::Md.glyph(
                        editor_ui::engine::engine_icon(theme, model.engine),
                        theme.colors.text.to_reference_paint(),
                    ))
                    .build(),
            )
            .child(
                Text::new(model.name.clone())
                    .hsl_color(theme.colors.text.to_reference_text_color())
                    .overflow(OverflowMode::EndEllipsis)
                    .style(Style::new().text_wrap(false).min_width(Length::Px(0.0)))
                    .build(),
            )
            .build()
    };
    Container::new()
        .spaced(Space::S6)
        .style(shimmering(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Px(0.0))
                .hsl_text_color(theme.colors.text_muted.to_reference_text_color()),
            shimmer,
        ))
        .child(text(intro, theme))
        .child(model(&switch.from))
        .child(text("to", theme))
        .child(model(&switch.to))
        .build()
}

fn displayed_phase(
    phase: CompactionPhase,
    switch: bool,
    frame: CompactionFrame,
) -> CompactionPhase {
    match frame.swap.filter(|_| !switch) {
        Some((from, swap)) if swap < 0.5 => from,
        _ => phase,
    }
}

pub fn label(
    phase: CompactionPhase,
    switch: Option<&ModelSwitch>,
    frame: CompactionFrame,
    theme: &ArtisanTheme,
    shimmer_key: Option<u64>,
) -> Element {
    let widest = if phase == CompactionPhase::Stopped {
        CompactionPhase::Stopped
    } else {
        CompactionPhase::Running
    };
    let content = |value: CompactionPhase, shimmer: Option<TextShimmer>| {
        switch.map_or_else(
            || {
                Container::new()
                    .style(shimmering(Style::new(), shimmer))
                    .child(text(value.label(), theme))
                    .build()
            },
            |switch| switch_line(switch, shimmer, theme),
        )
    };
    let placeholder = Container::new()
        .style(Style::new().opacity(0.0).min_width(Length::Px(0.0)))
        .child(content(widest, None))
        .build();
    let shown = displayed_phase(phase, switch.is_some(), frame);
    let shimmer = shimmer_key
        .filter(|_| shown == CompactionPhase::Running)
        .map(|key| sweep(theme, key));
    let (opacity, top, blur) = match frame.swap.filter(|_| switch.is_none()) {
        Some((_, swap)) if swap < 0.5 => {
            let out = eased(MotionCurve::EaseInOut, swap * 2.0);
            (1.0 - out, -4.0 * out, 2.0 * out)
        }
        Some((_, swap)) => {
            let enter = eased(MotionCurve::EaseInOut, 2.0f32.mul_add(swap, -1.0));
            (enter, 4.0 * (1.0 - enter), 2.0 * (1.0 - enter))
        }
        None if frame.label < 1.0 => (
            frame.label,
            4.0 * (1.0 - frame.label),
            3.0 * (1.0 - frame.label),
        ),
        None => (1.0, 0.0, 0.0),
    };
    let mut visible_style = Style::new()
        .absolute_at(Some(0.0), Some(top), Some(0.0), None)
        .justify(JustifyContent::CENTER)
        .opacity(opacity);
    if blur > 0.0 {
        visible_style = visible_style.content_blur(blur);
    }
    let visible = Container::new()
        .style(visible_style)
        .child(content(shown, shimmer).with_key(SHIMMER_KEY))
        .build();
    Container::new()
        .style(Style::new().min_width(Length::Px(0.0)))
        .child(placeholder)
        .child(visible)
        .build()
}

pub(crate) fn row(
    item: &Item,
    frame: CompactionFrame,
    theme: &ArtisanTheme,
    label: impl FnOnce(CompactionPhase, Option<&ModelSwitch>, CompactionFrame, ArtisanTheme) -> Element,
) -> Option<Element> {
    let ItemKind::Compaction { switch, .. } = &item.kind else {
        return None;
    };
    let phase = match item.status {
        Status::Running => CompactionPhase::Running,
        Status::Done => CompactionPhase::Done,
        Status::AwaitingUser | Status::Failed | Status::Declined | Status::Cancelled => {
            CompactionPhase::Stopped
        }
    };
    Some(
        Container::row()
            .width(Length::Pct(100.0))
            .height(ROLE.line_px(theme) * frame.open)
            .clip(true)
            .spaced(Space::S12)
            .style(ROLE.inherit(theme))
            .style(
                Style::new()
                    .min_width(Length::Pct(0.0))
                    .align(AlignItems::CENTER)
                    .hsl_text_color(theme.colors.text_muted.to_reference_text_color()),
            )
            .child(rule(frame, true, theme))
            .child(label(phase, switch.as_ref(), frame, *theme))
            .child(rule(frame, false, theme))
            .build()
            .debug_selector("compaction"),
    )
}
