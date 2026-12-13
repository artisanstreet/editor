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
    engine::engine_icon,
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
    style.size_px *= 2.1;
    style.line_height_px = style.size_px * 1.24;
    TextRole::Heading
        .text(theme, words)
        .text_style(style)
        .build()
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

fn tint(theme: &ArtisanTheme, index: usize) -> Oklch {
    let order = [0, 4, 3, 2, 6, 1, 7, 5];
    theme.colors.palette[order[index % order.len()]]
}

fn account_color(theme: &ArtisanTheme, report: &Report, account: &Account) -> Oklch {
    let index = report
        .accounts
        .keys()
        .position(|a| a == account)
        .expect("invariant: every series has an account");
    tint(theme, index)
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
    let rail = theme.colors.line;
    Canvas::new()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Px(6.0)),
        )
        .on_paint(move |bounds| {
            let mut fill = bounds;
            fill.w *= fraction;
            vec![rect(bounds, rail, 3.0), rect(fill, color, 3.0)]
        })
        .build()
}

fn chart(theme: &ArtisanTheme, report: &Report, day: Option<usize>, emit: &Emit) -> Element {
    let peak = report.days.iter().map(|d| d.tokens).max().unwrap_or(0);
    let step = peak.div_ceil(4).max(1);
    let unit = 10_u64.pow(step.ilog10());
    let max = step.div_ceil(unit).saturating_mul(unit).saturating_mul(4);
    let grid = theme.colors.line;
    let row = Container::row().height(220.0).style(flexible()).child(
        Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .on_paint(move |bounds| {
                (0..=4u8)
                    .map(|step| {
                        let mut line = bounds;
                        line.y += f32::from(step) * (bounds.h - 1.0) / 4.0;
                        line.h = 1.0;
                        rect(line, grid, 0.0)
                    })
                    .collect()
            })
            .build()
            .exclude_from_hit_testing(),
    );
    let gap = if report.days.len() > 30 { 1.0 } else { 3.0 };
    let row = row.children(report.days.iter().enumerate().map(|(i, point)| {
        let values: Vec<_> = point
            .split
            .iter()
            .filter(|(key, _)| {
                report
                    .selected
                    .as_ref()
                    .is_none_or(|account| account == *key)
            })
            .map(|(key, n)| {
                let color = account_color(theme, report, key);
                (
                    ratio(*n, max),
                    if day.is_some_and(|d| d != i) {
                        color.fade(0.42)
                    } else {
                        color
                    },
                )
            })
            .collect();
        let send = Rc::clone(emit);
        let choose = Rc::clone(emit);
        let draw = Canvas::new()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .on_paint(move |bounds| {
                let mut y = bounds.y + bounds.h;
                let w = (bounds.w - gap * 2.0).clamp(1.0, 68.0);
                let x = (bounds.w - w).mul_add(0.5, bounds.x);
                let mut marks = Vec::new();
                for (share, color) in &values {
                    let h = share * bounds.h;
                    let top = y - h;
                    if h > 0.0 {
                        marks.push(rect(
                            aqua_core::Rect::from_edges(x, top, x + w, y - (h * 0.1).min(1.0)),
                            *color,
                            (h * 0.2).min(w * 0.25).min(3.0),
                        ));
                    }
                    y = top;
                }
                marks
            })
            .build()
            .exclude_from_hit_testing();
        Container::new()
            .width(Length::Pct(0.0))
            .style(flexible())
            .child(
                HitArea::new(
                    format!("usage-day-{i}"),
                    theme,
                    Role::Button,
                    format!("{}, {}", report.date(i), token_count(point.tokens)),
                )
                .child(draw)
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
        .height(220.0)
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
) -> Element {
    let mut list = Container::column().spaced(Space::S4);
    for (i, (account, total)) in report.accounts.iter().enumerate() {
        let selected = report.selected.as_ref() == Some(account);
        let name = label(core, account);
        let amount = day.map_or_else(
            || total.tokens(),
            |d| report.days[d].split.get(account).copied().unwrap_or(0),
        );
        let color = tint(theme, i);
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
            .child(mark(color, 10.0, 10.0))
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

        list = list.child(
            Container::new()
                .height(32.0)
                .child(live::track(
                    HitArea::new(
                        format!("usage-account-{i}"),
                        theme,
                        Role::Button,
                        format!("{title} {name}, {}", token_count(amount)),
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
    list.build()
}

fn hour_label(hour: usize) -> String {
    let clock = if hour.is_multiple_of(12) {
        12
    } else {
        hour % 12
    };
    format!("{clock} {}", if hour < 12 { "am" } else { "pm" })
}

fn rhythm(theme: &ArtisanTheme, report: &Report) -> Element {
    let hours = report.hours;
    let peak = hours.iter().copied().max().unwrap_or(0);
    let hour = hours
        .iter()
        .position(|value| *value == peak)
        .expect("invariant: there are 24 hours");
    let tie = hours.iter().filter(|value| **value == peak).count() > 1;
    let title = match (tie, hour) {
        _ if report.totals.runs == 1 => format!("Your first run started at {}.", hour_label(hour)),
        (true, _) => "Your day in runs".to_owned(),
        (false, 0..=4) => format!("You hit your stride at {}.", hour_label(hour)),
        (false, 5..=9) => format!("An early start. You peak at {}.", hour_label(hour)),
        (false, 20..=23) => format!("You pick up speed after dark, around {}.", hour_label(hour)),
        (false, _) => format!("Your busiest hour starts at {}.", hour_label(hour)),
    };
    let peak_label = if tie {
        "Tied for the most starts"
    } else {
        "Most starts"
    };
    let detail = format!(
        "{peak_label} · {} between {} and {} local time",
        locale::count(peak, "run", "runs"),
        hour_label(hour),
        hour_label((hour + 1) % 24)
    );
    let colors = theme.colors.palette;
    let drawing = Canvas::new()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Px(106.0)),
        )
        .on_paint(move |bounds| {
            let mut marks = Vec::new();
            let step = bounds.w / 24.0;
            for slot in 0..24u8 {
                let n = hours[usize::from(slot)];
                let light = (1.0 - (f32::from(slot) - 13.0).abs() / 12.0).max(0.0);
                let color = colors[4]
                    .animate_to(colors[6], (light * 2.0).min(1.0))
                    .animate_to(colors[2], (light * 2.0 - 1.0).max(0.0));
                let x = f32::from(slot).mul_add(step, bounds.x);
                let height = ratio(n, peak) * bounds.h;
                for tick in 0..18u8 {
                    let y = bounds.y + bounds.h - f32::from(tick) * bounds.h / 18.0;
                    let active = height > f32::from(tick) * bounds.h / 18.0;
                    let ink = if active {
                        color.fade(if n == peak { 1.0 } else { 0.8 })
                    } else {
                        color.fade(0.095)
                    };
                    marks.push(rect(
                        aqua_core::Rect::from_edges(x + 1.0, y - 4.0, x + step - 1.0, y),
                        ink,
                        1.0,
                    ));
                }
            }
            marks
        })
        .build()
        .aria_label(detail.clone());
    Container::column()
        .spaced(Space::S8)
        .child(heading(theme, title))
        .child(muted(theme, detail))
        .child(drawing)
        .child(
            spread()
                .children(["Midnight", "6 am", "Noon", "6 pm", "Midnight"].map(|s| muted(theme, s)))
                .build(),
        )
        .build()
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
            let stroke = editor_ui::chrome::card::hex(tint(theme, i));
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
            .child(mark(tint(theme, i), 10.0, 10.0))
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
        .child(heading(theme, "Most used models"));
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
                theme.colors.link,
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
        .child(heading(
            theme,
            if active == 1 {
                "One active day".to_owned()
            } else {
                format!(
                    "{active} active days. Longest streak of {}.",
                    locale::count(streak, "day", "days")
                )
            },
        ))
        .child(muted(
            theme,
            format!(
                "Your biggest day was {} with {}.",
                report.date(index).format("%A, %b %-d"),
                token_count(peak.tokens)
            ),
        ));
    let max = report.weekdays.iter().copied().max().unwrap_or(0);
    for (name, count) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .into_iter()
        .zip(report.weekdays)
    {
        let color = if count == max {
            theme.colors.palette[3]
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
    let mut summary = spread().child(display(theme, title));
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
        .child(accounts(theme, core, report, day, emit))
        .build()
}

pub(super) fn build(
    controller: &UsagePage,
    core: &Core,
    theme: &ArtisanTheme,
    now: Timestamp,
    emit: &Emit,
) -> Element {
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
    let mut column = Container::column().spaced(Space::S24).child(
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
            .child(overview(theme, &report, day, core, emit))
            .child(Divider::Rule.build(theme, 0.0))
            .child(rhythm(theme, &report))
            .child(records(theme, &report))
            .child(Divider::Rule.build(theme, 0.0))
            .child(breakdown(theme, &report))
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
