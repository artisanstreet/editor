mod story;
use super::controller::History;
use super::history::{Account, Period};
use super::{
    METER_SEGMENTS, checked_label, controller::UsagePage, groups, lit_of, remaining_percent,
    reset_duration,
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::{EngineId, SignInState, SpendLine, Timestamp, UsageLimits, UsageSpend};
use editor_core::{Core, HostId, HostInstance};
use editor_ui::{
    engine::{engine_accent, engine_icon},
    kit::{Button, ButtonTone, IconSize, Space, Spaced, TextRole, surface::band::Band},
    page,
    theme::{ArtisanTheme, Opacity},
};
use std::rc::Rc;

const METER_WIDTH: f32 = 144.0;
const METER_HEIGHT: f32 = 8.0;
const TRAILING_WIDTH: f32 = 56.0;

#[derive(Clone, Debug)]
pub enum Action {
    Period(Period),
    Account(Option<Account>),
    Inspect(usize, bool),
    Refresh {
        host: HostId,
        instance: HostInstance,
    },
}

pub fn dispatch(page: &mut UsagePage, core: &Core, action: Action) -> bool {
    match action {
        Action::Period(period) => {
            page.period = period;
            page.day = None;
            true
        }
        Action::Account(account) => {
            page.selected = account;
            page.day = None;
            true
        }
        Action::Inspect(day, inside) => {
            let before = page.day;
            if inside {
                page.day = Some(day);
            } else if page.day == Some(day) {
                page.day = None;
            }
            before != page.day
        }
        Action::Refresh { host, instance } if core.host_if_instance(&host, instance).is_some() => {
            page.refresh_host(core, &host)
        }
        Action::Refresh { .. } => false,
    }
}

fn text(
    theme: &ArtisanTheme,
    value: impl Into<String>,
    color: aqua::style::HslTextColor,
) -> Element {
    TextRole::Caption
        .text(theme, value.into())
        .hsl_color(color)
        .build()
}

fn truncated(
    theme: &ArtisanTheme,
    role: TextRole,
    value: impl Into<String>,
    color: aqua::style::HslTextColor,
) -> Element {
    role.text(theme, value.into())
        .hsl_color(color)
        .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
        .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
        .build()
}

#[expect(
    clippy::disallowed_methods,
    reason = "meter segments are painted data marks, not chrome"
)]
fn segment(paint: aqua::style::Hsla) -> Element {
    Container::new()
        .height(METER_HEIGHT)
        .style(
            Style::new()
                .flex_grow(1.0)
                .min_width(Length::Pct(0.0))
                .background_paint(aqua::style::BackgroundPaint::Solid(paint)),
        )
        .build()
}

fn meter_bar(theme: &ArtisanTheme, engine: EngineId, used_percent: f64) -> Element {
    let lit = lit_of(used_percent, METER_SEGMENTS);
    let accent = engine_accent(theme, engine);
    let track = theme
        .colors
        .text
        .at(Opacity::MeterTrack)
        .to_reference_paint();
    Container::new()
        .width(METER_WIDTH)
        .height(METER_HEIGHT)
        .spaced(Space::S2)
        .style(Style::new().flex_shrink(0.0))
        .children(
            (0..METER_SEGMENTS).map(|index| segment(if index < lit { accent } else { track })),
        )
        .build()
}

fn trailing(content: Element) -> Element {
    Container::new()
        .width(TRAILING_WIDTH)
        .style(Style::new().justify(JustifyContent::END).flex_shrink(0.0))
        .child(content)
        .build()
}

fn line(label: Element, rest: Vec<Element>) -> Element {
    Container::new()
        .spaced(Space::S16)
        .style(Style::new().align(AlignItems::CENTER))
        .child(
            Container::new()
                .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                .child(label)
                .build(),
        )
        .children(rest)
        .build()
}

fn group(theme: &ArtisanTheme, title: impl Into<String>) -> Container {
    Container::column().spaced(Space::S6).child(text(
        theme,
        title,
        theme.colors.text.to_reference_text_color(),
    ))
}

fn meters(
    theme: &ArtisanTheme,
    engine: EngineId,
    usage: &UsageLimits,
    now: Timestamp,
) -> Vec<Element> {
    let muted = theme.colors.text_muted.to_reference_text_color();
    groups(usage)
        .into_iter()
        .map(|(cadence, meters)| {
            let mut column = group(theme, cadence.title());
            for meter in &meters {
                column = column.child(line(
                    truncated(
                        theme,
                        TextRole::Caption,
                        meter.scope.as_deref().unwrap_or("All models"),
                        muted,
                    ),
                    vec![
                        meter_bar(theme, engine, meter.used_percent),
                        trailing(text(
                            theme,
                            format!("{}% left", remaining_percent(meter.used_percent)),
                            muted,
                        )),
                    ],
                ));
            }
            if let Some(duration) = reset_duration(&meters, now) {
                column = column.child(text(
                    theme,
                    format!(
                        "Your {} limit resets in {duration}.",
                        cadence.title().to_lowercase()
                    ),
                    muted,
                ));
            }
            column.build()
        })
        .collect()
}

#[must_use]
pub fn token_count(tokens: u64) -> String {
    let tenths = |unit: u64| {
        let rounded = tokens.saturating_add(unit / 20) / (unit / 10);
        (
            rounded,
            f64::from(u32::try_from(rounded).unwrap_or(u32::MAX)) / 10.0,
        )
    };
    let (thousand_tenths, thousands) = tenths(1_000);
    match tokens {
        0..1_000 => editor_ui::locale::count(tokens, "token", "tokens"),
        _ if thousand_tenths < 10_000 => {
            format!("{}K tokens", editor_ui::locale::decimal(thousands, 1))
        }
        999_950_000.. => format!(
            "{}B tokens",
            editor_ui::locale::decimal(tenths(1_000_000_000).1, 1)
        ),
        _ => format!(
            "{}M tokens",
            editor_ui::locale::decimal(tenths(1_000_000).1, 1)
        ),
    }
}

fn spend_group(
    theme: &ArtisanTheme,
    title: String,
    lines: &[SpendLine],
    explanation: bool,
) -> Element {
    let muted = theme.colors.text_muted.to_reference_text_color();
    let mut column = group(theme, title);
    for spend in lines {
        column = column.child(line(
            truncated(theme, TextRole::Caption, spend.label.clone(), muted),
            vec![
                text(theme, token_count(spend.tokens), muted),
                trailing(text(
                    theme,
                    format!("${}", editor_ui::locale::decimal(spend.cost_usd, 2)),
                    theme.colors.text.to_reference_text_color(),
                )),
            ],
        ));
    }
    if explanation {
        column = column.child(text(
            theme,
            "Priced by the engine for runs on this Forge.",
            muted,
        ));
    }
    column.build()
}

fn spend(theme: &ArtisanTheme, value: &UsageSpend) -> Vec<Element> {
    let mut result = Vec::new();
    if !value.periods.is_empty() {
        result.push(spend_group(theme, "Spend".into(), &value.periods, true));
    }
    if !value.models.is_empty() {
        result.push(spend_group(
            theme,
            value.periods.last().map_or_else(
                || "By model".into(),
                |period| format!("By model, {}", period.label.to_lowercase()),
            ),
            &value.models,
            false,
        ));
    }
    result
}

fn band(
    theme: &ArtisanTheme,
    engine: EngineId,
    sign_in: &SignInState,
    limits: Option<&UsageLimits>,
    now: Timestamp,
) -> Element {
    let account = match sign_in {
        SignInState::SignedIn {
            account: Some(account),
            ..
        } => Some(account.clone()),
        SignInState::Unknown
        | SignInState::SignedOut
        | SignInState::LoggingIn { .. }
        | SignInState::SignedIn { .. }
        | SignInState::Failed { .. } => None,
    };
    let reading = limits.map_or_else(
        || "No limits reported".to_owned(),
        |usage| {
            let value = checked_label(usage.read_at, now);
            let mut chars = value.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or(value)
        },
    );
    let mut title = Container::new()
        .spaced(Space::S8)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(IconSize::Md.glyph(
            engine_icon(theme, engine),
            theme.colors.text.to_reference_paint(),
        ))
        .child(
            Container::new()
                .style(Style::new().flex_shrink(0.0))
                .child(truncated(
                    theme,
                    TextRole::LabelStrong,
                    engine.display_name(),
                    theme.colors.text.to_reference_text_color(),
                ))
                .build(),
        );
    if let Some(account) = account {
        title = title.child(truncated(
            theme,
            TextRole::Label,
            account,
            theme.colors.text_muted.to_reference_text_color(),
        ));
    }
    let mut body = Container::column()
        .spaced(Space::S12)
        .width(Length::Pct(100.0))
        .child(
            Container::new()
                .spaced(Space::S16)
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::SPACE_BETWEEN),
                )
                .child(title.build())
                .child(text(
                    theme,
                    reading,
                    theme.colors.text_muted.to_reference_text_color(),
                ))
                .build(),
        );
    if let Some(usage) = limits {
        body = body.children(meters(theme, engine, usage, now));
        if let Some(value) = &usage.spend {
            body = body.children(spend(theme, value));
        }
    }
    body.build().with_key(format!("usage-engine-{engine}"))
}

fn note(theme: &ArtisanTheme, words: &'static str) -> Element {
    TextRole::Label
        .text(theme, words)
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .build()
}

fn bands(theme: &ArtisanTheme, blocks: Vec<Element>) -> Element {
    let last = blocks.len().saturating_sub(1);
    Container::column()
        .width(Length::Pct(100.0))
        .children(
            blocks.into_iter().enumerate().map(|(index, block)| {
                Band::of(index == 0, index == last).build(theme, false, block)
            }),
        )
        .build()
}

fn refresh_problem(
    theme: &ArtisanTheme,
    host: &editor_core::HostData,
    error: &editor_core::Problem,
    refreshing: bool,
    emit: &Rc<dyn Fn(Action)>,
) -> Element {
    let callback = Rc::clone(emit);
    let id = host.id.clone();
    let instance = host.instance();
    editor_ui::kit::ProblemNotice::new(format!("usage-problem-{}", host.id.0), *theme, error)
        .action(
            Button::text(
                format!("usage-retry-{}", host.id.0),
                *theme,
                ButtonTone::Neutral,
                "Try again",
            )
            .disabled(refreshing)
            .on_activate(move |_| {
                callback(Action::Refresh {
                    host: id.clone(),
                    instance,
                });
            })
            .build(),
        )
        .build()
}

fn account_limits(
    theme: &ArtisanTheme,
    host: &editor_core::HostData,
    now: Timestamp,
) -> Vec<Element> {
    let mut blocks = Vec::new();
    for status in host.engines.values() {
        let seats = std::iter::once((&status.sign_in, status.usage.as_ref())).chain(
            status
                .accounts
                .iter()
                .map(|seat| (&seat.sign_in, seat.usage.as_ref())),
        );
        for (sign_in, limits) in seats {
            if matches!(sign_in, SignInState::SignedIn { .. }) || limits.is_some() {
                blocks.push(band(theme, status.engine, sign_in, limits, now));
            }
        }
    }
    blocks
}

pub fn build(
    controller: &UsagePage,
    core: &Core,
    theme: &ArtisanTheme,
    now: Timestamp,
    emit: &Rc<dyn Fn(Action)>,
    card_width: f32,
) -> Element {
    let mut content = Container::column()
        .width(Length::Pct(100.0))
        .padded(Space::S24)
        .style(Style::new().max_width(Length::Px(page::CONTENT_MAX_WIDTH)))
        .child(story::build(controller, core, theme, now, emit, card_width));
    let mut count = 0;
    let mut limits = false;
    for (_, host) in core.hosts() {
        count += 1;
        let mut blocks = account_limits(theme, host, now);
        let history = controller.history.get(&(host.id.clone(), host.instance()));
        if blocks.is_empty()
            && !matches!(history, Some(History::Failed(_)))
            && controller.error(&host.id, host.instance()).is_none()
        {
            continue;
        }
        if !limits {
            content = content.child(
                Container::column()
                    .padded(Space::S16)
                    .child(
                        TextRole::Heading
                            .text(theme, "Account limits and spend")
                            .build(),
                    )
                    .build(),
            );
            limits = true;
        }
        let refreshing = controller.refreshing(&host.id, host.instance());
        let refresh = host.is_live().then(|| {
            let callback = Rc::clone(emit);
            let id = host.id.clone();
            let instance = host.instance();
            Button::text(
                format!("usage-refresh-{}", host.id.0),
                *theme,
                ButtonTone::Neutral,
                if refreshing {
                    "Refreshing…"
                } else {
                    "Refresh"
                },
            )
            .disabled(refreshing)
            .on_activate(move |_| {
                callback(Action::Refresh {
                    host: id.clone(),
                    instance,
                });
            })
            .build()
        });
        if blocks.is_empty() {
            blocks.push(note(theme, "No account limits reported."));
        }
        content = content.child(
            page::section_shell(
                theme,
                &host.name,
                host.status_line(),
                refresh,
                bands(theme, blocks),
            )
            .build()
            .with_key(format!("usage-host-{}", host.id.0)),
        );
        if let Some(History::Failed(error)) = history {
            content = content.child(refresh_problem(theme, host, error, refreshing, emit));
        } else if let Some(error) = controller.error(&host.id, host.instance()) {
            content = content.child(refresh_problem(theme, host, error, refreshing, emit));
        }
    }
    if count == 0 {
        content = content.child(bands(
            theme,
            vec![note(theme, "Pair a Forge to see its engines' usage.")],
        ));
    }
    Scroll::new()
        .preserve_offset(true)
        .style(Style::new().column())
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .child(
            Container::new()
                .width(Length::Pct(100.0))
                .style(
                    Style::new()
                        .justify(JustifyContent::CENTER)
                        .flex_shrink(0.0),
                )
                .child(content.build())
                .build(),
        )
        .build()
        .with_key("usage-screen")
}
