#![expect(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "the model picker paints its own shell, panes, pills and thumbs from raw Aqua primitives that no kit surface provides"
)]

use super::model_options::{OPTIONS_GAP, OPTIONS_WIDTH};
use super::{ComposerAction, Dispatch, MENU_VIEWPORT_MARGIN, ModelMenuFrame};
use crate::composer::model_hover::ModelTarget;
use aqua_core::{CursorIcon, DisplayItem, Insets, Oklch, Point, Role};
use aqua_text::{FontFamily, FontWeight, TextStyle, overflow::OverflowMode};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element, Scroll, Text},
    style::{Length, Style},
};
use editor_assets::{AssetId, Presentation};
use editor_ui::kit::bare_button;
use editor_ui::{
    carved::lamp::Lamp,
    kit::{
        Hover, IconSize, Link, LinkTone, Picker, Row, Spaced, Surface, Underlay, live,
        surface::Depth,
    },
    tab_card::TAB_CARD_PADDING_PX,
    theme::{self, ArtisanTheme, Opacity},
};
use std::rc::Rc;
use std::sync::Arc;

const SHELL_MAX_WIDTH: f32 = 232.0;
const SHELL_MIN_WIDTH: f32 = 140.0;
pub(super) const SHELL_PADDING: f32 = TAB_CARD_PADDING_PX;
pub(super) const SHELL_RADIUS: f32 = 14.0;
pub(super) const ROW_RADIUS: f32 = SHELL_RADIUS - SHELL_PADDING;

const ENG_BAR_GAP: f32 = 4.0;
const ENG_BAR_PADDING: f32 = TAB_CARD_PADDING_PX;
const ENG_BAR_RADIUS: f32 = ROW_RADIUS;
const ENG_BTN_WIDTH: f32 = 36.0;
const ENG_BTN_HEIGHT: f32 = 32.0;
const ENG_BTN_RADIUS: f32 = ENG_BAR_RADIUS - ENG_BAR_PADDING;
const ENG_BAR_HEIGHT: f32 = 2.0f32.mul_add(ENG_BAR_PADDING, ENG_BTN_HEIGHT);

const ENG_BAR_SPACE: f32 = ENG_BAR_HEIGHT + ENG_BAR_GAP;
const MODEL_LIST_HEIGHT: f32 = 294.0;
const LEFT_HEIGHT: f32 = ENG_BAR_SPACE + MODEL_LIST_HEIGHT;
const SHELL_MIN_HEIGHT: f32 = 2.0f32.mul_add(SHELL_PADDING, LEFT_HEIGHT);

const MODEL_LIST_LEAST: f32 = 158.0;

pub(super) fn shortfall(viewport_height: f32) -> f32 {
    (SHELL_MIN_HEIGHT + MENU_VIEWPORT_MARGIN - viewport_height)
        .clamp(0.0, MODEL_LIST_HEIGHT - MODEL_LIST_LEAST)
}

pub(super) const MODEL_EDGE_TOP: &str = "composer-model-edge-top";
pub(super) const MODEL_EDGE_BOTTOM: &str = "composer-model-edge-bottom";

#[derive(Clone, Copy)]
pub(super) struct PickerPalette {
    shell: theme::Oklch,
    pane: theme::Oklch,
    pub(super) ink: Oklch,
    pub(super) ink_dim: Oklch,
    pub(super) ink_faint: Oklch,
}

impl PickerPalette {
    pub(super) fn of(theme: &ArtisanTheme) -> Self {
        let surfaces = editor_ui::chrome::card::Surfaces::of(theme);
        Self {
            shell: Underlay::Inset.floating_fill(&surfaces),
            pane: Underlay::Card.floating_fill(&surfaces),
            ink: surfaces.ink.to_paint(),
            ink_dim: surfaces.ink_dim.to_paint(),
            ink_faint: theme.colors.text_faint.to_paint(),
        }
    }
}

#[expect(
    clippy::many_single_char_names,
    reason = "the sRGB to HSL conversion keeps the textbook channel names"
)]
pub(super) fn to_hsla(color: Oklch) -> aqua::style::Hsla {
    let [r, g, b, a] = color.to_srgba();
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = f32::midpoint(max, min);
    let d = max - min;
    let (h, s) = if d <= f32::EPSILON {
        (0.0, 0.0)
    } else {
        let s = d / (1.0 - 2.0f32.mul_add(l, -1.0).abs()).max(f32::EPSILON);
        let h_raw = if (max - r).abs() <= f32::EPSILON {
            ((g - b) / d) + if g < b { 6.0 } else { 0.0 }
        } else if (max - g).abs() <= f32::EPSILON {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        ((h_raw / 6.0).rem_euclid(1.0), s.clamp(0.0, 1.0))
    };
    aqua::style::Hsla {
        h,
        s,
        l: l.clamp(0.0, 1.0),
        a,
    }
}

fn to_text_color(color: Oklch) -> aqua::style::HslTextColor {
    let hsla = to_hsla(color);
    aqua::style::HslTextColor {
        hue_degrees: hsla.h * 360.0,
        saturation: hsla.s,
        lightness: hsla.l,
        alpha: hsla.a,
    }
}

fn glyph(id: AssetId, edge: f32, tint: Oklch) -> Element {
    let asset = editor_assets::get(id);
    let source: Arc<str> = asset.source.into();
    let tint = match asset.presentation {
        Presentation::Tinted => Some(to_hsla(tint)),
        Presentation::FullColor => None,
    };
    Canvas::new()
        .width(edge)
        .height(edge)
        .style(Style::new().flex_shrink(0.0))
        .scroll_stable()
        .on_paint(move |bounds| {
            vec![DisplayItem::SvgMask {
                bounds,
                source: Arc::clone(&source),
                tint,
                opacity: 1.0,
            }]
        })
        .build()
}

pub(super) fn picker_text(
    theme: &ArtisanTheme,
    words: impl Into<String>,
    size_px: f32,
    line_height_px: f32,
    mono: bool,
    color: Oklch,
) -> Text {
    let family = if mono {
        theme.typography.mono.family
    } else {
        theme.typography.sans.family
    };
    let style = TextStyle {
        families: vec![FontFamily::Named(family.to_owned())],
        size_px,
        line_height_px,
        weight: FontWeight::NORMAL,
        letter_spacing_em: if mono {
            None
        } else {
            Some(theme.typography.tracking_em)
        },
        ..TextStyle::default()
    };
    Text::new(words.into())
        .text_style(style)
        .hsl_color(to_text_color(color))
}

fn engine_tab_width(list_width: f32, engines: usize) -> f32 {
    let strip = 2.0f32.mul_add(-ENG_BAR_PADDING, list_width);
    (strip / super::rows(engines.max(1))).clamp(0.0, ENG_BTN_WIDTH)
}

fn model_engine_bar(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    engines: &[&artisan_api::EngineStatus],
    tab_width: f32,
    spied: Option<artisan_api::EngineId>,
    tooltip_target: (editor_core::HostInstance, u64),
    dispatch: &Dispatch,
) -> Element {
    let outline = editor_ui::carved::face::Outline::of(theme);
    let mut bar = Container::row().height(ENG_BAR_HEIGHT).style(
        Depth::Raised
            .style(theme, palette.pane)
            .width(Length::Pct(100.0))
            .padding(Length::Px(ENG_BAR_PADDING))
            .radius(Length::Px(ENG_BAR_RADIUS))
            .shadows(editor_ui::chrome::card::rest_shadows(theme))
            .align(AlignItems::CENTER),
    );
    for (index, status) in engines.iter().enumerate() {
        let engine = status.engine;
        if spied == Some(engine) {
            let center = tab_width.mul_add(super::rows(index) + 0.5, ENG_BAR_PADDING);
            bar = bar.child(Lamp::Top.layer(theme, 0.0, center, engine));
        }
        let tooltip_action = Rc::clone(dispatch);
        let tooltip_anchor = format!("composer-engine-{engine}");
        let reason = engine_reason(status);
        let explain: Rc<dyn Fn(bool)> = Rc::new({
            let reason = reason.clone();
            move |shown| {
                if let Some(reason) = &reason {
                    tooltip_action(ComposerAction::TooltipHover {
                        instance: tooltip_target.0,
                        generation: tooltip_target.1,
                        anchor: tooltip_anchor.clone(),
                        content: Some(super::super::picker::TooltipContent {
                            anchor: tooltip_anchor.clone(),
                            advisory: None,
                            text: reason.clone(),
                            placement: super::super::picker::TooltipPlacement::Above,
                        }),
                        hovered: shown,
                    });
                }
            }
        });
        bar = bar.child(engine_tab(
            theme, engine, tab_width, spied, reason, explain, dispatch,
        ));
    }
    bar.child(outline.layer(ENG_BAR_RADIUS)).build()
}

pub(super) fn engine_reason(status: &artisan_api::EngineStatus) -> Option<String> {
    super::super::picker::gate(status).map(|state| state.message(status.engine).into_owned())
}

pub(super) fn engine_tab(
    theme: &ArtisanTheme,
    engine: artisan_api::EngineId,
    width: f32,
    spied: Option<artisan_api::EngineId>,
    reason: Option<String>,
    explain: Rc<dyn Fn(bool)>,
    dispatch: &Dispatch,
) -> Element {
    let palette = PickerPalette::of(theme);
    let action = Rc::clone(dispatch);
    let focus_explain = Rc::clone(&explain);
    let active = spied == Some(engine);
    let opacity = if reason.is_some() {
        Opacity::Unavailable.alpha()
    } else {
        1.0
    };
    let button = bare_button()
        .width(width)
        .height(ENG_BTN_HEIGHT)
        .style(
            Style::new()
                .flex_shrink(1.0)
                .min_width(Length::Px(0.0))
                .radius(Length::Px(ENG_BTN_RADIUS))
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .opacity(opacity),
        )
        .child(glyph(engine_icon(theme, engine), 16.0, palette.ink))
        .on_activate(move || action(ComposerAction::JumpEngine(engine)))
        .build()
        .with_key(format!("composer-engine-{engine}"))
        .role(Role::Button)
        .aria_label(engine.display_name())
        .aria_selected(active)
        .cursor(CursorIcon::Pointer)
        .on_hover_change(move |hovered| explain(hovered))
        .on_focus_change(move |focused| focus_explain(focused));
    match reason {
        Some(reason) => button.aria_description(reason),
        None => button,
    }
}

pub(super) fn model_gate_row(
    theme: &ArtisanTheme,
    engine: artisan_api::EngineId,
    gate: super::super::picker::Gate<'_>,
    reduced_motion: bool,
    dispatch: &Dispatch,
) -> Element {
    let palette = PickerPalette::of(theme);
    let message = picker_text(
        theme,
        gate.message(engine),
        12.5,
        17.0,
        false,
        palette.ink_dim,
    )
    .wrap(true)
    .build();
    let status = if gate.spins() {
        let size = IconSize::Sm;
        Container::row()
            .spaced(super::super::model_list::GATE_GAP)
            .style(Style::new().align(AlignItems::CENTER))
            .child(editor_ui::motion::spinning(
                size.glyph(AssetId::TABLER_LOADER_2, to_hsla(palette.ink_dim)),
                size.px(),
                reduced_motion,
            ))
            .child(message)
            .build()
    } else {
        message
    };
    let mut body = Container::column()
        .height(super::super::model_list::gate_row_height(theme))
        .padded(super::super::model_list::GATE_PADDING)
        .spaced(super::super::model_list::GATE_GAP)
        .style(Style::new().flex_shrink(0.0))
        .child(status);
    if gate.offers_settings() {
        let action = Rc::clone(dispatch);
        body = body.child(
            Link::new(
                format!("composer-engine-gate-{engine}"),
                *theme,
                LinkTone::Link,
                "Open settings",
            )
            .on_activate(move || action(ComposerAction::OpenEngineSettings(engine)))
            .build()
            .aria_label(format!("Open settings for {}", engine.display_name())),
        );
    }
    body.build()
}

fn opens_options(row: Element, target: ModelTarget, dispatch: &Dispatch) -> Element {
    let hover = Rc::clone(dispatch);
    let focus = Rc::clone(dispatch);
    let hovering = target.clone();
    row.on_hover_change(move |hovered| {
        hover(ComposerAction::HoverModel {
            target: hovering.clone(),
            hovered,
        });
    })
    .on_focus_change(move |focused| {
        if focused {
            focus(ComposerAction::ShowModelOptions(target.clone()));
        }
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "the model list renders engine headers, gated engines, collapsible groups and model rows in one scroll container"
)]
fn model_list_pane(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    host: &editor_core::HostData,
    picker: &super::super::picker::PickerState,
    current: Option<&artisan_api::EngineConfig>,
    frame: &ModelMenuFrame,
    dispatch: &Dispatch,
) -> Element {
    use super::super::model_list::{
        PADDING_TOP, SECTION_SPACER, group_row_height, model_row_height,
    };
    use super::super::picker::ModelRow;
    let row_pad = Row::MenuItem.pad().x.px();
    let mut rows =
        Container::column().style(Style::new().flex_shrink(0.0).padding_insets(Insets {
            top: SHELL_PADDING + ENG_BAR_SPACE + PADDING_TOP,
            right: SHELL_PADDING,
            bottom: SHELL_PADDING,
            left: SHELL_PADDING,
        }));
    let mut section = None;
    for entry in &picker.models {
        let engine = entry.engine();
        if section.is_some_and(|previous| previous != engine) {
            rows = rows.child(
                Container::new()
                    .height(SECTION_SPACER)
                    .style(Style::new().flex_shrink(0.0))
                    .build(),
            );
        }
        section = Some(engine);
        match entry {
            ModelRow::Engine(_) => {
                rows = rows.child(
                    Container::row()
                        .height(group_row_height(theme))
                        .style(
                            Style::new()
                                .flex_shrink(0.0)
                                .padding_insets(Insets {
                                    top: 6.0,
                                    right: row_pad,
                                    bottom: 4.0,
                                    left: row_pad,
                                })
                                .align(AlignItems::CENTER),
                        )
                        .child(
                            picker_text(
                                theme,
                                engine.display_name(),
                                12.0,
                                16.0,
                                false,
                                palette.ink_faint,
                            )
                            .wrap(false)
                            .build(),
                        )
                        .build()
                        .with_key(format!("composer-model-engine-{engine}")),
                );
            }
            ModelRow::Gap(_) => {
                rows = rows.child(
                    Container::new()
                        .height(model_row_height(theme))
                        .style(Style::new().flex_shrink(0.0))
                        .build(),
                );
            }
            ModelRow::Gate(_) => {
                if let Some(gate) = host
                    .engines
                    .get(&engine)
                    .and_then(super::super::picker::gate)
                {
                    rows = rows.child(model_gate_row(
                        theme,
                        engine,
                        gate,
                        frame.reduced_motion,
                        dispatch,
                    ));
                }
            }
            ModelRow::Group { name, open, .. } => {
                let name = name.clone();
                let is_open = *open;
                let group_label = if name.is_empty() {
                    "Other".to_owned()
                } else {
                    name.clone()
                };
                let action = Rc::clone(dispatch);
                let chevron = IconSize::Sm.glyph(
                    if is_open {
                        AssetId::TABLER_CHEVRON_DOWN
                    } else {
                        AssetId::TABLER_CHEVRON_RIGHT
                    },
                    to_hsla(palette.ink_faint),
                );
                let toggle = bare_button()
                    .height(group_row_height(theme))
                    .style(
                        Style::new()
                            .width(Length::Pct(100.0))
                            .flex_shrink(0.0)
                            .padding_insets(Insets {
                                top: 6.0,
                                right: row_pad,
                                bottom: 4.0,
                                left: row_pad,
                            })
                            .align(AlignItems::CENTER)
                            .justify(JustifyContent::SPACE_BETWEEN),
                    )
                    .child(
                        picker_text(
                            theme,
                            group_label.clone(),
                            12.0,
                            16.0,
                            false,
                            palette.ink_faint,
                        )
                        .wrap(false)
                        .build(),
                    )
                    .child(chevron)
                    .on_activate(move || {
                        action(ComposerAction::ToggleModelGroup {
                            engine,
                            name: name.clone(),
                            open: is_open,
                        });
                    })
                    .build()
                    .with_key(format!(
                        "composer-model-group-toggle-{engine}-{group_label}"
                    ))
                    .role(Role::Button)
                    .aria_label(group_label)
                    .aria_expanded(is_open)
                    .cursor(CursorIcon::Pointer);
                rows = rows.child(toggle);
            }
            ModelRow::Model { id, index, .. } => {
                let Some(model) = host
                    .engines
                    .get(&engine)
                    .and_then(|status| status.models.get(*index))
                    .filter(|model| &model.id == id)
                else {
                    continue;
                };
                let chosen = current.is_some_and(|config| {
                    config.engine == engine && config.model.as_ref() == Some(id)
                });
                let target = ModelTarget {
                    engine,
                    id: id.clone(),
                };
                let opened = frame.opened.as_ref() == Some(&target);
                let model_id = id.clone();
                let action = Rc::clone(dispatch);
                let icon = model
                    .lab
                    .as_deref()
                    .and_then(lab_icon)
                    .unwrap_or_else(|| engine_icon(theme, engine));
                let row_style = Style::new()
                    .width(Length::Pct(100.0))
                    .flex_shrink(0.0)
                    .padding_insets(Insets {
                        top: 0.0,
                        right: row_pad,
                        bottom: 0.0,
                        left: row_pad,
                    })
                    .column_gap(Row::MenuItem.gap().px())
                    .radius(Length::Px(ROW_RADIUS))
                    .align(AlignItems::CENTER);
                let mut button = bare_button()
                    .height(model_row_height(theme))
                    .style(row_style)
                    .child(live::layer(Hover::Neutral, theme, ROW_RADIUS, opened))
                    .child(glyph(icon, IconSize::Md.px(), palette.ink))
                    .child(
                        picker_text(theme, model.name.clone(), 14.0, 20.0, false, palette.ink)
                            .wrap(false)
                            .overflow(OverflowMode::EndEllipsis)
                            .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                            .build(),
                    )
                    .on_activate(move || {
                        action(ComposerAction::ChooseModel {
                            engine,
                            id: model_id.clone(),
                        });
                    });
                if frame.alternate.contains(&target) {
                    button = button.child(
                        picker_text(theme, "Fallback", 11.5, 15.0, false, palette.ink_dim)
                            .wrap(false)
                            .build(),
                    );
                }
                if chosen {
                    button = button.child(Lamp::Left.layer(
                        theme,
                        -SHELL_PADDING,
                        model_row_height(theme) / 2.0,
                        id,
                    ));
                }
                let row = live::track_unless(
                    button
                        .build()
                        .with_key(target.row_key())
                        .role(Role::MenuItem)
                        .aria_label(model.name.clone())
                        .aria_selected(chosen)
                        .aria_expanded(opened)
                        .cursor(CursorIcon::Pointer),
                    Rc::clone(&frame.passing),
                );
                rows = rows.child(opens_options(row, target, dispatch));
            }
        }
    }
    Container::column()
        .clip(true)
        .style(
            Style::new()
                .margin(Length::Px(-SHELL_PADDING))
                .height(Length::Px(SHELL_MIN_HEIGHT - frame.shortfall))
                .flex_grow(1.0)
                .flex_shrink(0.0),
        )
        .child(
            Scroll::new()
                .offset(Point::new(0.0, frame.scroll))
                .style(Style::new().column().height(Length::Pct(100.0)))
                .child(rows.build())
                .build()
                .with_key(editor_ui::scroll::MODEL_MENU),
        )
        .child(
            editor_ui::scroll_edge::gradient_band(
                editor_ui::scroll_edge::Edge::Top,
                palette.shell,
                SHELL_PADDING + ENG_BAR_HEIGHT / 2.0,
            )
            .style(Style::new().radius(Length::Px(SHELL_RADIUS))),
        )
        .child(picker.model_edges.inset_band(
            MODEL_EDGE_TOP,
            editor_ui::scroll_edge::Edge::Top,
            editor_ui::scroll_edge::inset_shadow_color(theme),
            SHELL_RADIUS,
        ))
        .child(picker.model_edges.inset_band(
            MODEL_EDGE_BOTTOM,
            editor_ui::scroll_edge::Edge::Bottom,
            editor_ui::scroll_edge::inset_shadow_color(theme),
            SHELL_RADIUS,
        ))
        .build()
}

pub(super) fn row_visible(
    app: &aqua::UiApp,
    list: aqua_core::NodeId,
    target: &ModelTarget,
) -> bool {
    let row = editor_ui::scroll_edge::keyed(app, &target.row_key())
        .and_then(|node| app.tree().pre_transform_rect(node));
    row.zip(app.tree().pre_transform_rect(list))
        .is_some_and(|(row, list)| {
            row.bottom() > list.y + SHELL_PADDING + ENG_BAR_HEIGHT && row.y < list.bottom()
        })
}

pub(super) fn list_height(viewport_height: f32) -> f32 {
    MODEL_LIST_HEIGHT - shortfall(viewport_height)
}

pub(super) fn floating_card(
    theme: &ArtisanTheme,
    width: f32,
    radius: f32,
    content: Element,
) -> Element {
    editor_ui::popover::floating_card(
        width,
        radius,
        Depth::Raised
            .style(theme, PickerPalette::of(theme).shell)
            .shadows(Surface::Picker(Picker::Sheet).shadows(theme)),
        content,
        editor_ui::carved::face::Outline::of(theme),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "the model menu needs the host, picker, current config, viewport, frame and tooltip target together"
)]
pub(crate) fn model_menu(
    theme: &ArtisanTheme,
    host: &editor_core::HostData,
    picker: &super::super::picker::PickerState,
    current: Option<&artisan_api::EngineConfig>,
    viewport: aqua_core::Size,
    frame: &ModelMenuFrame,
    tooltip_target: (editor_core::HostInstance, u64),
    dispatch: &Dispatch,
) -> Element {
    let palette = PickerPalette::of(theme);
    let engines = super::super::picker::offered_engines(host);
    let width = (viewport.w - MENU_VIEWPORT_MARGIN - OPTIONS_GAP - OPTIONS_WIDTH)
        .clamp(SHELL_MIN_WIDTH, SHELL_MAX_WIDTH);
    let list_width = 2.0f32.mul_add(-SHELL_PADDING, width);
    let content = Container::column()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .padding(Length::Px(SHELL_PADDING)),
        )
        .child(model_list_pane(
            theme, palette, host, picker, current, frame, dispatch,
        ))
        .child(
            Container::column()
                .style(Style::new().absolute_at(
                    Some(SHELL_PADDING),
                    Some(SHELL_PADDING),
                    Some(SHELL_PADDING),
                    None,
                ))
                .child(model_engine_bar(
                    theme,
                    palette,
                    &engines,
                    engine_tab_width(list_width, engines.len()),
                    frame.spied,
                    tooltip_target,
                    dispatch,
                ))
                .build(),
        )
        .build();
    floating_card(theme, width, SHELL_RADIUS, content).with_key("composer-model-menu")
}

fn lab_icon(lab: &str) -> Option<AssetId> {
    Some(match lab {
        "Alibaba" => AssetId::SVGL_QWEN,
        "Anthropic" => AssetId::SVGL_CLAUDE_AI,
        "DeepSeek" => AssetId::SVGL_DEEPSEEK,
        "Google" => AssetId::LOBE_GOOGLE,
        "Meituan" => AssetId::SIMPLE_ICONS_MEITUAN,
        "Meta" => AssetId::SVGL_META,
        "MiniMax" => AssetId::LOBE_MINIMAX,
        "Mistral" => AssetId::LOBE_MISTRAL,
        "Moonshot AI" => AssetId::BRANDS_KIMI,
        "NVIDIA" => AssetId::LOBE_NVIDIA,
        "OpenAI" => AssetId::SVGL_OPENAI,
        "Reflection AI" => AssetId::BRANDS_REFLECTION,
        "StepFun" => AssetId::LOBE_STEPFUN,
        "Tencent" => AssetId::LOBE_TENCENT,
        "xAI" => AssetId::LOBE_XAI,
        "Xiaomi" => AssetId::SIMPLE_ICONS_XIAOMI,
        "Z.ai" => AssetId::BRANDS_ZAI,
        _ => return None,
    })
}

pub(super) fn engine_icon(theme: &ArtisanTheme, engine: artisan_api::EngineId) -> AssetId {
    match engine {
        artisan_api::EngineId::Claude => AssetId::SVGL_CLAUDE_AI,
        artisan_api::EngineId::Codex => AssetId::SVGL_OPENAI,
        artisan_api::EngineId::OpenCode if theme.colors.mode.is_dark() => AssetId::BRANDS_OPENCODE,
        artisan_api::EngineId::OpenCode => AssetId::BRANDS_OPENCODE_LIGHT,
        artisan_api::EngineId::Antigravity => AssetId::SVGL_ANTIGRAVITY,
    }
}

pub(super) fn axis_options(
    composer: &super::super::controller::Composer,
    host: &editor_core::HostData,
    axis: super::super::picker::Axis,
) -> Option<Vec<super::super::picker::AxisOption>> {
    let preview = composer
        .picker
        .pane_config(host, composer.effective_config(host))?;
    let model = super::super::picker::configured_model(host, &preview);
    Some(composer.picker.axis_options(axis, &preview, model))
}

pub(super) fn choose_axis_config(
    composer: &mut super::super::controller::Composer,
    core: &mut editor_core::Core,
    host_id: &editor_core::HostId,
    config: artisan_api::EngineConfig,
) {
    let host = core
        .host_mut(host_id)
        .expect("invariant: the composer's host stays in the store while it dispatches");
    composer.apply_permissions(host, config.permissions);
    composer.config = Some(config.clone());
    composer.edited();
    host.remember_model_config(config);
}
