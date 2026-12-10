use crate::ui::asset::source_asset_glyph;
use crate::ui::chrome::card::POLAR_HAZE;
use crate::ui::chrome::limits::{EngineLimits, Gauge, Limit};
use crate::ui::chrome::menu::{Event, Menu, Spot};
use crate::ui::engine::engine_icon;
use crate::ui::kit::hover::live;
use crate::ui::kit::{Hover, Radius, Space, Surface};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua::images::ImageHandle;
use aqua::{Style, pct, px};
use aqua_core::{CursorIcon, DisplayItem, ImageRef, Insets, Role, image::ImageFit};
use aqua_text::{FontFamily, FontWeight, TextStyle};
use aqua_ui::element::{Element, Media};
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;
use std::{rc::Rc, sync::Arc};
use web_time::Instant;

pub const TRIGGER: &str = "artisan-account-trigger";
pub const TRIGGER_HEIGHT: f32 = 40.0;
const AVATAR: f32 = 20.0;
pub const AVATAR_INSET: f32 = (TRIGGER_HEIGHT - AVATAR) / 2.0;
pub const MENU_GAP: f32 = 8.0;

const RADIUS: f32 = Radius::Panel.px();
const MENU_PADDING: f32 = Space::S6.px();
const ITEM_RADIUS: f32 = Radius::Row.px();
const ITEM_PAD_X: f32 = 12.0;
const ITEM_PAD_Y: f32 = 8.0;
const LINE: f32 = 20.0;
const TEXT: f32 = 14.0;
const BADGE: f32 = 40.0;
const BADGE_RADIUS: f32 = 10.4;
const GLYPH: f32 = 16.0;
const FALLBACK_GLYPH: f32 = 18.0;
const CHEVRON: f32 = 12.0;
const LIMIT_TEXT: f32 = 12.0;
const LIMIT_LINE: f32 = 16.0;
const LIMIT_ROW: f32 = 24.0;
const LIMIT_LABEL: f32 = 52.0;

const CHEVRON_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 3 7.5 6l-3 3"/></svg>"#;

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
const BLACK: Oklch = Oklch::new(0.0, 0.0, 0.0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Identity {
    Named { name: String, detail: String },
    Unnamed { detail: String },
}

impl Identity {
    #[must_use]
    pub fn of(display_name: &str, email: &str, username: Option<&str>) -> Self {
        let detail = username
            .map(str::trim)
            .map(|username| username.trim_start_matches('@'))
            .filter(|username| !username.is_empty())
            .map_or_else(|| email.to_owned(), |username| format!("@{username}"));
        match display_name.trim() {
            "" => Self::Unnamed { detail },
            name => Self::Named {
                name: name.to_owned(),
                detail,
            },
        }
    }

    #[must_use]
    fn label(&self) -> &str {
        match self {
            Self::Named { name, .. } => name,
            Self::Unnamed { detail } => detail,
        }
    }
}

#[derive(Debug)]
pub struct Account {
    pub identity: Identity,
    pub avatar: Option<Arc<ImageHandle>>,
    pub limits: Vec<EngineLimits>,
}

struct Palette {
    dark: bool,
    ink: Oklch,
    ink_dim: Oklch,
}

impl Palette {
    fn of(theme: &ArtisanTheme) -> Self {
        if theme.colors.mode.is_dark() {
            Self {
                dark: true,
                ink: WHITE,
                ink_dim: Oklch::new(0.709, 0.0, 0.0),
            }
        } else {
            Self {
                dark: false,
                ink: BLACK,
                ink_dim: Oklch::new(0.551, 0.027, 264.364),
            }
        }
    }
}

pub struct Trigger<'a> {
    pub account: &'a Account,
    pub menu: &'a Menu,
    pub now: Instant,
    pub emit: Rc<dyn Fn(Event)>,
}

impl std::fmt::Debug for Trigger<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trigger").finish_non_exhaustive()
    }
}

#[must_use]
pub fn trigger(theme: &ArtisanTheme, trigger: &Trigger<'_>) -> Element {
    let palette = Palette::of(theme);
    let hover = Rc::clone(&trigger.emit);
    let pick = Rc::clone(&trigger.emit);
    live::track(
        aqua::ui::Button::builder()
            .styles([Style::new()
                .width(pct(100.0))
                .height(px(TRIGGER_HEIGHT))
                .align(AlignItems::CENTER)
                .gap(10.0)
                .radius(px(RADIUS))
                .padding_insets(Insets {
                    left: AVATAR_INSET,
                    right: ITEM_PAD_X,
                    ..Insets::default()
                })])
            .child(live::layer(Hover::Neutral, theme, RADIUS, false))
            .child(portrait(trigger.account, AVATAR, AVATAR / 2.0, 14.0))
            .child(
                aqua::ui::Container::new()
                    .styles([Style::new().flex_grow(1.0).min_width(px(0.0)).clip(true)])
                    .child(label(
                        theme,
                        trigger.account.identity.label(),
                        palette.ink,
                        FontWeight::NORMAL,
                    ))
                    .build(),
            )
            .on_activate(move || pick(Event::Pick(Spot::Trigger)))
            .build()
            .with_key(TRIGGER)
            .debug_selector(TRIGGER)
            .aria_label(trigger.account.identity.label().to_owned())
            .aria_expanded(trigger.menu.open())
            .cursor(CursorIcon::Pointer)
            .on_hover_change(move |inside| hover(Event::Hover(Spot::Trigger, inside))),
    )
}

pub struct Sheet<'a> {
    pub account: &'a Account,
    pub menu: &'a Menu,
    pub width: f32,
    pub now: Instant,
    pub emit: Rc<dyn Fn(Event)>,
}

impl std::fmt::Debug for Sheet<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sheet").finish_non_exhaustive()
    }
}

#[must_use]
fn menu_surface(theme: &ArtisanTheme, children: Vec<Element>) -> Element {
    Surface::Menu.build(theme, children)
}

pub fn menu(theme: &ArtisanTheme, sheet: &Sheet<'_>) -> Element {
    let palette = Palette::of(theme);
    let entry = |spot, title: &str, icon| item(theme, &palette, spot, title, icon, &sheet.emit);
    let theme_icon = if palette.dark {
        AssetId::TABLER_MOON
    } else {
        AssetId::TABLER_SUN
    };
    let content = aqua::ui::Container::column()
        .child(header(theme, &palette, sheet))
        .child(crate::ui::chrome::card::double_rule(theme, MENU_PADDING))
        .child(entry(Spot::Theme, "Theme", theme_icon))
        .child(entry(Spot::Settings, "Settings", AssetId::TABLER_SETTINGS))
        .child(crate::ui::chrome::card::double_rule(theme, MENU_PADDING))
        .children(limits(theme, &palette, &sheet.account.limits))
        .child(entry(Spot::SignOut, "Sign out", AssetId::TABLER_LOGOUT))
        .build();
    menu_surface(theme, vec![content])
        .style(Style::new().width(px(sheet.width)))
        .with_key("artisan-account-menu")
        .role(Role::Menu)
}

fn header(theme: &ArtisanTheme, palette: &Palette, sheet: &Sheet<'_>) -> Element {
    let hover = Rc::clone(&sheet.emit);
    let pick = Rc::clone(&sheet.emit);
    live::track(
        aqua::ui::Button::builder()
            .styles([Style::new()
                .width(pct(100.0))
                .align(AlignItems::CENTER)
                .gap(12.0)
                .padding(px(ITEM_PAD_Y))
                .radius(px(ITEM_RADIUS))])
            .child(live::layer(Hover::Neutral, theme, ITEM_RADIUS, false))
            .child(portrait(sheet.account, BADGE, BADGE_RADIUS, FALLBACK_GLYPH))
            .child(
                aqua::ui::Container::column()
                    .styles([Style::new()
                        .flex_grow(1.0)
                        .min_width(px(0.0))
                        .clip(true)
                        .padding_insets(Insets {
                            right: ITEM_PAD_Y,
                            ..Insets::default()
                        })])
                    .children(identity_lines(theme, palette, &sheet.account.identity))
                    .build(),
            )
            .child(inline_glyph(CHEVRON_RIGHT, CHEVRON, palette.ink_dim))
            .on_activate(move || pick(Event::Pick(Spot::Identity)))
            .build()
            .with_key("artisan-account-identity")
            .role(Role::MenuItem)
            .aria_label(sheet.account.identity.label().to_owned())
            .cursor(CursorIcon::Pointer)
            .on_hover_change(move |inside| hover(Event::Hover(Spot::Identity, inside))),
    )
}

fn identity_lines(theme: &ArtisanTheme, palette: &Palette, identity: &Identity) -> Vec<Element> {
    match identity {
        Identity::Named { name, detail } => vec![
            label(theme, name, palette.ink, FontWeight::NORMAL),
            label(theme, detail, palette.ink_dim, FontWeight::NORMAL),
        ],
        Identity::Unnamed { detail } => vec![label(theme, detail, palette.ink, FontWeight::NORMAL)],
    }
}

fn item(
    theme: &ArtisanTheme,
    palette: &Palette,
    spot: Spot,
    title: &str,
    icon: AssetId,
    emit: &Rc<dyn Fn(Event)>,
) -> Element {
    let hover = Rc::clone(emit);
    let pick = Rc::clone(emit);
    live::track(
        aqua::ui::Button::builder()
            .styles([Style::new()
                .width(pct(100.0))
                .align(AlignItems::CENTER)
                .gap(8.0)
                .radius(px(ITEM_RADIUS))
                .padding_insets(Insets {
                    left: ITEM_PAD_X,
                    right: ITEM_PAD_X,
                    top: ITEM_PAD_Y,
                    bottom: ITEM_PAD_Y,
                })])
            .child(live::layer(Hover::Neutral, theme, ITEM_RADIUS, false))
            .child(
                aqua::ui::Container::new()
                    .styles([Style::new().flex_grow(1.0).min_width(px(0.0))])
                    .child(label(theme, title, palette.ink, FontWeight::NORMAL))
                    .build(),
            )
            .child(source_asset_glyph(
                icon,
                GLYPH,
                palette.ink_dim.to_reference_paint(),
            ))
            .on_activate(move || pick(Event::Pick(spot)))
            .build()
            .with_key(format!("artisan-account-{spot:?}"))
            .role(Role::MenuItem)
            .aria_label(title.to_owned())
            .cursor(CursorIcon::Pointer)
            .on_hover_change(move |inside| hover(Event::Hover(spot, inside))),
    )
}

fn limits(theme: &ArtisanTheme, palette: &Palette, engines: &[EngineLimits]) -> Vec<Element> {
    match engines {
        [] => Vec::new(),
        engines => vec![
            aqua::ui::Container::column()
                .styles([Style::new()
                    .width(pct(100.0))
                    .gap(2.0)
                    .padding_insets(Insets {
                        left: ITEM_PAD_X,
                        right: ITEM_PAD_X,
                        top: ITEM_PAD_Y,
                        bottom: ITEM_PAD_Y,
                    })])
                .children(engines.iter().flat_map(|engine| {
                    match &engine.gauge {
                        Gauge::Meters(meters) => meters
                            .iter()
                            .enumerate()
                            .map(|(index, limit)| {
                                limit_row(
                                    theme,
                                    palette,
                                    engine.engine,
                                    (index == 0).then_some(engine.engine),
                                    limit,
                                )
                            })
                            .collect::<Vec<_>>(),
                        Gauge::Spend { headline, periods } => {
                            vec![spend_row(theme, palette, engine.engine, headline, periods)]
                        }
                    }
                }))
                .build()
                .with_key("artisan-account-limits"),
            crate::ui::chrome::card::double_rule(theme, MENU_PADDING),
        ],
    }
}

fn limit_icon(
    theme: &ArtisanTheme,
    palette: &Palette,
    mark: Option<artisan_api::EngineId>,
) -> Element {
    let icon = aqua::ui::Container::new().styles([Style::new()
        .width(px(GLYPH))
        .height(px(GLYPH))
        .flex_shrink(0.0)
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER)]);
    match mark {
        Some(engine) => icon
            .child(source_asset_glyph(
                engine_icon(theme, engine),
                if engine == artisan_api::EngineId::OpenCode {
                    12.8
                } else {
                    GLYPH
                },
                palette.ink.to_reference_paint(),
            ))
            .build(),
        None => icon.build(),
    }
}

fn limit_lead(
    theme: &ArtisanTheme,
    palette: &Palette,
    icon: Element,
    label: &str,
) -> aqua_ui::element::Container {
    aqua::ui::Container::new()
        .styles([Style::new()
            .width(pct(100.0))
            .height(px(theme.typography.size(LIMIT_ROW)))
            .align(AlignItems::CENTER)
            .gap(10.0)])
        .child(icon)
        .child(
            aqua::ui::Container::new()
                .styles([Style::new()
                    .width(px(theme.typography.size(LIMIT_LABEL)))
                    .flex_shrink(0.0)
                    .clip(true)])
                .child(small_label(theme, label, palette.ink_dim))
                .build(),
        )
}

fn spend_row(
    theme: &ArtisanTheme,
    palette: &Palette,
    engine: artisan_api::EngineId,
    headline: &artisan_api::SpendLine,
    periods: &[artisan_api::SpendLine],
) -> Element {
    let amount = crate::ui::chrome::limits::dollars(headline.cost_usd);
    let period = headline.label.to_lowercase();
    limit_lead(
        theme,
        palette,
        limit_icon(theme, palette, Some(engine)),
        "Spend",
    )
    .child(small_label(
        theme,
        &format!("{amount} · {period}"),
        palette.ink,
    ))
    .build()
    .with_key(format!("artisan-account-spend-{engine}"))
    .aria_label(format!(
        "{} spend: {amount} {period}",
        engine.display_name()
    ))
    .tooltip_with(0.5, crate::ui::hint_card::presence(), {
        let theme = *theme;
        let periods = periods.to_vec();
        move || {
            crate::ui::hint_card::hint_card(
                &theme,
                &format!("{} spend", engine.display_name()),
                &crate::ui::chrome::limits::spend_explanation(&periods),
            )
        }
    })
}

fn limit_row(
    theme: &ArtisanTheme,
    palette: &Palette,
    engine: artisan_api::EngineId,
    mark: Option<artisan_api::EngineId>,
    limit: &Limit,
) -> Element {
    let percent = limit.used_percent.round().clamp(0.0, 100.0);
    limit_lead(
        theme,
        palette,
        limit_icon(theme, palette, mark),
        &limit.label,
    )
    .child(
        aqua::ui::Container::new()
            .styles([Style::new().flex_grow(1.0).min_width(px(0.0))])
            .child(crate::ui::progress::bar(
                theme,
                limit.used_percent,
                crate::ui::progress::HEIGHT,
            ))
            .build(),
    )
    .build()
    .with_key(format!("artisan-account-limit-{engine}-{}", limit.label))
    .aria_label(format!(
        "{} {} limit: {percent:.0}% used",
        engine.display_name(),
        limit.label
    ))
    .tooltip_with(0.5, crate::ui::hint_card::presence(), {
        let theme = *theme;
        let limit = limit.clone();
        move || {
            let now = chrono::Utc::now().timestamp_millis();
            let outlook = crate::ui::chrome::limits::outlook(&limit, now);
            crate::ui::hint_card::hint_card(
                &theme,
                &crate::ui::chrome::limits::title(engine, &limit),
                &crate::ui::chrome::limits::explanation(
                    &limit,
                    outlook,
                    crate::ui::local_time::occasion,
                ),
            )
        }
    })
}

#[must_use]
pub(crate) fn portrait(account: &Account, edge: f32, radius: f32, fallback: f32) -> Element {
    let frame = aqua::ui::Container::new().styles([Style::new()
        .width(px(edge))
        .height(px(edge))
        .flex_shrink(0.0)
        .radius(px(radius))
        .clip(true)
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER)]);
    match &account.avatar {
        Some(image) => frame
            .child(
                Media::new(ImageRef::with_lease(image.id(), lease(image)))
                    .width(edge)
                    .height(edge)
                    .fit(ImageFit::Cover)
                    .styles([Style::new().radius(px(radius))])
                    .build(),
            )
            .build(),
        None => frame
            .child(source_asset_glyph(
                AssetId::TABLER_USER,
                fallback,
                POLAR_HAZE.to_reference_paint(),
            ))
            .build(),
    }
    .exclude_from_hit_testing()
}

fn lease(image: &Arc<ImageHandle>) -> Arc<dyn std::any::Any + Send + Sync> {
    Arc::<ImageHandle>::clone(image)
}

fn label(theme: &ArtisanTheme, text: &str, color: Oklch, weight: FontWeight) -> Element {
    aqua::ui::Text::new(text.to_owned())
        .text_style(TextStyle {
            families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
            size_px: theme.typography.size(TEXT),
            line_height_px: theme.typography.size(LINE),
            weight,
            ..TextStyle::default()
        })
        .wrap(false)
        .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
        .hsla_color(color.to_reference_paint())
        .build()
}

fn small_label(theme: &ArtisanTheme, text: &str, color: Oklch) -> Element {
    aqua::ui::Text::new(text.to_owned())
        .text_style(TextStyle {
            families: vec![FontFamily::Named(theme.typography.sans.family.to_owned())],
            size_px: theme.typography.size(LIMIT_TEXT),
            line_height_px: theme.typography.size(LIMIT_LINE),
            weight: FontWeight::NORMAL,
            ..TextStyle::default()
        })
        .wrap(false)
        .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
        .hsla_color(color.to_reference_paint())
        .build()
}

fn inline_glyph(source: &'static str, edge: f32, tint: Oklch) -> Element {
    let source: Arc<str> = source.into();
    let tint = tint.to_reference_paint();
    aqua::ui::Canvas::new()
        .styles([Style::new()
            .width(px(edge))
            .height(px(edge))
            .flex_shrink(0.0)])
        .on_paint(move |bounds| {
            vec![DisplayItem::SvgMask {
                bounds,
                source: Arc::clone(&source),
                tint: Some(tint),
                opacity: 1.0,
            }]
        })
        .build()
}
