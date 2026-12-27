use crate::ui::asset::source_asset_glyph;
use crate::ui::chrome::card::POLAR_HAZE;
use crate::ui::chrome::limits::{self, Accounts, EngineLimits, Gauge, Limit};
use crate::ui::chrome::menu::{Event, Menu, Spot};
use crate::ui::engine::engine_icon;
use crate::ui::hint_card;
use crate::ui::kit::bare_button;
use crate::ui::kit::hover::live;
use crate::ui::kit::{Divider, Face, Hover, Radius, Space, Surface};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua::images::ImageHandle;
use aqua::{Style, pct, px};
use aqua_core::{CursorIcon, DisplayItem, ImageRef, Insets, Role, image::ImageFit};
use aqua_text::FontWeight;
use aqua_ui::element::{Element, Media, Scroll};
use aqua_ui::style::Axis;
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;
use std::{rc::Rc, sync::Arc};

pub const TRIGGER: &str = "artisan-account-trigger";
pub const TRIGGER_HEIGHT: f32 = 40.0;
const AVATAR: f32 = 20.0;
pub const AVATAR_INSET: f32 = (TRIGGER_HEIGHT - AVATAR) / 2.0;
pub const MENU_GAP: f32 = 8.0;

const RADIUS: f32 = Radius::Panel.px();
const MENU_PADDING: f32 = Space::S6.px();
const ITEM_RADIUS: f32 = Radius::Row.px();
const ITEM_PAD_X: f32 = 12.0;
const COMPACT_HEIGHT: f32 = 320.0;
const LINE: f32 = 20.0;
const TEXT: f32 = 14.0;
const BADGE: f32 = 40.0;
const BADGE_RADIUS: f32 = 10.4;
const GLYPH: f32 = 16.0;
const FALLBACK_GLYPH: f32 = 18.0;
const CHEVRON: f32 = 12.0;

const CHEVRON_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 3 7.5 6l-3 3"/></svg>"#;

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
const BLACK: Oklch = Oklch::new(0.0, 0.0, 0.0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Identity {
    Local { computer: String },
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
            Self::Local { .. } => "Local",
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
    let open = trigger.menu.open();
    let pick = Rc::clone(&trigger.emit);
    let open_arrows = Rc::clone(&trigger.emit);
    live::track(crate::ui::menu_keys::trigger(
        bare_button()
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
            .child(live::layer(Hover::Neutral, theme, RADIUS, open))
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
            .focus_visible_style(crate::ui::kit::control::focus_ring(theme))
            .cursor(CursorIcon::Pointer),
        open,
        move || open_arrows(Event::Pick(Spot::Trigger)),
    ))
}

pub struct Sheet<'a> {
    pub account: &'a Account,
    pub width: f32,
    pub trigger_top: f32,
    pub emit: Rc<dyn Fn(Event)>,
}

impl std::fmt::Debug for Sheet<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sheet").finish_non_exhaustive()
    }
}

pub fn menu(theme: &ArtisanTheme, sheet: &Sheet<'_>) -> Element {
    let palette = Palette::of(theme);
    let placement = crate::ui::popover::above(MENU_GAP);
    let margins = placement.gap + placement.margin;
    let height = 2.0f32.mul_add(-Surface::Menu.padding_px(), sheet.trigger_top - margins);
    let compact = height < COMPACT_HEIGHT;
    let padding = if compact { 3.0 } else { Space::S8.px() };
    let divider = || {
        if compact {
            Divider::Seam
        } else {
            Divider::Rule
        }
    };
    let line = theme.typography.size(LINE);
    let row = 2.0f32.mul_add(padding, line);
    let identity = 2.0f32.mul_add(padding, BADGE.max(2.0 * line));
    let commands = 3.0f32.mul_add(row, 2.0f32.mul_add(divider().height(theme), identity));
    let height = if (commands..commands + row).contains(&height) {
        commands
    } else {
        height
    };
    let entry =
        |spot, title: &str, icon| item(theme, &palette, spot, title, icon, &sheet.emit, padding);
    let theme_icon = if palette.dark {
        AssetId::TABLER_MOON
    } else {
        AssetId::TABLER_SUN
    };
    let content = aqua::ui::Container::column()
        .child(header(theme, &palette, sheet, padding))
        .child(divider().build(theme, MENU_PADDING))
        .child(entry(
            Spot::Commands,
            "Command palette",
            AssetId::TABLER_SEARCH,
        ))
        .child(entry(Spot::Theme, "Theme", theme_icon))
        .child(entry(Spot::Settings, "Settings", AssetId::TABLER_SETTINGS))
        .child(divider().build(theme, MENU_PADDING))
        .children(limits(theme, &palette, &sheet.account.limits, divider()))
        .children(
            (!matches!(sheet.account.identity, Identity::Local { .. }))
                .then(|| entry(Spot::SignOut, "Sign out", AssetId::TABLER_LOGOUT)),
        )
        .build();
    let scroll = Scroll::new()
        .preserve_offset(true)
        .style(
            Style::new()
                .axis(Axis::Column)
                .max_height(px(height.max(1.0)))
                .width(pct(100.0)),
        )
        .child(content)
        .build();
    let dismiss = Rc::clone(&sheet.emit);
    crate::ui::menu_keys::dismiss_on_tab(
        Surface::Menu
            .build(theme, vec![scroll])
            .style(Style::new().width(px(sheet.width)))
            .with_key("artisan-account-menu")
            .role(Role::Menu),
        move || dismiss(Event::Dismissed),
    )
}

fn menu_focus(theme: &ArtisanTheme) -> Style {
    Style::new().focus_ring(
        theme.interaction.focus_ring_width,
        theme.colors.ring.to_paint(),
    )
}

fn header(theme: &ArtisanTheme, palette: &Palette, sheet: &Sheet<'_>, padding: f32) -> Element {
    let pick = Rc::clone(&sheet.emit);
    live::track(
        bare_button()
            .styles([Style::new()
                .width(pct(100.0))
                .align(AlignItems::CENTER)
                .gap(12.0)
                .padding_insets(Insets {
                    left: Space::S8.px(),
                    right: Space::S8.px(),
                    top: padding,
                    bottom: padding,
                })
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
                            right: Space::S8.px(),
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
            .focus_visible_style(menu_focus(theme))
            .cursor(CursorIcon::Pointer),
    )
}

fn identity_lines(theme: &ArtisanTheme, palette: &Palette, identity: &Identity) -> Vec<Element> {
    match identity {
        Identity::Local { computer } => vec![
            label(theme, "Local", palette.ink, FontWeight::NORMAL),
            label(theme, computer, palette.ink_dim, FontWeight::NORMAL),
        ],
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
    padding: f32,
) -> Element {
    let pick = Rc::clone(emit);
    live::track(
        bare_button()
            .styles([Style::new()
                .width(pct(100.0))
                .align(AlignItems::CENTER)
                .gap(8.0)
                .radius(px(ITEM_RADIUS))
                .padding_insets(Insets {
                    left: ITEM_PAD_X,
                    right: ITEM_PAD_X,
                    top: padding,
                    bottom: padding,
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
            .focus_visible_style(menu_focus(theme))
            .cursor(CursorIcon::Pointer),
    )
}

fn limits(
    theme: &ArtisanTheme,
    palette: &Palette,
    engines: &[EngineLimits],
    divider: Divider,
) -> Vec<Element> {
    let rows = engines
        .iter()
        .filter_map(|entry| match &entry.gauge {
            Gauge::Meters(meters) => Some(limit_row(theme, palette, entry.engine, meters.first()?)),
            Gauge::Spend { .. } => None,
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return Vec::new();
    }
    let (gap, inset) = if matches!(divider, Divider::Seam) {
        (4.0, 4.0)
    } else {
        (8.0, 10.0)
    };
    vec![
        aqua::ui::Container::column()
            .styles([Style::new()
                .width(pct(100.0))
                .gap(gap)
                .padding_insets(Insets {
                    left: ITEM_PAD_X,
                    right: ITEM_PAD_X,
                    top: inset,
                    bottom: inset,
                })])
            .children(rows)
            .build()
            .with_key("artisan-account-limits"),
        divider.build(theme, MENU_PADDING),
    ]
}

fn limit_row(
    theme: &ArtisanTheme,
    palette: &Palette,
    engine: artisan_api::EngineId,
    limit: &Limit,
) -> Element {
    let percent = limit.used_percent.round().clamp(0.0, 100.0);
    let mark_size = if engine == artisan_api::EngineId::OpenCode {
        12.8
    } else {
        GLYPH
    };
    aqua::ui::Container::new()
        .styles([Style::new()
            .width(pct(100.0))
            .align(AlignItems::CENTER)
            .gap(12.0)])
        .child(
            aqua::ui::Container::new()
                .styles([Style::new()
                    .width(px(GLYPH))
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER)])
                .child(source_asset_glyph(
                    engine_icon(theme, engine),
                    mark_size,
                    palette.ink.to_reference_paint(),
                ))
                .build(),
        )
        .child(crate::ui::progress::quota(
            theme,
            engine,
            limit.used_percent,
        ))
        .build()
        .with_key(format!("artisan-account-limit-{engine}-{}", limit.label))
        .aria_label(format!(
            "{} {} limit: {percent:.0}% used",
            engine.display_name(),
            limit.label
        ))
        .tooltip_with(0.5, hint_card::presence(), {
            let theme = *theme;
            let limit = limit.clone();
            move || {
                let name = engine.display_name();
                let now = chrono::Utc::now().timestamp_millis();
                let (title, phrases) = match &limit.accounts {
                    Accounts::One => (
                        format!("{} usage for {name}", limit.label),
                        limits::explanation(&limit, engine, now),
                    ),
                    Accounts::Pooled(pool) => (
                        format!("Weekly usage across\n{} {name} accounts", pool.counted),
                        limits::pool_explanation(pool, now),
                    ),
                };
                hint_card::hint_card(&theme, &title, &phrases)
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
        .text_style(Face::Sans.style(
            theme,
            theme.typography.size(TEXT),
            theme.typography.size(LINE),
            weight,
        ))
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
