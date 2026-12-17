use super::{Action, History, UsagePage, text, token_count, truncated};
use crate::sidebar::usage::history::{Account, ModelMix, Report, model_mix};
use aqua_core::{DisplayItem, Role};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element},
    style::{Length, Style},
};
use artisan_api::Timestamp;
use chrono::{DateTime, Local};
use editor_core::Core;
use editor_ui::{
    engine::{engine_color, engine_icon},
    form::Form,
    kit::{Divider, HitArea, Hover, IconSize, Radius, Space, Spaced, TextRole, live},
    locale, progress,
    theme::{ArtisanTheme, Oklch, Opacity},
};
use std::{fmt::Write as _, rc::Rc, sync::Arc};

type Emit = Rc<dyn Fn(Action)>;

fn muted(theme: &ArtisanTheme, words: impl Into<String>) -> Element {
    text(
        theme,
        words,
        theme.colors.text_muted.to_reference_text_color(),
    )
}

fn muted_caption(theme: &ArtisanTheme, words: impl Into<String>) -> Element {
    TextRole::Caption
        .text(theme, words.into())
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .wrap(true)
        .build()
}

fn muted_prose(theme: &ArtisanTheme, words: String) -> Element {
    TextRole::Prose
        .text(theme, words)
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .wrap(true)
        .build()
}

fn heading(theme: &ArtisanTheme, words: impl Into<String>) -> Element {
    TextRole::Heading
        .text(theme, words.into())
        .wrap(true)
        .build()
        .role(Role::Heading(2))
}

#[expect(
    clippy::disallowed_methods,
    reason = "scale the headline metric relative to the user's heading size"
)]
fn headline(theme: &ArtisanTheme, words: String, scale: f32) -> Element {
    let mut style = TextRole::Heading.style(theme);
    style.size_px *= scale;
    style.weight = TextRole::Title.style(theme).weight;
    style.line_height_px = style.size_px * 1.24;
    TextRole::Heading
        .text(theme, words)
        .text_style(style)
        .wrap(true)
        .build()
        .role(Role::Heading(2))
}

fn display(theme: &ArtisanTheme, words: String) -> Element {
    headline(
        theme,
        words,
        if theme.form == Form::Narrow { 1.8 } else { 2.6 },
    )
}

fn spread() -> Container {
    Container::row().style(
        Style::new()
            .align(AlignItems::CENTER)
            .justify(JustifyContent::SPACE_BETWEEN),
    )
}

fn flexible() -> Style {
    Style::new().flex_grow(1.0).min_width(Length::Px(0.0))
}

fn ratio(value: u64, max: u64) -> f32 {
    let units = u128::from(value) * 10000 / u128::from(max.max(1));
    f32::from(u16::try_from(units).expect("invariant: a chart share is at most 10000 basis points"))
        / 10000.0
}

fn series<'a>(
    theme: &ArtisanTheme,
    report: &'a Report,
) -> impl Iterator<Item = (&'a Account, Oklch, &'static str)> {
    let patterns = ["none", "9 5", "1 5", "10 4 1 4", "4 4"];
    let mut previous = None;
    let mut index = 0;
    report.accounts.keys().map(move |account| {
        index = if previous == Some(account.engine) {
            (index + 1) % patterns.len()
        } else {
            0
        };
        previous = Some(account.engine);
        (
            account,
            engine_color(theme, account.engine),
            patterns[index],
        )
    })
}

fn svg(bounds: aqua_core::Rect, body: &str) -> DisplayItem {
    let source = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}">{body}</svg>"#,
        bounds.w, bounds.h
    );
    DisplayItem::SvgMask {
        bounds,
        source: source.into(),
        tint: None,
        opacity: 1.0,
    }
}

fn swatch(theme: &ArtisanTheme, color: Oklch, name: &str) -> Element {
    let slot = '\u{2003}';
    let paint = aqua_ui::tree::TextInlinePaint {
        bytes: 0..slot.len_utf8(),
        content: aqua_ui::tree::TextInlinePaintContent::Swatch {
            fill: color.to_reference_paint(),
            edge: theme
                .colors
                .text
                .at(Opacity::SwatchEdge)
                .to_reference_paint(),
            centered: true,
        },
    };
    TextRole::Label
        .text(theme, format!("{slot} {name}"))
        .inline_paints(vec![paint])
        .build()
}

fn mark(color: Oklch, width: f32, height: f32) -> Element {
    Canvas::new()
        .style(
            Style::new()
                .width(Length::Px(width))
                .height(Length::Px(height)),
        )
        .on_paint(move |bounds| vec![rect(bounds, color, 2.0)])
        .build()
}

fn rect(bounds: aqua_core::Rect, color: Oklch, radius: f32) -> DisplayItem {
    DisplayItem::Rect {
        bounds,
        radius,
        fill: color.to_paint(),
        border_width: 0.0,
        border_color: aqua_core::Oklch::TRANSPARENT,
        shadow: None,
    }
}

fn stops(theme: &ArtisanTheme, color: Oklch) -> String {
    let (offsets, shades) = progress::shades(theme, color);
    progress::gradient_stops(offsets, shades)
}

struct Line {
    shades: String,
    stroke: String,
    dash: &'static str,
    values: Vec<u64>,
}

fn plot(
    bounds: aqua_core::Rect,
    lines: &[Line],
    max: u64,
    day: Option<usize>,
    theme: &ArtisanTheme,
) -> DisplayItem {
    use editor_ui::chrome::card::hex;
    let mut body = String::new();
    let width = bounds.w;
    let height = bounds.h - 16.0;
    let last = lines[0].values.len() - 1;
    let position =
        |i: usize| f32::from(u8::try_from(i).expect("invariant: at most 120 chart points"));
    let x = |i: usize| {
        if last == 0 {
            width * 0.5
        } else {
            position(i) * width / position(last)
        }
    };
    let y = |value| (1.0 - ratio(value, max)).mul_add(height, 8.0);
    let grid = hex(theme.colors.line);
    for j in 0..=4u8 {
        let at = f32::from(j).mul_add(height / 4.0, 8.0);
        write!(
            body,
            r#"<path d="M0 {at} H{width}" stroke="{grid}" stroke-opacity="0.65"/>"#
        )
        .expect("invariant: string formatting");
    }
    let mut outlines = String::new();
    for (
        index,
        Line {
            stroke,
            shades,
            dash,
            values,
        },
    ) in lines.iter().enumerate()
    {
        let mut curve = format!("M0 {}", y(values[0]));
        if last == 0 {
            write!(curve, " H{width}").expect("invariant: string formatting");
        }
        for (i, value) in values.iter().enumerate().skip(1) {
            let mid = x(i - 1).midpoint(x(i));
            write!(
                curve,
                " C{mid} {} {mid} {} {} {}",
                y(values[i - 1]),
                y(*value),
                x(i),
                y(*value)
            )
            .expect("invariant: string formatting");
        }
        write!(
            body,
            r#"<defs><linearGradient id="rim{index}" x1="0" x2="0" y1="1" y2="0">{shades}</linearGradient><linearGradient id="area{index}" x1="0" x2="0" y1="0" y2="1">
            <stop offset="0" stop-color="{stroke}" stop-opacity="0.44"/>
            <stop offset="1" stop-color="{stroke}" stop-opacity="0.025"/>
            </linearGradient></defs>
            <path d="{curve} V{} H0 Z" fill="url(#area{index})"/>"#,
            y(0)
        )
        .expect("invariant: string formatting");
        write!(outlines, r#"<path d="{curve}" fill="none" stroke="url(#rim{index}) {stroke}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" stroke-dasharray="{dash}"/>"#)
            .expect("invariant: string formatting");
    }
    body.push_str(&outlines);
    if let Some(i) = day {
        write!(
            body,
            r#"<path d="M{} 0 V{}" stroke="{}"/>"#,
            x(i),
            bounds.h,
            hex(theme.colors.text_muted)
        )
        .expect("invariant: string formatting");
        for line in lines {
            write!(
                body,
                r#"<circle cx="{}" cy="{}" r="5" fill="{}" stroke="{}" stroke-width="2"/>"#,
                x(i),
                y(line.values[i]),
                line.stroke,
                hex(theme.colors.background)
            )
            .expect("invariant: string formatting");
        }
    }
    svg(bounds, &body)
}

fn chart(theme: &ArtisanTheme, report: &Report, day: Option<usize>, emit: &Emit) -> Element {
    let lines: Vec<_> = series(theme, report)
        .filter(|(key, _, _)| report.selected.is_none_or(|a| a == key.engine))
        .map(|(key, color, dash)| {
            let (offsets, colors) = progress::quota_colors(key.engine, theme.colors.mode.is_dark());
            Line {
                shades: progress::gradient_stops(offsets, colors),
                stroke: editor_ui::chrome::card::hex(color),
                dash,
                values: report
                    .points()
                    .map(|days| days.iter().filter_map(|d| d.split.get(key)).sum())
                    .collect(),
            }
        })
        .collect();
    let peak = lines
        .iter()
        .flat_map(|line| &line.values)
        .copied()
        .max()
        .expect("invariant: a populated report has daily values");
    let step = peak.div_ceil(4).max(1);
    let unit = 10_u64.pow(step.ilog10());
    let max = step.div_ceil(unit).saturating_mul(unit).saturating_mul(4);
    let colors = *theme;
    let row = Container::row().height(240.0).style(flexible()).child(
        Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .on_paint(move |bounds| vec![plot(bounds, &lines, max, day, &colors)])
            .build()
            .exclude_from_hit_testing(),
    );
    let row = row.children(report.points().enumerate().map(|(i, point)| {
        let send = Rc::clone(emit);
        let choose = Rc::clone(emit);
        let weight = if i == 0 || i + 1 == report.points().len() {
            0.5
        } else {
            1.0
        };
        Container::new()
            .width(Length::Pct(0.0))
            .style(flexible().flex_grow(weight))
            .child(
                HitArea::new(
                    format!("usage-day-{i}"),
                    theme,
                    Role::Button,
                    readout(report, i, point.iter().map(|d| d.tokens).sum()),
                )
                .child(
                    Container::new()
                        .width(Length::Pct(100.0))
                        .height(Length::Pct(100.0))
                        .build(),
                )
                .on_activate(move || choose(Action::Inspect(i, true)))
                .build()
                .on_hover_change(move |inside| send(Action::Inspect(i, inside))),
            )
            .build()
    }));
    axes(theme, report, row, max)
}

fn axes(theme: &ArtisanTheme, report: &Report, row: Container, max: u64) -> Element {
    let last = report.points().len() - 1;
    let ticks: Vec<usize> = if last < 3 {
        (0..=last).collect()
    } else {
        vec![0, last / 3, last * 2 / 3, last]
    };
    let format = if report.days.len() > 365 {
        "%b %Y"
    } else {
        "%b %-d"
    };
    let dates = spread().children(ticks.into_iter().map(|i| {
        let (start, end) = report.point_dates(i);
        muted(
            theme,
            if i == last { end } else { start }
                .format(format)
                .to_string(),
        )
    }));
    let scale = Container::column()
        .width(54.0)
        .height(240.0)
        .style(
            Style::new()
                .justify(JustifyContent::SPACE_BETWEEN)
                .flex_shrink(0.0),
        )
        .children((0..=4u64).rev().map(|tick| {
            let amount = token_count(max.saturating_mul(tick) / 4);
            muted(
                theme,
                amount
                    .trim_end_matches(" tokens")
                    .trim_end_matches(" token"),
            )
        }));
    Container::column()
        .spaced(Space::S8)
        .child(
            Container::row()
                .child(scale.build())
                .child(row.build())
                .build(),
        )
        .child(
            Container::row()
                .child(Container::new().width(54.0).build())
                .child(
                    dates
                        .style(flexible().justify(JustifyContent::SPACE_BETWEEN))
                        .build(),
                )
                .build(),
        )
        .build()
}

fn legend(theme: &ArtisanTheme, report: &Report, emit: &Emit) -> Element {
    let mut engines = report
        .accounts
        .keys()
        .map(|account| account.engine)
        .collect::<Vec<_>>();
    engines.dedup();
    let mut row = Container::row()
        .spaced(Space::S12)
        .style(Style::new().justify(JustifyContent::CENTER));
    for engine in engines {
        let selected = report.selected == Some(engine);
        let next = (!selected).then_some(engine);
        let callback = Rc::clone(emit);
        let name = engine.display_name();
        let content = Container::row()
            .padded(Space::S4)
            .child(swatch(theme, engine_color(theme, engine), name))
            .build();
        row = row.child(live::track(
            HitArea::new(format!("usage-harness-{name}"), theme, Role::Button, name)
                .child(live::layer(
                    Hover::Neutral,
                    theme,
                    Radius::Field.px(),
                    selected,
                ))
                .child(content)
                .on_activate(move || callback(Action::Harness(next)))
                .build_inline()
                .aria_selected(selected),
        ));
    }
    row.build()
}

fn hour_label(hour: usize) -> String {
    let clock = if hour.is_multiple_of(12) {
        12
    } else {
        hour % 12
    };
    format!("{clock}{}", if hour < 12 { "am" } else { "pm" })
}

fn clock(theme: &ArtisanTheme, hours: [u64; 24], peak: u64, hour: usize) -> Element {
    let mut body = format!(
        r#"<defs>
        <linearGradient id="normal" x1="0" x2="1">{}</linearGradient>
        <linearGradient id="peak" x1="0" x2="1">{}</linearGradient>
        </defs>"#,
        stops(theme, theme.colors.text),
        stops(theme, theme.colors.action_top),
    );
    for slot in 0..24u8 {
        let n = hours[usize::from(slot)];
        if n == 0 {
            continue;
        }
        let ink = if n == peak { "peak" } else { "normal" };
        let angle = u16::from(slot) * 15;
        let length = (ratio(n, peak) * 72.0).max(1.0);
        let top = 78.5 - length;
        write!(body,r#"<rect transform="rotate({angle} 140 140)" x="134.5" y="{top}" width="11" height="{length}" rx="4.5" fill="url(#{ink})"/>"#).expect("invariant: string formatting");
    }
    let dial = Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| vec![svg(bounds, &body)])
        .build();
    Container::column()
        .width(280.0)
        .height(280.0)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .flex_shrink(0.0),
        )
        .child(dial)
        .child(heading(theme, hour_label(hour)))
        .child(muted(theme, locale::count(peak, "thread", "threads")))
        .build()
}

fn rhythm(theme: &ArtisanTheme, report: &Report, compact: bool) -> Element {
    let hours = report.hours;
    let peak = hours.iter().copied().max().unwrap_or(0);
    let hour = hours
        .iter()
        .position(|value| *value == peak)
        .expect("invariant: there are 24 hours");
    let tie = hours.iter().filter(|value| **value == peak).count() > 1;
    let at = hour_label(hour);
    let (title, aside) = match hour {
        0..=3 => (
            "Yesterday ran late.",
            "Was this supposed to take five minutes?",
        ),
        4..=5 => ("Early bird. Or late worm?", "Did you get a genius idea?"),
        6..=8 => ("First one in.", "Did you beat the alarm?"),
        9..=11 => (
            "Business hours. How civil.",
            "Is this the part before the first meeting?",
        ),
        12..=13 => ("A working lunch.", "What’s on the menu?"),
        14..=16 => ("In broad daylight.", "Did someone cancel a meeting?"),
        17..=20 => (
            "The second shift.",
            "Is this the project you actually wanted to work on?",
        ),
        21..=23 => ("Just a quick fix.", "How late did that one go?"),
        _ => unreachable!("invariant: peak hour {hour} is a local clock hour"),
    };
    let (title, detail) = if tie {
        (
            "Too close to call.",
            format!("{at} is tied for your busiest hour to start a thread."),
        )
    } else if hours.iter().sum::<u64>() == 1 {
        (
            title,
            format!("You started your first thread at {at}. {aside}"),
        )
    } else {
        (
            title,
            format!("You are most likely to start a thread at {at}. {aside}"),
        )
    };
    let story = Container::column()
        .style(if compact {
            Style::new().width(Length::Pct(100.0))
        } else {
            flexible()
        })
        .spaced(Space::S12)
        .child(display(theme, title.to_owned()))
        .child(muted_prose(theme, detail))
        .build();
    if compact {
        Container::column()
    } else {
        Container::row()
    }
    .style(Style::new().align(AlignItems::CENTER))
    .spaced(Space::S24)
    .child(story)
    .child(clock(theme, hours, peak, hour))
    .build()
}

fn category(theme: &ArtisanTheme, index: usize) -> Oklch {
    [
        theme.colors.text,
        theme.colors.link,
        theme.colors.text_faint,
        theme.colors.text_muted,
    ][index]
}

fn ring(theme: &ArtisanTheme, shares: &[(&str, u64)], total: u64) -> Element {
    use editor_ui::chrome::card::hex;
    let light = hex(theme.colors.white);
    let shadow = hex(theme.colors.black);
    let well = hex(theme.colors.frame);
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144">
        <defs>
        <radialGradient id="glass" gradientUnits="userSpaceOnUse" cx="72" cy="72" r="69">
          <stop offset=".68" stop-color="{shadow}" stop-opacity=".52"/>
          <stop offset=".71" stop-color="{shadow}" stop-opacity=".16"/>
          <stop offset=".77" stop-color="{shadow}" stop-opacity=".02"/>
          <stop offset=".88" stop-color="{light}" stop-opacity=".08"/>
          <stop offset=".94" stop-color="{light}" stop-opacity=".30"/>
          <stop offset=".97" stop-color="{light}" stop-opacity=".04"/>
          <stop offset="1" stop-color="{shadow}" stop-opacity=".42"/>
        </radialGradient>
        <linearGradient id="reflection" x1="0" y1="0" x2=".45" y2="1">
          <stop stop-color="{light}" stop-opacity=".68"/>
          <stop offset=".39" stop-color="{light}" stop-opacity=".12"/>
          <stop offset=".4" stop-color="{light}" stop-opacity="0"/>
          <stop offset=".82" stop-color="{shadow}" stop-opacity=".12"/>
          <stop offset="1" stop-color="{light}" stop-opacity=".22"/>
        </linearGradient>
        </defs>
        <circle cx="72" cy="72" r="58" fill="none" stroke="{well}" stroke-width="26"/>
        <g transform="rotate(-90 72 72)" fill="none" stroke-width="22">"#,
    );
    let mut offset = 0.0;
    let circumference = std::f32::consts::TAU * 58.0;
    for (i, (_, n)) in shares.iter().enumerate() {
        let length = circumference * ratio(*n, total);
        if length > 0.0 {
            let color = hex(category(theme, i));
            let arc = length - (length * 0.05).min(2.0);
            write!(svg,r#"<circle cx="72" cy="72" r="58" stroke="{color}" stroke-dasharray="{arc} {circumference}" stroke-dashoffset="-{offset}"/>"#).expect("invariant: writing to a String cannot fail");
            offset += length;
        }
    }
    svg.push_str(
        r#"</g><g fill="none" stroke-width="22">
        <circle cx="72" cy="72" r="58" stroke="url(#glass)"/>
        <circle cx="72" cy="72" r="58" stroke="url(#reflection)"/>
        <circle cx="72" cy="72" r="68" stroke-width="1" stroke="url(#reflection)"/>
        </g></svg>"#,
    );
    let source: Arc<str> = svg.into();
    Canvas::new()
        .style(
            Style::new()
                .width(Length::Px(144.0))
                .height(Length::Px(144.0))
                .flex_shrink(0.0),
        )
        .on_paint(move |bounds| {
            vec![DisplayItem::SvgMask {
                bounds,
                source: Arc::clone(&source),
                tint: None,
                opacity: 1.0,
            }]
        })
        .build()
}

fn breakdown(theme: &ArtisanTheme, report: &Report) -> Element {
    let total = &report.totals;
    let shares = [
        ("New input", total.input),
        ("Cache reads", total.cached),
        ("Cache writes", total.written),
        ("Output", total.output),
    ];
    let (headline, detail) = match total.cached_input_percent() {
        Some(percent) => {
            let title = match percent {
                p if p >= 80.0 => "Responsible with tokens.",
                p if p >= 60.0 => "Keeping an eye on the bill.",
                p if p >= 40.0 => "A taste for fresh tokens.",
                p if p >= 20.0 => "Put it on the company card.",
                _ => "Money is no object.",
            };
            (
                title,
                format!(
                    "{}% of your input came from cache.",
                    locale::decimal(percent, 1)
                ),
            )
        }
        None => ("The token split.", "No input tokens reported.".to_owned()),
    };
    let mut legend = Container::column().style(flexible()).spaced(Space::S12);
    for (i, (name, value)) in shares.iter().enumerate() {
        let label = Container::row()
            .style(Style::new().align(AlignItems::CENTER))
            .spaced(Space::S8)
            .child(mark(category(theme, i), 10.0, 10.0))
            .child(TextRole::Label.text(theme, *name).build())
            .build();
        legend = legend.child(
            spread()
                .child(label)
                .child(muted(theme, token_count(*value)))
                .build(),
        );
    }
    let mut block = Container::column()
        .spaced(Space::S12)
        .child(display(theme, headline.into()))
        .child(muted_prose(theme, detail))
        .child(
            Container::row()
                .style(Style::new().align(AlignItems::CENTER))
                .spaced(Space::S24)
                .child(ring(theme, &shares, total.tokens()))
                .child(legend.build())
                .build(),
        );
    if total.priced > 0 {
        block = block.child(muted_caption(
            theme,
            format!(
                "Engines reported ${:.2} across {} of {} runs.",
                total.cost, total.priced, total.runs
            ),
        ));
    }
    block.build()
}

fn model_summary(mix: ModelMix<'_>) -> String {
    match mix {
        ModelMix::Unknown => "Your engines didn’t report any model names.".into(),
        ModelMix::Partial { count } => format!(
            "You’ve used at least {}. Some runs didn’t report a model.",
            locale::count(count, "model", "models")
        ),
        ModelMix::Only(name) => format!("You’ve used one model. {name} got every token."),
        ModelMix::Tied { count, leaders } if count == leaders => {
            format!("You’ve split your tokens evenly across {count} models.")
        }
        ModelMix::Tied { count, leaders } => {
            format!("You’ve used {count} models. {leaders} are tied for the most tokens.")
        }
        ModelMix::Favorite { count, name } => {
            format!("You’ve used {count} models, but you keep coming back to {name}.")
        }
        ModelMix::Varied { count, name } => format!(
            "You’ve spread your tokens across {count} models. Even {name} got less than 40%."
        ),
        ModelMix::Leader { count, name } => {
            format!("You’ve used {count} models. {name} takes the lead by token count.")
        }
    }
}

fn models(theme: &ArtisanTheme, report: &Report, core: &Core) -> Element {
    let mut models: Vec<_> = report
        .models
        .iter()
        .map(|((engine, id), tokens)| {
            let name = id.as_deref().map(|id| {
                super::model_name(
                    id,
                    core.hosts()
                        .filter_map(|(_, host)| host.engines.get(engine))
                        .flat_map(|status| status.models.iter()),
                )
            });
            (*engine, name, *tokens)
        })
        .collect();
    models.sort_by_key(|(_, _, tokens)| std::cmp::Reverse(*tokens));
    let mix = model_mix(
        models
            .iter()
            .map(|(_, name, tokens)| (name.as_deref(), *tokens)),
    );
    let mut column = Container::column()
        .spaced(Space::S12)
        .child(display(theme, "On repeat.".into()))
        .child(muted_prose(theme, model_summary(mix)));
    for (engine, model, tokens) in models {
        let label = Container::row()
            .spaced(Space::S8)
            .style(flexible().align(AlignItems::CENTER))
            .child(IconSize::Sm.glyph(
                engine_icon(theme, engine),
                theme.colors.text.to_reference_paint(),
            ))
            .child(truncated(
                theme,
                TextRole::Label,
                model.as_deref().unwrap_or("Unspecified model"),
                theme.colors.text.to_reference_text_color(),
            ))
            .build();
        column = column
            .child(
                spread()
                    .child(label)
                    .child(muted(theme, token_count(tokens)))
                    .build(),
            )
            .child(
                Container::row()
                    .height(progress::HEIGHT)
                    .child(progress::quota(
                        theme,
                        engine,
                        f64::from(ratio(tokens, report.totals.tokens())) * 100.0,
                    ))
                    .build(),
            );
    }
    column.build()
}

fn records(theme: &ArtisanTheme, report: &Report) -> Element {
    let (index, peak) = report
        .days
        .iter()
        .enumerate()
        .max_by_key(|(_, day)| day.tokens)
        .expect("invariant: each period contains days");
    let active = report.days.iter().filter(|day| day.runs > 0).count();
    let streak = report.streak();
    let mut column = Container::column()
        .spaced(Space::S12)
        .child(muted(theme, "Longest streak"))
        .child(display(
            theme,
            match streak {
                0 | 1 => "One day at a time.".into(),
                7 => "A whole week straight.".into(),
                _ => format!("{streak} days in a row."),
            },
        ))
        .child(
            TextRole::Prose
                .text(
                    theme,
                    format!(
                        "You showed up on {active} of {} days. Your biggest day was {} with {}.",
                        report.days.len(),
                        report.date(index).format("%A, %b %-d"),
                        token_count(peak.tokens)
                    ),
                )
                .wrap(true)
                .build(),
        );
    let max = report.weekdays.iter().copied().max().unwrap_or(0);
    for (name, count) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .into_iter()
        .zip(report.weekdays)
    {
        let color = if count == max {
            theme.colors.action_top
        } else {
            theme.colors.text
        };
        column = column.child(
            Container::row()
                .spaced(Space::S12)
                .style(Style::new().align(AlignItems::CENTER))
                .child(
                    Container::new()
                        .width(40.0)
                        .child(muted(theme, name))
                        .build(),
                )
                .child(
                    Container::column()
                        .style(flexible())
                        .height(progress::HEIGHT)
                        .child(progress::tinted(
                            theme,
                            color,
                            f64::from(ratio(count, max)) * 100.0,
                        ))
                        .build(),
                )
                .child(
                    Container::row()
                        .width(90.0)
                        .style(Style::new().justify(JustifyContent::END))
                        .child(muted(theme, locale::count(count, "run", "runs")))
                        .build(),
                )
                .build(),
        );
    }
    column.build()
}

fn readout(report: &Report, index: usize, tokens: u64) -> String {
    let (start, end) = report.point_dates(index);
    let date = if start == end {
        start.format("%b %-d, %Y").to_string()
    } else {
        format!(
            "{} – {}",
            start.format("%b %-d, %Y"),
            end.format("%b %-d, %Y")
        )
    };
    format!("{} · {date}", token_count(tokens))
}

fn overview(theme: &ArtisanTheme, report: &Report, day: Option<usize>, emit: &Emit) -> Element {
    let title = match day {
        Some(i) => readout(
            report,
            i,
            report
                .points()
                .nth(i)
                .expect("invariant: the hovered interval is in range")
                .iter()
                .map(|d| d.tokens)
                .sum(),
        ),
        None => format!("{} later…", token_count(report.totals.tokens())),
    };
    Container::column()
        .spaced(Space::S12)
        .child(headline(theme, title, 1.6))
        .child(chart(theme, report, day, emit))
        .child(legend(theme, report, emit))
        .build()
}

pub(super) fn build(
    controller: &UsagePage,
    core: &Core,
    theme: &ArtisanTheme,
    now: Timestamp,
    emit: &Emit,
    card_width: f32,
) -> Element {
    let compact = card_width < TextRole::Heading.line_px(theme) * 26.0;
    let now = DateTime::from_timestamp_millis(now)
        .expect("invariant: the editor clock fits a calendar date")
        .with_timezone(&Local);
    let mut pending = 0;
    let mut missing = 0;
    let mut connected = 0;
    let sources = core.hosts().filter_map(|(_, host)| {
        if !host.is_live() {
            missing += 1;
            return None;
        }
        connected += 1;
        match controller.history.get(&(host.id.clone(), host.instance())) {
            Some(History::Ready(rows)) => Some((&host.id, rows.as_slice())),
            Some(History::Loading) | None => {
                pending += 1;
                None
            }
            Some(History::Failed(_)) => {
                missing += 1;
                None
            }
        }
    });
    let report = Report::collect(&now, controller.selected, sources);
    let mut column = Container::column()
        .spaced(Space::S32)
        .child(heading(theme, "Usage").role(Role::Heading(1)));
    if pending > 0 {
        column = column.child(muted(theme, "Loading run history…"));
    }
    if missing > 0 {
        column = column.child(muted_caption(
            theme,
            format!(
                "History unavailable on {}. Totals include reporting computers only.",
                locale::count(missing, "computer", "computers")
            ),
        ));
    }
    if report.totals.runs > 0 {
        let has_threads = report.hours.iter().any(|n| *n > 0);
        let day = controller.day.filter(|d| *d < report.points().len());
        column = column
            .child(overview(theme, &report, day, emit))
            .child(Divider::Rule.build(theme, 0.0))
            .children(has_threads.then(|| rhythm(theme, &report, compact)))
            .children(has_threads.then(|| Divider::Rule.build(theme, 0.0)))
            .child(records(theme, &report))
            .child(Divider::Rule.build(theme, 0.0))
            .child(breakdown(theme, &report))
            .child(Divider::Rule.build(theme, 0.0))
            .child(models(theme, &report, core));
    } else if connected > 0
        && pending == 0
        && controller
            .history
            .values()
            .any(|h| matches!(h, History::Ready(_)))
    {
        column = column
            .child(heading(theme, "No tokens reported yet"))
            .child(muted_caption(
                theme,
                "Start a run on a connected computer to see your usage here.",
            ));
    }
    column.build()
}
