use super::{Action, History, UsagePage, text, token_count, truncated};
use crate::sidebar::usage::history::{Account, Identity, Period, Report};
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
    kit::{
        Button, ButtonSize, ButtonTone, Divider, HitArea, Hover, IconSize, Radius, Space, Spaced,
        TextRole, live,
    },
    locale,
    segmented_control::{Segment, SegmentedControl},
    theme::{ArtisanTheme, Oklch},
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
fn display(theme: &ArtisanTheme, words: String) -> Element {
    let mut style = TextRole::Heading.style(theme);
    style.size_px *= 2.6;
    style.weight = TextRole::Title.style(theme).weight;
    style.line_height_px = style.size_px * 1.24;
    TextRole::Heading
        .text(theme, words)
        .text_style(style)
        .wrap(true)
        .build()
        .role(Role::Heading(2))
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

fn swatch(color: Oklch, pattern: &'static str) -> Element {
    let ink = editor_ui::chrome::card::hex(color);
    Canvas::new().style(Style::new().width(Length::Px(32.0)).height(Length::Px(12.0)))
    .on_paint(move |bounds| vec![svg(bounds,&format!(r#"<path d="M2 6 H30" stroke="{ink}" stroke-width="3" stroke-linecap="round" stroke-dasharray="{pattern}"/>"#))]).build()
}

fn label(core: &Core, account: &Account) -> String {
    match &account.identity {
        Identity::Named(name) => name.clone(),
        Identity::Seat(id, pooled) => {
            let host = core
                .host(id)
                .expect("invariant: reports only include current hosts");
            match pooled {
                Some(seat) => format!("{} · Account {seat}", host.name),
                None => format!("{} · Primary seat", host.name),
            }
        }
    }
}

fn ranges(theme: &ArtisanTheme, period: Period, emit: &Emit) -> Element {
    let emit = Rc::clone(emit);
    SegmentedControl::new(
        "usage-period",
        *theme,
        "History range",
        period,
        Segment::new(Period::Week, "7 days"),
    )
    .options([
        Segment::new(Period::Month, "30 days"),
        Segment::new(Period::Quarter, "90 days"),
    ])
    .carved()
    .on_change(move |next| emit(Action::Period(next)))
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

fn track(theme: &ArtisanTheme, color: Oklch, fraction: f32) -> Element {
    let rail = theme.colors.text.at(editor_ui::theme::Opacity::MeterTrack);
    let count = super::METER_SEGMENTS * 4;
    let lit = super::lit_of(f64::from(fraction) * 100.0, count);
    Container::row()
        .width(Length::Pct(100.0))
        .height(super::METER_HEIGHT)
        .spaced(Space::S2)
        .children(
            (0..count)
                .map(|i| super::segment(if i < lit { color } else { rail }.to_reference_paint())),
        )
        .build()
}

struct Line {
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
    let position = |i: usize| f32::from(u8::try_from(i).expect("invariant: at most 90 days"));
    let x = |i: usize| position(i) * width / position(last);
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
            dash,
            values,
        },
    ) in lines.iter().enumerate()
    {
        let mut curve = format!("M0 {}", y(values[0]));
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
            r#"<defs><linearGradient id="area{index}" x1="0" x2="0" y1="0" y2="1">
            <stop offset="0" stop-color="{stroke}" stop-opacity="0.44"/>
            <stop offset="1" stop-color="{stroke}" stop-opacity="0.025"/>
            </linearGradient></defs>
            <path d="{curve} V{} H0 Z" fill="url(#area{index})"/>"#,
            y(0)
        )
        .expect("invariant: string formatting");
        write!(outlines, r#"<path d="{curve}" fill="none" stroke="{stroke}" stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round" stroke-dasharray="{dash}"/>"#)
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
        .filter(|(key, _, _)| report.selected.as_ref().is_none_or(|a| a == *key))
        .map(|(key, color, dash)| Line {
            stroke: editor_ui::chrome::card::hex(color),
            dash,
            values: report
                .days
                .iter()
                .map(|d| d.split.get(key).copied().unwrap_or(0))
                .collect(),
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
    let row = row.children(report.days.iter().enumerate().map(|(i, point)| {
        let send = Rc::clone(emit);
        let choose = Rc::clone(emit);
        let weight = if i == 0 || i + 1 == report.days.len() {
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
                    format!("{}, {}", report.date(i), token_count(point.tokens)),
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
    let last = report.days.len() - 1;
    let dates = spread().children(
        [0, last / 3, last * 2 / 3, last]
            .map(|i| muted(theme, report.date(i).format("%b %-d").to_string())),
    );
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

fn accounts(
    theme: &ArtisanTheme,
    core: &Core,
    report: &Report,
    day: Option<usize>,
    emit: &Emit,
    compact: bool,
) -> Element {
    let mut list = Vec::new();
    for (i, (account, color, dash)) in series(theme, report).enumerate() {
        let selected = report.selected.as_ref() == Some(account);
        let name = label(core, account);
        let amount = day.map_or_else(
            || report.accounts[account].tokens(),
            |d| report.days[d].split.get(account).copied().unwrap_or(0),
        );
        let hex_label = editor_ui::chrome::card::hex(color).to_ascii_uppercase();
        let callback = Rc::clone(emit);
        let next = (!selected).then(|| account.clone());
        let title = account.engine.display_name();
        let content = Container::row()
            .spaced(Space::S12)
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .align(AlignItems::CENTER),
            )
            .child(
                if compact {
                    Container::column().spaced(Space::S2)
                } else {
                    Container::row().spaced(Space::S8)
                }
                .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
                .child(swatch(color, dash))
                .child(
                    Container::new()
                        .width(TextRole::Caption.line_px(theme) * 3.75)
                        .child(muted(theme, hex_label.clone()))
                        .build(),
                )
                .build(),
            )
            .child(IconSize::Sm.glyph(
                engine_icon(theme, account.engine),
                theme.colors.text.to_reference_paint(),
            ))
            .child(TextRole::Title.text(theme, title).build())
            .child(
                Container::row()
                    .style(flexible())
                    .child(truncated(
                        theme,
                        TextRole::Label,
                        name.clone(),
                        theme.colors.text_muted.to_reference_text_color(),
                    ))
                    .build(),
            )
            .child(
                TextRole::LabelStrong
                    .text(theme, token_count(amount))
                    .build(),
            )
            .build();

        list.push(
            Container::new()
                .height(32.0)
                .child(live::track(
                    HitArea::new(
                        format!("usage-account-{i}"),
                        theme,
                        Role::Button,
                        format!("{title} {name}, {hex_label}, {}", token_count(amount)),
                    )
                    .child(live::layer(
                        Hover::Neutral,
                        theme,
                        Radius::Field.px(),
                        selected,
                    ))
                    .child(content)
                    .on_activate(move || callback(Action::Account(next.clone())))
                    .build(),
                ))
                .build(),
        );
    }
    super::bands(theme, list)
}

fn hour_label(hour: usize) -> String {
    let clock = if hour.is_multiple_of(12) {
        12
    } else {
        hour % 12
    };
    format!("{clock} {}", if hour < 12 { "am" } else { "pm" })
}

fn clock(theme: &ArtisanTheme, hours: [u64; 24], peak: u64, hour: usize) -> Element {
    use editor_ui::chrome::card::hex;
    let mut body = String::new();
    for slot in 0..24u8 {
        let n = hours[usize::from(slot)];
        let ink = if n == peak {
            theme.colors.link
        } else {
            theme.colors.text
        };
        let angle = u16::from(slot) * 15;
        let length = ratio(n, peak) * 64.0;
        write!(body,r#"<g transform="rotate({angle} 140 140)" stroke-linecap="round"><path d="M140 74 V10" stroke="{}" stroke-width="10"/>"#,hex(theme.colors.line)).expect("invariant: string formatting");
        if n > 0 {
            write!(
                body,
                r#"<path d="M140 74 v-{length}" stroke="{}" stroke-width="10"/>"#,
                hex(ink)
            )
            .expect("invariant: string formatting");
        }
        body.push_str("</g>");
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
        .child(muted(theme, locale::count(peak, "run", "runs")))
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
    let title = match (tie, hour) {
        _ if report.totals.runs == 1 => format!("It started at {at}."),
        (true, _) => "You’ve got a few favorite hours.".to_owned(),
        (false, 0..=4) => format!("{at}. Still up?"),
        (false, 5..=8) => format!("{at}. Before coffee?"),
        (false, 9..=11) => format!("{at} is your power hour."),
        (false, 12) => "Lunch break? What lunch break?".to_owned(),
        (false, 13..=16) => format!("{at}. What afternoon slump?"),
        (false, 17..=20) => format!("{at}. The evening shift."),
        (false, _) => format!("{at}. Just one more run."),
    };
    let detail = format!(
        "You started {} between {at} and {} local time. {}",
        locale::count(peak, "run", "runs"),
        hour_label((hour + 1) % 24),
        if tie {
            "That’s tied for your busiest hour."
        } else if report.totals.runs == 1 {
            ""
        } else {
            "More than any other hour."
        }
    );
    let story = Container::column()
        .style(if compact {
            Style::new().width(Length::Pct(100.0))
        } else {
            flexible()
        })
        .spaced(Space::S12)
        .child(display(theme, title))
        .child(TextRole::Prose.text(theme, detail).wrap(true).build())
        .child(muted(
            theme,
            "Each spoke is an hour, clockwise from midnight.",
        ))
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
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144"><g transform="rotate(-90 72 72)" fill="none" stroke-width="22">"#,
    );
    let mut offset = 0.0;
    let circumference = std::f32::consts::TAU * 58.0;
    for (i, (_, n)) in shares.iter().enumerate() {
        let length = circumference * ratio(*n, total);
        if length > 0.0 {
            let stroke = editor_ui::chrome::card::hex(category(theme, i));
            let arc = length - (length * 0.05).min(2.0);
            write!(svg,r#"<circle cx="72" cy="72" r="58" stroke="{stroke}" stroke-dasharray="{arc} {circumference}" stroke-dashoffset="-{offset}"/>"#).expect("invariant: writing to a String cannot fail");
            offset += length;
        }
    }
    svg.push_str("</g></svg>");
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
    let prompt = total.input + total.cached + total.written;
    let title = if total.cached > 0 {
        format!(
            "{:.1}% of your input came from cache.",
            ratio(total.cached, prompt) * 100.0
        )
    } else {
        "Where the tokens went".to_owned()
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
        .child(display(
            theme,
            if total.cached > 0 {
                "Déjà vu.".into()
            } else {
                "The token split.".into()
            },
        ))
        .child(heading(theme, title))
        .child(
            Container::row()
                .style(Style::new().align(AlignItems::CENTER))
                .spaced(Space::S24)
                .child(ring(theme, &shares, total.tokens()))
                .child(legend.build())
                .build(),
        );
    if total.priced > 0 {
        block = block.child(muted(
            theme,
            format!(
                "Engines reported ${:.2} across {} of {} runs.",
                total.cost, total.priced, total.runs
            ),
        ));
    }
    block.build()
}

fn models(theme: &ArtisanTheme, report: &Report) -> Element {
    let mut models: Vec<_> = report.models.iter().collect();
    models.sort_by_key(|(_, tokens)| std::cmp::Reverse(**tokens));
    let mut column = Container::column()
        .spaced(Space::S12)
        .child(display(theme, "On repeat.".into()))
        .child(muted(theme, "Your most used models by token count"));
    for ((engine, model), tokens) in models {
        let label = Container::row()
            .spaced(Space::S8)
            .style(flexible().align(AlignItems::CENTER))
            .child(IconSize::Sm.glyph(
                engine_icon(theme, *engine),
                theme.colors.text.to_reference_paint(),
            ))
            .child(truncated(
                theme,
                TextRole::Label,
                model,
                theme.colors.text.to_reference_text_color(),
            ))
            .build();
        column = column
            .child(
                spread()
                    .child(label)
                    .child(muted(theme, token_count(*tokens)))
                    .build(),
            )
            .child(track(
                theme,
                engine_color(theme, *engine),
                ratio(*tokens, report.totals.tokens()),
            ));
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
            theme.colors.link
        } else {
            theme.colors.text_muted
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
                        .child(track(theme, color, ratio(count, max)))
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

fn overview(
    theme: &ArtisanTheme,
    report: &Report,
    day: Option<usize>,
    core: &Core,
    emit: &Emit,
    compact: bool,
) -> Element {
    let (title, subtitle) = match day {
        Some(index) => {
            let point = &report.days[index];
            (
                token_count(point.tokens),
                format!(
                    "{}   ·   {}",
                    report.date(index).format("%A, %b %-d"),
                    locale::count(point.runs, "run", "runs")
                ),
            )
        }
        None => (
            token_count(report.totals.tokens()),
            format!(
                "{} – {}   ·   {}   ·   {}",
                report.date(0).format("%b %-d"),
                report.today.format("%b %-d"),
                locale::count(report.totals.runs, "run", "runs"),
                report.selected.as_ref().map_or_else(
                    || "All accounts".to_owned(),
                    |account| format!(
                        "{} · {}",
                        account.engine.display_name(),
                        label(core, account)
                    )
                )
            ),
        ),
    };
    let mut summary = if compact {
        Container::column().spaced(Space::S8)
    } else {
        spread()
    }
    .child(display(
        theme,
        if day.is_none() {
            format!("{title} later…")
        } else {
            title
        },
    ));
    if report.selected.is_some() {
        let all = Rc::clone(emit);
        summary = summary.child(
            Button::text("usage-all", *theme, ButtonTone::Neutral, "All accounts")
                .size(ButtonSize::Sm)
                .on_activate(move |_| all(Action::Account(None)))
                .build(),
        );
    }
    Container::column()
        .spaced(Space::S16)
        .child(
            Container::column()
                .spaced(Space::S4)
                .child(summary.build())
                .child(muted(theme, subtitle))
                .build(),
        )
        .child(chart(theme, report, day, emit))
        .child(accounts(theme, core, report, day, emit, compact))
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
    let report = Report::collect(
        &now,
        controller.period,
        controller.selected.as_ref(),
        sources,
    );
    let mut column = Container::column().spaced(Space::S32).child(
        spread()
            .child(heading(theme, "Usage").role(Role::Heading(1)))
            .child(ranges(theme, controller.period, emit))
            .build(),
    );
    if pending > 0 {
        column = column.child(muted(theme, "Loading run history…"));
    }
    if missing > 0 {
        column = column.child(muted(
            theme,
            format!(
                "History unavailable on {}. Totals include reporting computers only.",
                locale::count(missing, "computer", "computers")
            ),
        ));
    }
    if report.totals.runs > 0 {
        let day = controller.day.filter(|d| *d < report.days.len());
        let explanation = "Includes cached tokens. Runs are grouped by local start time. Older runs without an account name stay with their original computer and seat.";
        let note = TextRole::Caption
            .text(theme, explanation)
            .hsl_color(theme.colors.text_muted.to_reference_text_color())
            .wrap(true)
            .build();
        column = column
            .child(overview(theme, &report, day, core, emit, compact))
            .child(Divider::Rule.build(theme, 0.0))
            .child(rhythm(theme, &report, compact))
            .child(Divider::Rule.build(theme, 0.0))
            .child(records(theme, &report))
            .child(Divider::Rule.build(theme, 0.0))
            .child(breakdown(theme, &report))
            .child(Divider::Rule.build(theme, 0.0))
            .child(models(theme, &report))
            .child(note);
    } else if connected > 0
        && pending == 0
        && controller
            .history
            .values()
            .any(|h| matches!(h, History::Ready(_)))
    {
        column = column
            .child(heading(theme, "No tokens reported in this period"))
            .child(muted(
                theme,
                "Try a longer range or start a run on a connected computer.",
            ));
    }
    column.build()
}
