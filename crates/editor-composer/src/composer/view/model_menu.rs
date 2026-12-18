#![expect(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "the model picker paints its own shell, panes, pills and thumbs from raw Aqua primitives that no kit surface provides"
)]

use super::{ComposerAction, Dispatch, MENU_VIEWPORT_MARGIN, ModelMenuFrame};
use aqua_core::{CursorIcon, DisplayItem, Insets, Oklch, Point, Role, Transform2D};
use aqua_text::{FontFamily, FontWeight, TextStyle, overflow::OverflowMode};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element, Scroll, Text},
    style::{Axis as LayoutAxis, Length, Style},
};
use editor_assets::{AssetId, Presentation};
use editor_ui::kit::bare_button;
use editor_ui::{
    carved::{Carve, lamp::Lamp, tabs::selection, well::sunken},
    chrome::glide::{CubicBezier, Glide, Transition},
    kit::{
        Divider, Finish, Hover, IconButton, IconButtonSize, IconSize, Link, LinkTone, Picker,
        Spaced, Surface, Underlay, live, surface::Depth,
    },
    theme::{self, ArtisanTheme, Opacity},
};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

const SHELL_MAX_WIDTH: f32 = 536.0;
const SHELL_MIN_WIDTH: f32 = 320.0;
const SHELL_PADDING: f32 = 6.0;
const SHELL_GAP: f32 = 6.0;
const SHELL_RADIUS: f32 = 14.0;

const ENG_BAR_INSET: f32 = 8.0;
const ENG_BAR_GAP: f32 = 4.0;
const ENG_BAR_PADDING: f32 = 3.0;
const ENG_BAR_RADIUS: f32 = 9.0;
const ENG_BTN_WIDTH: f32 = 36.0;
const ENG_BTN_HEIGHT: f32 = 32.0;
const ENG_BTN_RADIUS: f32 = 6.5;
const ENG_BAR_HEIGHT: f32 = 2.0f32.mul_add(ENG_BAR_PADDING, ENG_BTN_HEIGHT);

const ENG_BAR_SPACE: f32 = ENG_BAR_INSET + ENG_BAR_HEIGHT + ENG_BAR_GAP;
const MODEL_LIST_HEIGHT: f32 = 286.0;
const LEFT_HEIGHT: f32 = ENG_BAR_SPACE + MODEL_LIST_HEIGHT;
const SHELL_MIN_HEIGHT: f32 = 2.0f32.mul_add(SHELL_PADDING, LEFT_HEIGHT);

const MODEL_LIST_LEAST: f32 = 150.0;

const PHONE_HEADER_HEIGHT: f32 = 40.0;

pub(super) fn height_below_header(theme: &ArtisanTheme, viewport_height: f32) -> f32 {
    if theme.form.phone() {
        viewport_height - PHONE_HEADER_HEIGHT
    } else {
        viewport_height
    }
}

pub(super) fn shortfall(viewport_height: f32) -> f32 {
    (SHELL_MIN_HEIGHT + MENU_VIEWPORT_MARGIN - viewport_height)
        .clamp(0.0, MODEL_LIST_HEIGHT - MODEL_LIST_LEAST)
}

const RIGHT_WIDTH: f32 = 170.0;
const RIGHT_PADDING: f32 = 10.0;
const RIGHT_RADIUS: f32 = 10.0;
const RIGHT_GAP: f32 = 10.0;
const RIGHT_INNER_HEIGHT: f32 = 2.0f32.mul_add(-RIGHT_PADDING, LEFT_HEIGHT);
const TRACK_PADDING: f32 = 4.0;
const TRACK_RADIUS: f32 = THUMB_RADIUS + TRACK_PADDING;
const THUMB_RADIUS: f32 = 6.0;
const OPT_HEIGHT: f32 = 28.0;
const OPT_INSET: f32 = 1.0;
const TRACK_INNER_WIDTH: f32 =
    2.0f32.mul_add(-TRACK_PADDING, 2.0f32.mul_add(-RIGHT_PADDING, RIGHT_WIDTH));
const CTRL_LABEL_HEIGHT: f32 = 15.0;
const CTRL_GAP: f32 = 5.0;

pub(super) const MODEL_EDGE_TOP: &str = "composer-model-edge-top";
pub(super) const MODEL_EDGE_BOTTOM: &str = "composer-model-edge-bottom";

const THUMB_TRANSITION: Transition = Transition {
    duration: Duration::from_millis(220),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Track {
    Vertical { divider: Option<(f32, f32)> },
    Horizontal { width: f32 },
}

impl Track {
    pub(super) fn new(
        theme: &ArtisanTheme,
        axis: super::super::picker::Axis,
        options: &[super::super::picker::AxisOption],
    ) -> Self {
        if axis_uses_vertical_track(axis, options) {
            Self::vertical(theme, divider_index(options))
        } else {
            Self::Horizontal {
                width: column_width(options.len()),
            }
        }
    }

    fn vertical(theme: &ArtisanTheme, divider: Option<usize>) -> Self {
        Self::Vertical {
            divider: divider.map(|i| (super::rows(i - 1), Divider::Rule.height(theme))),
        }
    }

    fn transform(self, position: f32) -> Transform2D {
        match self {
            Self::Vertical { divider } => {
                let offset = divider.map_or(0.0, |(before, height)| {
                    (position - before).clamp(0.0, 1.0) * height
                });
                Transform2D::translate(0.0, position.mul_add(OPT_HEIGHT, offset))
            }
            Self::Horizontal { width } => Transform2D::translate(position * width, 0.0),
        }
    }
}

fn column_width(count: usize) -> f32 {
    TRACK_INNER_WIDTH / super::rows(count.max(1))
}

fn thumb_span(count: usize, size: f32) -> (f32, f32) {
    let inset = if count > 1 { OPT_INSET } else { 0.0 };
    (TRACK_PADDING + inset, 2.0f32.mul_add(-inset, size))
}

fn option_hover(theme: &ArtisanTheme, axis: LayoutAxis, selected: bool) -> Option<Element> {
    (!selected).then(|| {
        let (x, y) = match axis {
            LayoutAxis::Row => (OPT_INSET, 0.0),
            LayoutAxis::Column => (0.0, OPT_INSET),
        };
        live::layer(Hover::Neutral, theme, THUMB_RADIUS, false).style(Style::new().absolute_at(
            Some(x),
            Some(y),
            Some(x),
            Some(y),
        ))
    })
}

fn move_layer(app: &mut aqua::UiApp, key: &str, transform: Transform2D) -> bool {
    let Some(node) = editor_ui::scroll_edge::keyed(app, key) else {
        return false;
    };
    let mut paint = app
        .tree()
        .paint(node)
        .expect("invariant: a mounted picker indicator has paint");
    paint.transform = Some(transform);
    app.tree_mut().set_paint(node, paint)
}

#[derive(Debug)]
struct Thumb {
    axis: super::super::picker::Axis,
    track: Track,
    position: Glide,
}

#[derive(Debug, Default)]
pub(crate) struct PickerMotion {
    axis_thumbs: Vec<Thumb>,
    last_model: Option<(artisan_api::EngineId, Option<String>)>,
}

impl PickerMotion {
    pub(crate) fn reset(&mut self) {
        self.axis_thumbs.clear();
        self.last_model = None;
    }

    pub(crate) fn animating(&self) -> bool {
        self.axis_thumbs
            .iter()
            .any(|thumb| thumb.position.running())
    }

    pub(super) fn advance(&mut self, app: &mut aqua::UiApp, now: Instant) -> bool {
        let mut changed = false;
        for thumb in &mut self.axis_thumbs {
            if thumb.position.running() {
                let index = thumb.position.value(now, THUMB_TRANSITION);
                let key = format!("composer-tuning-{:?}-thumb", thumb.axis);
                changed |= move_layer(app, &key, thumb.track.transform(index));
                thumb.position = thumb.position.settle(now);
            }
        }
        changed
    }

    pub(super) fn step_axes(
        &mut self,
        model_key: Option<(artisan_api::EngineId, Option<String>)>,
        targets: &[(super::super::picker::Axis, usize, Track)],
        opening: bool,
        reduced: bool,
        now: Instant,
    ) -> Vec<(super::super::picker::Axis, f32)> {
        let model_changed = self.last_model != model_key;
        self.last_model = model_key;
        if opening || model_changed {
            self.axis_thumbs.clear();
        }
        let mut values = Vec::with_capacity(targets.len());
        self.axis_thumbs
            .retain(|thumb| targets.iter().any(|(axis, _, _)| *axis == thumb.axis));
        for &(axis, index, track) in targets {
            let target = super::rows(index);
            let slot = self.axis_thumbs.iter_mut().find(|thumb| thumb.axis == axis);
            let existing = slot
                .as_deref()
                .filter(|thumb| thumb.track == track)
                .map(|thumb| thumb.position);
            let next = match existing {
                Some(current) if !opening && !reduced && !model_changed => {
                    if current.target().to_bits() == target.to_bits() {
                        current
                    } else {
                        current.retarget(target, now, THUMB_TRANSITION, false)
                    }
                }
                _ => Glide::Resting(target),
            };
            let value = next.value(now, THUMB_TRANSITION);
            let thumb = Thumb {
                axis,
                track,
                position: next.settle(now),
            };
            if let Some(slot) = slot {
                *slot = thumb;
            } else {
                self.axis_thumbs.push(thumb);
            }
            values.push((axis, value));
        }
        values
    }
}

#[derive(Clone, Copy)]
struct PickerPalette {
    shell: theme::Oklch,
    pane: theme::Oklch,
    ink: Oklch,
    ink_dim: Oklch,
    ink_faint: Oklch,
}

impl PickerPalette {
    fn of(theme: &ArtisanTheme) -> Self {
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
fn to_hsla(color: Oklch) -> aqua::style::Hsla {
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

fn picker_text(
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

pub(super) const TUNING_AXES: [super::super::picker::Axis; 7] = [
    super::super::picker::Axis::Thinking,
    super::super::picker::Axis::Context,
    super::super::picker::Axis::Speed,
    super::super::picker::Axis::Permission,
    super::super::picker::Axis::Variant,
    super::super::picker::Axis::Activation,
    super::super::picker::Axis::Compaction,
];

fn axis_label(axis: super::super::picker::Axis) -> &'static str {
    if axis == super::super::picker::Axis::Context {
        "Context"
    } else {
        axis.title()
    }
}

fn axis_uses_vertical_track(
    axis: super::super::picker::Axis,
    options: &[super::super::picker::AxisOption],
) -> bool {
    axis == super::super::picker::Axis::Thinking
        || options.len() > 3
        || options.iter().any(|option| option.label.len() > 14)
}

fn engine_tab_width(list_width: f32, engines: usize) -> f32 {
    let strip = 2.0f32.mul_add(-(ENG_BAR_INSET + ENG_BAR_PADDING), list_width);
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
            .absolute_at(
                Some(ENG_BAR_INSET),
                Some(ENG_BAR_INSET),
                Some(ENG_BAR_INSET),
                None,
            )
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
    super::super::picker::gate(status).map(|state| state.message().to_owned())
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
    } else if active {
        1.0
    } else {
        0.65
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
        .children((!active).then(|| live::layer(Hover::Neutral, theme, ENG_BTN_RADIUS, false)))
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
    let button = if active { button } else { live::track(button) };
    match reason {
        Some(reason) => button.aria_description(reason),
        None => button,
    }
}

pub(super) fn model_gate_row(
    theme: &ArtisanTheme,
    engine: artisan_api::EngineId,
    gate: super::super::picker::Gate,
    dispatch: &Dispatch,
) -> Element {
    let palette = PickerPalette::of(theme);
    let mut body = Container::column()
        .height(super::super::model_list::gate_row_height(theme))
        .padded(super::super::model_list::GATE_PADDING)
        .spaced(super::super::model_list::GATE_GAP)
        .style(Style::new().flex_shrink(0.0))
        .child(
            picker_text(theme, gate.message(), 12.5, 17.0, false, palette.ink_dim)
                .wrap(true)
                .build(),
        );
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
        PADDING_BOTTOM, PADDING_TOP, PADDING_X, ROW_GAP_PX, SECTION_SPACER, group_row_height,
        model_row_height,
    };
    use super::super::picker::ModelRow;
    let row_inset = SHELL_PADDING + PADDING_X;
    let mut rows = Container::column().style(
        Style::new()
            .flex_shrink(0.0)
            .row_gap(ROW_GAP_PX)
            .padding_insets(Insets {
                top: SHELL_PADDING + ENG_BAR_SPACE + PADDING_TOP,
                right: SHELL_PADDING + PADDING_X,
                bottom: SHELL_PADDING + PADDING_BOTTOM,
                left: row_inset,
            }),
    );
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
                                    right: 8.0,
                                    bottom: 4.0,
                                    left: 8.0,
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
                    rows = rows.child(model_gate_row(theme, engine, gate, dispatch));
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
                                right: 8.0,
                                bottom: 4.0,
                                left: 8.0,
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
                        right: 9.0,
                        bottom: 0.0,
                        left: 9.0,
                    })
                    .column_gap(10.0)
                    .radius(Length::Px(8.0))
                    .align(AlignItems::CENTER);
                let mut button = bare_button()
                    .height(model_row_height(theme))
                    .style(row_style)
                    .child(live::layer(Hover::Neutral, theme, 8.0, false))
                    .child(glyph(icon, 14.0, palette.ink))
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
                if chosen {
                    button = button.child(Lamp::Left.layer(
                        theme,
                        -row_inset,
                        model_row_height(theme) / 2.0,
                        id,
                    ));
                }
                let row = live::track(
                    button
                        .build()
                        .with_key(format!("composer-model-{engine}-{id}"))
                        .role(Role::MenuItem)
                        .aria_label(model.name.clone())
                        .aria_selected(chosen)
                        .cursor(CursorIcon::Pointer),
                );
                rows = rows.child(row);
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
                SHELL_PADDING + ENG_BAR_INSET + ENG_BAR_HEIGHT / 2.0,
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

fn divider_index(options: &[super::super::picker::AxisOption]) -> Option<usize> {
    options
        .iter()
        .position(|option| option.special)
        .filter(|index| *index > 0)
}

fn vertical_track(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    axis: super::super::picker::Axis,
    label: &'static str,
    options: &[super::super::picker::AxisOption],
    thumb_index: Option<f32>,
    dispatch: &Dispatch,
) -> Element {
    let carve = Carve::of(theme);
    let mut track = Container::column().style(
        sunken(&carve, TRACK_RADIUS)
            .width(Length::Pct(100.0))
            .padding(Length::Px(TRACK_PADDING)),
    );
    let divider = divider_index(options);
    if let Some(position) = thumb_index {
        let (top, height) = thumb_span(options.len(), OPT_HEIGHT);
        let thumb = selection(
            &carve,
            THUMB_RADIUS,
            Style::new()
                .absolute_at(Some(TRACK_PADDING), Some(top), Some(TRACK_PADDING), None)
                .height(Length::Px(height))
                .transform(Track::vertical(theme, divider).transform(position)),
        )
        .with_key(format!("composer-tuning-{axis:?}-thumb"));
        track = track.child(thumb);
    }
    for (index, option) in options.iter().enumerate() {
        if divider == Some(index) {
            track = track.child(
                Divider::Rule
                    .build(theme, TRACK_PADDING)
                    .exclude_from_hit_testing(),
            );
        }
        let emit = Rc::clone(dispatch);
        let color = if option.selected {
            WHITE
        } else {
            palette.ink_dim
        };
        let button = bare_button()
            .height(OPT_HEIGHT)
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .padding_insets(Insets {
                        top: 0.0,
                        right: 10.0,
                        bottom: 0.0,
                        left: 10.0,
                    })
                    .radius(Length::Px(THUMB_RADIUS))
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::START),
            )
            .children(option_hover(theme, LayoutAxis::Column, option.selected))
            .child(
                picker_text(theme, option.label.clone(), 12.5, 16.0, false, color)
                    .wrap(false)
                    .overflow(OverflowMode::EndEllipsis)
                    .build(),
            )
            .on_activate(move || emit(ComposerAction::ChooseAxis { axis, index }))
            .build()
            .with_key(format!("composer-tuning-{axis:?}-{index}"))
            .role(Role::RadioButton)
            .aria_label(option.label.clone())
            .aria_checked(option.selected)
            .cursor(CursorIcon::Pointer);
        let button = if option.selected {
            button
        } else {
            live::track(button)
        };
        track = track.child(button);
    }
    track
        .build()
        .with_key(format!("composer-tuning-{axis:?}"))
        .role(Role::RadioGroup)
        .aria_label(label)
}

struct TuningActions<'a> {
    dispatch: &'a Dispatch,
    target: (editor_core::HostInstance, u64),
}

impl TuningActions<'_> {
    fn explain(&self, button: Element, anchor: String, label: String) -> Element {
        let dispatch = Rc::clone(self.dispatch);
        let (instance, generation) = self.target;
        let explain = move |hovered| {
            dispatch(ComposerAction::TooltipHover {
                instance,
                generation,
                anchor: anchor.clone(),
                content: Some(super::super::picker::TooltipContent {
                    anchor: anchor.clone(),
                    advisory: None,
                    text: label.clone(),
                    placement: super::super::picker::TooltipPlacement::Above,
                }),
                hovered,
            });
        };
        button
            .on_hover_change(explain.clone())
            .on_focus_change(explain)
    }
}

fn speed_icon(level: artisan_api::SpeedLevel, color: Oklch) -> Element {
    use artisan_api::SpeedLevel;

    let bolt = || glyph(AssetId::TABLER_BOLT_FILLED, 16.0, color);
    match level {
        SpeedLevel::Normal => glyph(AssetId::ARTISAN_BOLT, 16.0, color),
        SpeedLevel::Fast => bolt(),
        SpeedLevel::Superfast => Container::row().child(bolt()).child(bolt()).build(),
    }
}

fn horizontal_track(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    axis: super::super::picker::Axis,
    label: &'static str,
    options: &[super::super::picker::AxisOption],
    thumb_index: Option<f32>,
    actions: &TuningActions<'_>,
) -> Element {
    let count = options.len().max(1);
    let col_width = column_width(count);
    let compact = axis == super::super::picker::Axis::Speed && count > 2;
    let mono = axis == super::super::picker::Axis::Context;
    let carve = Carve::of(theme);
    let mut track = Container::row().style(
        sunken(&carve, TRACK_RADIUS)
            .width(Length::Pct(100.0))
            .padding(Length::Px(TRACK_PADDING))
            .align(AlignItems::CENTER),
    );
    if let Some(position) = thumb_index {
        let (left, width) = thumb_span(count, col_width);
        let thumb = selection(
            &carve,
            THUMB_RADIUS,
            Style::new()
                .absolute_at(Some(left), Some(TRACK_PADDING), None, None)
                .width(Length::Px(width))
                .height(Length::Px(OPT_HEIGHT))
                .transform(Track::Horizontal { width: col_width }.transform(position)),
        )
        .with_key(format!("composer-tuning-{axis:?}-thumb"));
        track = track.child(thumb);
    }
    for (index, option) in options.iter().enumerate() {
        let emit = Rc::clone(actions.dispatch);
        let color = if option.selected {
            WHITE
        } else {
            palette.ink_dim
        };
        let speed = option
            .apply
            .speed
            .as_deref()
            .filter(|_| compact)
            .and_then(artisan_api::SpeedLevel::from_native);
        let anchor = format!("composer-tuning-{axis:?}-{index}");
        let button = bare_button()
            .width(col_width)
            .height(OPT_HEIGHT)
            .style(
                Style::new()
                    .flex_shrink(0.0)
                    .padding_insets(Insets {
                        top: 0.0,
                        right: 4.0,
                        bottom: 0.0,
                        left: 4.0,
                    })
                    .radius(Length::Px(THUMB_RADIUS))
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER),
            )
            .children(option_hover(theme, LayoutAxis::Row, option.selected))
            .child(match speed {
                Some(level) => speed_icon(level, color),
                None => picker_text(theme, option.label.clone(), 12.0, 16.0, mono, color)
                    .wrap(false)
                    .overflow(OverflowMode::EndEllipsis)
                    .build(),
            })
            .on_activate(move || emit(ComposerAction::ChooseAxis { axis, index }))
            .build()
            .with_key(anchor.clone())
            .role(Role::RadioButton)
            .aria_label(option.label.clone())
            .aria_checked(option.selected)
            .cursor(CursorIcon::Pointer);
        let button = if option.selected {
            button
        } else {
            live::track(button)
        };
        track = track.child(if compact {
            actions.explain(button, anchor, option.label.clone())
        } else {
            button
        });
    }
    track
        .build()
        .with_key(format!("composer-tuning-{axis:?}"))
        .role(Role::RadioGroup)
        .aria_label(label)
}

#[derive(Default)]
pub(super) struct TuningHeight(f32);

impl TuningHeight {
    pub(super) fn push(
        &mut self,
        theme: &ArtisanTheme,
        axis: super::super::picker::Axis,
        options: &[super::super::picker::AxisOption],
    ) {
        let rows = if axis_uses_vertical_track(axis, options) {
            super::rows(options.len())
        } else {
            1.0
        };
        let divider = divider_index(options).map_or(0.0, |_| Divider::Rule.height(theme));
        let track = rows.mul_add(OPT_HEIGHT, 2.0f32.mul_add(TRACK_PADDING, divider));
        self.0 += RIGHT_GAP + CTRL_LABEL_HEIGHT + CTRL_GAP + track;
    }

    pub(super) fn list_height(&self, viewport_height: f32) -> f32 {
        let shortfall = shortfall(viewport_height);
        MODEL_LIST_HEIGHT - shortfall
            + (self.0 - RIGHT_GAP - (RIGHT_INNER_HEIGHT - shortfall)).max(0.0)
    }
}

fn tuning_control(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    axis: super::super::picker::Axis,
    options: &[super::super::picker::AxisOption],
    thumb_index: Option<f32>,
    actions: &TuningActions<'_>,
) -> Option<Element> {
    if options.is_empty() {
        return None;
    }
    let label = axis_label(axis);
    let vertical = axis_uses_vertical_track(axis, options);
    let track = if vertical {
        vertical_track(
            theme,
            palette,
            axis,
            label,
            options,
            thumb_index,
            actions.dispatch,
        )
    } else {
        horizontal_track(theme, palette, axis, label, options, thumb_index, actions)
    };
    let control = Container::column()
        .style(Style::new().row_gap(CTRL_GAP).flex_shrink(0.0))
        .child(
            Container::row()
                .style(Style::new().padding_insets(Insets {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 2.0,
                }))
                .child(
                    picker_text(
                        theme,
                        label,
                        11.5,
                        CTRL_LABEL_HEIGHT,
                        false,
                        palette.ink_faint,
                    )
                    .wrap(false)
                    .build(),
                )
                .build(),
        )
        .child(track)
        .build();
    Some(control)
}

fn change_notes(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    picker: &super::super::picker::PickerState,
    config: &artisan_api::EngineConfig,
    model: &artisan_api::Model,
) -> Vec<Element> {
    model
        .resolve_config(config, &picker.customizations)
        .changes
        .into_iter()
        .map(|change| {
            picker_text(
                theme,
                format!("{}: {}", change.axis.title(), change.reason),
                11.5,
                15.0,
                false,
                palette.ink_faint,
            )
            .wrap(true)
            .build()
        })
        .collect()
}

fn right_pane(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    host: &editor_core::HostData,
    picker: &super::super::picker::PickerState,
    current: Option<&artisan_api::EngineConfig>,
    frame: &ModelMenuFrame,
    actions: &TuningActions<'_>,
) -> Option<Element> {
    let config = picker.pane_config(host, current.cloned())?;
    let model = host.engines.get(&config.engine).and_then(|status| {
        status
            .models
            .iter()
            .find(|model| Some(&model.id) == config.model.as_ref())
    });
    let mut controls = Vec::new();

    for axis in TUNING_AXES {
        let options = picker.axis_options(axis, &config, model);
        let thumb = frame
            .axis_thumbs
            .iter()
            .find(|(existing, _)| *existing == axis)
            .map(|(_, value)| *value)
            .or_else(|| {
                options
                    .iter()
                    .position(|option| option.selected)
                    .map(super::rows)
            });
        controls.extend(tuning_control(
            theme, palette, axis, &options, thumb, actions,
        ));
    }
    controls
        .extend(model.map_or_default(|model| change_notes(theme, palette, picker, &config, model)));
    let body = if controls.len() >= 3 {
        let mut controls = controls.into_iter();
        let lead = controls
            .next()
            .expect("invariant: at least three tuning controls");
        let packed = Container::column()
            .style(Style::new().width(Length::Pct(100.0)).row_gap(RIGHT_GAP))
            .children(controls)
            .build();
        Container::column()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .min_height(Length::Px(RIGHT_INNER_HEIGHT - frame.shortfall))
                    .row_gap(RIGHT_GAP)
                    .justify(JustifyContent::SPACE_BETWEEN),
            )
            .child(lead)
            .child(packed)
            .build()
    } else {
        Container::column()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .row_gap(RIGHT_GAP)
                    .justify(JustifyContent::START),
            )
            .children(controls)
            .build()
    };
    let pane = Container::column()
        .clip(true)
        .style(
            Depth::Raised
                .style(theme, palette.pane)
                .flex_grow(1.0)
                .padding(Length::Px(RIGHT_PADDING))
                .radius(Length::Px(RIGHT_RADIUS))
                .shadows(editor_ui::chrome::card::rest_shadows(theme)),
        )
        .child(body)
        .build();
    Some(
        Container::column()
            .width(RIGHT_WIDTH)
            .style(
                Style::new()
                    .flex_shrink(0.0)
                    .radius(Length::Px(RIGHT_RADIUS)),
            )
            .child(pane)
            .child(editor_ui::carved::face::Outline::of(theme).layer(RIGHT_RADIUS))
            .build()
            .with_key("composer-model-tuning"),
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
    let right = right_pane(
        theme,
        palette,
        host,
        picker,
        current,
        frame,
        &TuningActions {
            dispatch,
            target: tooltip_target,
        },
    );
    let width = SHELL_MAX_WIDTH.min((viewport.w - MENU_VIEWPORT_MARGIN).max(SHELL_MIN_WIDTH));
    let beside = right.as_ref().map_or(0.0, |_| RIGHT_WIDTH + SHELL_GAP);
    let list_width = 2.0f32.mul_add(-SHELL_PADDING, width) - beside;
    let left = Container::column()
        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
        .child(model_list_pane(
            theme, palette, host, picker, current, frame, dispatch,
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
        .build();
    let content = Container::row()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .padding(Length::Px(SHELL_PADDING))
                .column_gap(SHELL_GAP)
                .align(AlignItems::STRETCH),
        )
        .child(left)
        .children(right)
        .build();
    let shell_inner = Container::column()
        .clip(true)
        .style(
            Depth::Raised
                .style(theme, palette.shell)
                .width(Length::Pct(100.0))
                .radius(Length::Px(SHELL_RADIUS)),
        )
        .children(
            theme
                .form
                .phone()
                .then(|| phone_header(theme, palette, dispatch)),
        )
        .child(
            Scroll::new()
                .layout("column")
                .style(Style::new().max_height(Length::Px(
                    (height_below_header(theme, viewport.h) - MENU_VIEWPORT_MARGIN).max(1.0),
                )))
                .child(content)
                .build()
                .with_key("composer-model-page"),
        )
        .build();
    Container::column()
        .fill(Oklch::TRANSPARENT)
        .style(
            Style::new()
                .width(Length::Px(width))
                .radius(Length::Px(SHELL_RADIUS))
                .shadows(Surface::Picker(Picker::Sheet).shadows(theme)),
        )
        .child(shell_inner)
        .child(editor_ui::carved::face::Outline::of(theme).layer(SHELL_RADIUS))
        .build()
        .with_key("composer-model-menu")
}

fn phone_header(theme: &ArtisanTheme, palette: PickerPalette, dispatch: &Dispatch) -> Element {
    let close = Rc::clone(dispatch);
    Container::row()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Px(PHONE_HEADER_HEIGHT))
                .flex_shrink(0.0)
                .padding_insets(Insets {
                    top: SHELL_PADDING,
                    right: SHELL_PADDING,
                    bottom: 0.0,
                    left: 2.0f32.mul_add(SHELL_PADDING, ENG_BAR_INSET),
                })
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .child(
            picker_text(theme, "Model", 13.0, 18.0, false, palette.ink)
                .wrap(false)
                .build(),
        )
        .child(
            IconButton::new(
                "composer-model-close",
                *theme,
                AssetId::TABLER_X,
                "Close",
                IconButtonSize::Md,
                Finish::Plain,
            )
            .muted()
            .on_activate(move |_| close(ComposerAction::ClosePicker))
            .build(),
        )
        .build()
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
    let model = host.engines.get(&preview.engine).and_then(|status| {
        preview
            .model
            .as_ref()
            .and_then(|id| status.models.iter().find(|model| &model.id == id))
    });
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
