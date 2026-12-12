#![expect(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "the model picker paints its own shell, panes, pills and thumbs from raw Aqua primitives that no kit surface provides"
)]

use super::{ComposerAction, Dispatch, MENU_VIEWPORT_MARGIN, ModelMenuFrame};
use aqua::ShadowLayer;
use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, CursorIcon, DisplayItem, GradientColorSpace,
    Insets, Oklch, Point, Role,
};
use aqua_text::{FontFamily, FontWeight, TextStyle, overflow::OverflowMode};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Button, Canvas, Container, Element, Scroll, Text},
    style::{Length, Style},
};
use editor_assets::{AssetId, Presentation};
use editor_ui::{
    chrome::glide::{CubicBezier, Glide, Transition},
    kit::{Hover, IconSize, Link, LinkTone, Spaced, live},
    theme::{ArtisanTheme, Opacity},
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
const SHELL_BLUR: f32 = 22.0;

const ENG_BAR_MARGIN_TOP: f32 = 8.0;
const ENG_BAR_MARGIN_X: f32 = 8.0;
const ENG_BAR_MARGIN_BOTTOM: f32 = 4.0;
const ENG_BAR_PADDING: f32 = 3.0;
const ENG_BAR_RADIUS: f32 = 9.0;
const ENG_BTN_WIDTH: f32 = 36.0;
const ENG_BTN_HEIGHT: f32 = 32.0;
const ENG_BTN_RADIUS: f32 = 6.5;
const ENG_BAR_HEIGHT: f32 = ENG_BTN_HEIGHT + 2.0 * ENG_BAR_PADDING;

pub(super) const MODEL_LIST_HEIGHT: f32 = 286.0;
const LEFT_HEIGHT: f32 =
    ENG_BAR_MARGIN_TOP + ENG_BAR_HEIGHT + ENG_BAR_MARGIN_BOTTOM + MODEL_LIST_HEIGHT;

const RIGHT_WIDTH: f32 = 170.0;
const RIGHT_PADDING: f32 = 10.0;
const RIGHT_RADIUS: f32 = 10.0;
const RIGHT_GAP: f32 = 10.0;
const RIGHT_INNER_HEIGHT: f32 = LEFT_HEIGHT - 2.0 * RIGHT_PADDING;
const TRACK_PADDING: f32 = 2.0;
const TRACK_RADIUS: f32 = 8.0;
const THUMB_RADIUS: f32 = 6.0;
const OPT_HEIGHT: f32 = 26.0;
const TRACK_INNER_WIDTH: f32 = RIGHT_WIDTH - 2.0 * RIGHT_PADDING - 2.0 * TRACK_PADDING;
const CTRL_LABEL_HEIGHT: f32 = 15.0;
const CTRL_GAP: f32 = 5.0;

pub(super) const MODEL_EDGE_TOP: &str = "composer-model-edge-top";
pub(super) const MODEL_EDGE_BOTTOM: &str = "composer-model-edge-bottom";

const PILL_TRANSITION: Transition = Transition {
    duration: Duration::from_millis(240),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

const THUMB_TRANSITION: Transition = Transition {
    duration: Duration::from_millis(220),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
const BLACK: Oklch = Oklch::new(0.0, 0.0, 0.0);

#[derive(Debug, Default)]
pub(crate) struct PickerMotion {
    engine_pill: Option<Glide>,
    axis_thumbs: Vec<(super::super::picker::Axis, Glide)>,
    last_model: Option<(artisan_api::EngineId, Option<String>)>,
}

impl PickerMotion {
    pub(crate) fn reset(&mut self) {
        self.engine_pill = None;
        self.axis_thumbs.clear();
        self.last_model = None;
    }

    pub(crate) fn animating(&self) -> bool {
        self.engine_pill.as_ref().is_some_and(Glide::running)
            || self.axis_thumbs.iter().any(|(_, glide)| glide.running())
    }

    pub(crate) fn step_engine(
        &mut self,
        index: Option<usize>,
        opening: bool,
        reduced: bool,
        now: Instant,
    ) -> Option<f32> {
        let index = index?;
        let target = super::rows(index) * ENG_BTN_WIDTH;
        let next = match self.engine_pill {
            Some(current) if !opening && !reduced => {
                if current.target().to_bits() == target.to_bits() {
                    current
                } else {
                    current.retarget(target, now, PILL_TRANSITION, false)
                }
            }
            _ => Glide::Resting(target),
        };
        let value = next.value(now, PILL_TRANSITION);
        self.engine_pill = Some(next.settle(now));
        Some(value)
    }

    pub(crate) fn step_axes(
        &mut self,
        model_key: Option<(artisan_api::EngineId, Option<String>)>,
        targets: &[(super::super::picker::Axis, Option<usize>)],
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
        for &(axis, selected) in targets {
            let Some(index) = selected else {
                self.axis_thumbs.retain(|(existing, _)| *existing != axis);
                continue;
            };
            let target = super::rows(index);
            let existing = self
                .axis_thumbs
                .iter()
                .find(|(existing, _)| *existing == axis)
                .map(|(_, glide)| *glide);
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
            let settled = next.settle(now);
            if let Some((_, slot)) = self.axis_thumbs.iter_mut().find(|(a, _)| *a == axis) {
                *slot = settled;
            } else {
                self.axis_thumbs.push((axis, settled));
            }
            values.push((axis, value));
        }
        values
    }
}

#[derive(Clone, Copy)]
struct PickerPalette {
    dark: bool,
    shell: Oklch,
    pane: Oklch,
    well: Oklch,
    thumb: Oklch,
    row_active: Oklch,
    ink: Oklch,
    ink_dim: Oklch,
    ink_faint: Oklch,
    link: Oklch,
    shadow_tint: Oklch,
    pill_glow_top: Oklch,
}

impl PickerPalette {
    fn of(theme: &ArtisanTheme) -> Self {
        if theme.colors.mode.is_dark() {
            Self {
                dark: true,
                shell: Oklch::new(0.15, 0.0, 0.0).with_alpha(0.94),
                pane: Oklch::new(0.178, 0.0, 0.0).with_alpha(0.96),
                well: Oklch::new(0.13, 0.0, 0.0).with_alpha(0.88),
                thumb: Oklch::new(0.265, 0.0, 0.0),
                row_active: Oklch::new(0.623, 0.214, 259.815).with_alpha(0.14),
                ink: WHITE,
                ink_dim: Oklch::new(0.709, 0.0, 0.0),
                ink_faint: Oklch::new(0.56, 0.0, 0.0),
                link: Oklch::new(0.676, 0.075, 250.22),
                shadow_tint: Oklch::new(0.1, 0.03, 265.0),
                pill_glow_top: WHITE.with_alpha(0.42),
            }
        } else {
            Self {
                dark: false,
                shell: Oklch::new(0.955, 0.004, 262.0).with_alpha(0.96),
                pane: Oklch::new(0.988, 0.003, 262.0).with_alpha(0.98),
                well: Oklch::new(0.928, 0.005, 262.0).with_alpha(0.94),
                thumb: WHITE,
                row_active: Oklch::new(0.497, 0.106, 256.73).with_alpha(0.10),
                ink: Oklch::new(0.14, 0.01, 260.0),
                ink_dim: Oklch::new(0.45, 0.025, 260.0),
                ink_faint: Oklch::new(0.55, 0.022, 260.0),
                link: Oklch::new(0.497, 0.106, 256.73),
                shadow_tint: Oklch::new(0.21, 0.034, 264.665),
                pill_glow_top: WHITE.with_alpha(0.90),
            }
        }
    }

    fn overlay_shadows(self) -> Vec<ShadowLayer> {
        if self.dark {
            vec![
                shadow(0.0, 4.0, 12.0, -2.0, false, BLACK.with_alpha(0.28)),
                shadow(0.0, 18.0, 42.0, -8.0, false, BLACK.with_alpha(0.50)),
            ]
        } else {
            vec![
                shadow(0.0, 4.0, 12.0, -2.0, false, BLACK.with_alpha(0.06)),
                shadow(0.0, 18.0, 40.0, -8.0, false, BLACK.with_alpha(0.12)),
            ]
        }
    }

    fn pane_shadows(self) -> Vec<ShadowLayer> {
        if self.dark {
            vec![
                shadow(0.0, 2.0, 8.0, -1.0, false, BLACK.with_alpha(0.28)),
                shadow(0.0, 8.0, 20.0, -4.0, false, BLACK.with_alpha(0.36)),
            ]
        } else {
            vec![
                shadow(0.0, 2.0, 8.0, -1.0, false, BLACK.with_alpha(0.06)),
                shadow(0.0, 8.0, 20.0, -4.0, false, BLACK.with_alpha(0.10)),
            ]
        }
    }

    fn inset_shadows(self) -> Vec<ShadowLayer> {
        let (a1, a2) = if self.dark {
            (0.26, 0.16)
        } else {
            (0.09, 0.06)
        };
        vec![
            shadow(0.0, 1.0, 1.0, -0.5, true, self.shadow_tint.with_alpha(a1)),
            shadow(0.0, 3.0, 3.0, -1.5, true, self.shadow_tint.with_alpha(a2)),
        ]
    }

    fn pill_shadows(self) -> Vec<ShadowLayer> {
        let (top_hi, drop_a) = if self.dark {
            (WHITE.with_alpha(0.16), 0.30)
        } else {
            (WHITE.with_alpha(0.90), 0.08)
        };
        vec![
            shadow(0.0, 1.0, 0.0, 0.0, true, top_hi),
            shadow(0.0, 1.0, 3.0, 0.0, false, BLACK.with_alpha(drop_a)),
        ]
    }

    fn thumb_shadows(self) -> Vec<ShadowLayer> {
        let (top_hi, drop_a) = if self.dark {
            (WHITE.with_alpha(0.10), 0.24)
        } else {
            (WHITE.with_alpha(0.90), 0.08)
        };
        vec![
            shadow(0.0, 1.0, 0.0, 0.0, true, top_hi),
            shadow(0.0, 1.0, 2.0, 0.0, false, BLACK.with_alpha(drop_a)),
        ]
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

fn shadow(dx: f32, dy: f32, blur: f32, spread: f32, inset: bool, color: Oklch) -> ShadowLayer {
    ShadowLayer {
        dx,
        dy,
        blur,
        spread,
        inset,
        color,
    }
}

fn vertical_gradient(top: Oklch, bottom: Oklch) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle: 180.0,
        color_space: GradientColorSpace::Srgb,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: to_hsla(top),
            },
            BackgroundStop {
                percentage: 1.0,
                color: to_hsla(bottom),
            },
        ],
    }
}

fn shell_backdrop(palette: PickerPalette, radius: f32) -> Element {
    let fill = BackgroundPaint::Solid(to_hsla(palette.shell));
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(move |bounds| {
            let corners = CornerRadii::uniform(radius);
            vec![
                DisplayItem::BackdropBlurRounded {
                    bounds,
                    radius: SHELL_BLUR,
                    corners,
                },
                DisplayItem::BackgroundPaint {
                    bounds,
                    corners,
                    background: fill,
                },
            ]
        })
        .build()
        .exclude_from_hit_testing()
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

pub(super) const TUNING_AXES: [super::super::picker::Axis; 8] = [
    super::super::picker::Axis::Thinking,
    super::super::picker::Axis::Context,
    super::super::picker::Axis::Speed,
    super::super::picker::Axis::Permission,
    super::super::picker::Axis::Variant,
    super::super::picker::Axis::Special,
    super::super::picker::Axis::Activation,
    super::super::picker::Axis::Compaction,
];

fn axis_label(axis: super::super::picker::Axis) -> &'static str {
    match axis {
        super::super::picker::Axis::Thinking => "Effort",
        super::super::picker::Axis::Context => "Context",
        super::super::picker::Axis::Speed => "Speed",
        super::super::picker::Axis::Permission => "Permission",
        super::super::picker::Axis::Activation
        | super::super::picker::Axis::Special
        | super::super::picker::Axis::Variant
        | super::super::picker::Axis::Compaction => axis.title(),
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

fn model_engine_bar(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    engines: &[&artisan_api::EngineStatus],
    spied: Option<artisan_api::EngineId>,
    pill_x: Option<f32>,
    tooltip_target: (editor_core::HostInstance, u64),
    dispatch: &Dispatch,
) -> Element {
    let outline = editor_ui::carved::face::Outline::of(theme);
    let mut bar = Container::row().height(ENG_BAR_HEIGHT).style(
        Style::new()
            .flex_shrink(0.0)
            .margin_insets(Insets {
                top: ENG_BAR_MARGIN_TOP,
                right: ENG_BAR_MARGIN_X,
                bottom: ENG_BAR_MARGIN_BOTTOM,
                left: ENG_BAR_MARGIN_X,
            })
            .padding(Length::Px(ENG_BAR_PADDING))
            .radius(Length::Px(ENG_BAR_RADIUS))
            .background(palette.well)
            .shadows(palette.inset_shadows())
            .align(AlignItems::CENTER),
    );
    if let Some(x) = pill_x {
        let glow = Container::new()
            .style(
                Style::new()
                    .absolute_at(Some(6.0), Some(0.0), None, None)
                    .width(Length::Px(24.0))
                    .height(Length::Px(9.0))
                    .radius(Length::Px(6.0))
                    .background_paint(vertical_gradient(
                        palette.pill_glow_top,
                        WHITE.with_alpha(0.0),
                    )),
            )
            .build()
            .exclude_from_hit_testing();
        let pill = Container::new()
            .clip(true)
            .style(
                Style::new()
                    .absolute_at(Some(ENG_BAR_PADDING + x), Some(ENG_BAR_PADDING), None, None)
                    .width(Length::Px(ENG_BTN_WIDTH))
                    .height(Length::Px(ENG_BTN_HEIGHT))
                    .radius(Length::Px(ENG_BTN_RADIUS))
                    .background(palette.thumb)
                    .shadows(palette.pill_shadows()),
            )
            .child(glow)
            .child(outline.layer(ENG_BTN_RADIUS))
            .build()
            .with_key("composer-engine-pill")
            .exclude_from_hit_testing();
        bar = bar.child(pill);
    }
    for status in engines {
        let engine = status.engine;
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
        bar = bar.child(engine_tab(theme, engine, spied, reason, explain, dispatch));
    }
    bar.child(outline.layer(ENG_BAR_RADIUS)).build()
}

pub(super) fn engine_reason(status: &artisan_api::EngineStatus) -> Option<String> {
    use super::super::picker::Gate;
    let name = status.engine.display_name();
    super::super::picker::gate(status).map(|gate| match gate {
        Gate::NotInstalled => format!("{name} isn't installed on this Forge."),
        Gate::Installing => format!("Installing {name}…"),
        Gate::InstallFailed => format!("Installing {name} failed."),
        Gate::SignIn => format!("Sign in to {name} to use its models."),
        Gate::SigningIn => format!("Signing in to {name}…"),
        Gate::Checking => format!("Checking {name}…"),
        Gate::NoModels => format!("{name} hasn't reported any models."),
        Gate::DiscoveringModels | Gate::DiscoveryRetrying => {
            status.discovery.description(artisan_api::now())
        }
    })
}

pub(super) fn engine_tab(
    theme: &ArtisanTheme,
    engine: artisan_api::EngineId,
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
    let button = Button::builder()
        .width(ENG_BTN_WIDTH)
        .height(ENG_BTN_HEIGHT)
        .style(
            Style::new()
                .flex_shrink(0.0)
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
            picker_text(
                theme,
                format!("{} is not ready: {}.", engine.display_name(), gate.reason()),
                12.5,
                17.0,
                false,
                palette.ink_dim,
            )
            .wrap(true)
            .build(),
        );
    if let Some(action) = gate.action() {
        let name = engine.display_name();
        let action_label = match action {
            super::super::picker::GateAction::SignIn => format!("Sign in to {name}"),
            super::super::picker::GateAction::Install => format!("Install {name}"),
            super::super::picker::GateAction::OpenSettings => format!("Open {name} settings"),
        };
        let action = Rc::clone(dispatch);
        body = body.child(
            Link::new(
                format!("composer-engine-gate-{engine}"),
                *theme,
                LinkTone::Link,
                action_label,
            )
            .on_activate(move || action(ComposerAction::OpenEngineSettings(engine)))
            .build(),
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
    scroll: f32,
    dispatch: &Dispatch,
) -> Element {
    use super::super::model_list::{
        PADDING_BOTTOM, PADDING_TOP, PADDING_X, ROW_GAP_PX, SECTION_SPACER, group_row_height,
        model_row_height,
    };
    use super::super::picker::ModelRow;
    let mut rows = Container::column().style(
        Style::new()
            .flex_shrink(0.0)
            .row_gap(ROW_GAP_PX)
            .padding_insets(Insets {
                top: PADDING_TOP,
                right: PADDING_X,
                bottom: PADDING_BOTTOM,
                left: PADDING_X,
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
                let toggle = Button::builder()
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
                let mut row_style = Style::new()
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
                if chosen {
                    row_style = row_style.background(palette.row_active);
                }
                let mut button = Button::builder()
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
                    button = button.child(glyph(AssetId::TABLER_CHECK, 15.0, palette.link));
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
        .height(MODEL_LIST_HEIGHT)
        .clip(true)
        .style(Style::new().flex_shrink(0.0))
        .child(
            Scroll::new()
                .height(MODEL_LIST_HEIGHT)
                .offset(Point::new(0.0, scroll))
                .style(Style::new().column())
                .child(rows.build())
                .build()
                .with_key(editor_ui::scroll::MODEL_MENU),
        )
        .child(picker.model_edges.inset_band(
            MODEL_EDGE_TOP,
            editor_ui::scroll_edge::Edge::Top,
            editor_ui::scroll_edge::glass_shadow(theme),
            0.0,
        ))
        .child(picker.model_edges.inset_band(
            MODEL_EDGE_BOTTOM,
            editor_ui::scroll_edge::Edge::Bottom,
            editor_ui::scroll_edge::glass_shadow(theme),
            SHELL_RADIUS - SHELL_PADDING,
        ))
        .build()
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
    let outline = editor_ui::carved::face::Outline::of(theme);
    let mut track = Container::column().style(
        Style::new()
            .width(Length::Pct(100.0))
            .padding(Length::Px(TRACK_PADDING))
            .radius(Length::Px(TRACK_RADIUS))
            .background(palette.well)
            .shadows(palette.inset_shadows()),
    );
    if let Some(position) = thumb_index {
        let thumb = Container::new()
            .style(
                Style::new()
                    .absolute_at(
                        Some(TRACK_PADDING),
                        Some(position.mul_add(OPT_HEIGHT, TRACK_PADDING)),
                        Some(TRACK_PADDING),
                        None,
                    )
                    .height(Length::Px(OPT_HEIGHT))
                    .radius(Length::Px(THUMB_RADIUS))
                    .background(palette.thumb)
                    .shadows(palette.thumb_shadows()),
            )
            .build()
            .child(outline.layer(THUMB_RADIUS))
            .with_key(format!("composer-tuning-{axis:?}-thumb"))
            .exclude_from_hit_testing();
        track = track.child(thumb);
    }
    for (index, option) in options.iter().enumerate() {
        let emit = Rc::clone(dispatch);
        let color = if option.selected {
            palette.ink
        } else {
            palette.ink_dim
        };
        let button = Button::builder()
            .height(OPT_HEIGHT)
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .padding_insets(Insets {
                        top: 0.0,
                        right: 9.0,
                        bottom: 0.0,
                        left: 9.0,
                    })
                    .radius(Length::Px(THUMB_RADIUS))
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::START),
            )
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
        track = track.child(button);
    }
    track
        .child(outline.layer(TRACK_RADIUS))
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
        SpeedLevel::Normal => glyph(AssetId::ARTISAN_GAUGE, 18.0, color),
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
    let col_width = TRACK_INNER_WIDTH / super::rows(count);
    let compact = axis == super::super::picker::Axis::Speed && count > 2;
    let mono = axis == super::super::picker::Axis::Context;
    let outline = editor_ui::carved::face::Outline::of(theme);
    let mut track = Container::row().style(
        Style::new()
            .width(Length::Pct(100.0))
            .padding(Length::Px(TRACK_PADDING))
            .radius(Length::Px(TRACK_RADIUS))
            .background(palette.well)
            .shadows(palette.inset_shadows())
            .align(AlignItems::CENTER),
    );
    if let Some(position) = thumb_index {
        let thumb = Container::new()
            .style(
                Style::new()
                    .absolute_at(
                        Some(position.mul_add(col_width, TRACK_PADDING)),
                        Some(TRACK_PADDING),
                        None,
                        None,
                    )
                    .width(Length::Px(col_width))
                    .height(Length::Px(OPT_HEIGHT))
                    .radius(Length::Px(THUMB_RADIUS))
                    .background(palette.thumb)
                    .shadows(palette.thumb_shadows()),
            )
            .build()
            .child(outline.layer(THUMB_RADIUS))
            .with_key(format!("composer-tuning-{axis:?}-thumb"))
            .exclude_from_hit_testing();
        track = track.child(thumb);
    }
    for (index, option) in options.iter().enumerate() {
        let emit = Rc::clone(actions.dispatch);
        let color = if option.selected {
            palette.ink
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
        let button = Button::builder()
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
        track = track.child(if compact {
            actions.explain(button, anchor, option.label.clone())
        } else {
            button
        });
    }
    track
        .child(outline.layer(TRACK_RADIUS))
        .build()
        .with_key(format!("composer-tuning-{axis:?}"))
        .role(Role::RadioGroup)
        .aria_label(label)
}

fn tuning_control(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    axis: super::super::picker::Axis,
    options: &[super::super::picker::AxisOption],
    thumb_index: Option<f32>,
    actions: &TuningActions<'_>,
) -> Option<(Element, f32)> {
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
    let track_height = if vertical {
        2.0f32.mul_add(TRACK_PADDING, super::rows(options.len()) * OPT_HEIGHT)
    } else {
        2.0f32.mul_add(TRACK_PADDING, OPT_HEIGHT)
    };
    let total_height = CTRL_LABEL_HEIGHT + CTRL_GAP + track_height;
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
    Some((control, total_height))
}

#[expect(
    clippy::too_many_lines,
    reason = "the tuning pane lays out every axis track, its options and thumb in one column"
)]
fn right_pane(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    host: &editor_core::HostData,
    picker: &super::super::picker::PickerState,
    current: Option<&artisan_api::EngineConfig>,
    axis_thumbs: &[(super::super::picker::Axis, f32)],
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
    let mut natural_height = 0.0;
    for axis in TUNING_AXES {
        let options = picker.axis_options(axis, &config, model);
        let thumb = axis_thumbs
            .iter()
            .find(|(existing, _)| *existing == axis)
            .map(|(_, value)| *value)
            .or_else(|| {
                options
                    .iter()
                    .position(|option| option.selected)
                    .map(super::rows)
            });
        if let Some((control, height)) =
            tuning_control(theme, palette, axis, &options, thumb, actions)
        {
            if !controls.is_empty() {
                natural_height += RIGHT_GAP;
            }
            natural_height += height;
            controls.push(control);
        }
    }
    let notes: Vec<Element> = model
        .map(|model| {
            model
                .resolve_config(&config, &picker.customizations)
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
        })
        .unwrap_or_default();
    let needs_scroll = natural_height > RIGHT_INNER_HEIGHT || !notes.is_empty();
    let body = if needs_scroll {
        let stack = Container::column()
            .style(Style::new().row_gap(RIGHT_GAP).width(Length::Pct(100.0)))
            .children(controls)
            .children(notes)
            .build();
        Scroll::new()
            .height(RIGHT_INNER_HEIGHT)
            .style(Style::new().column().width(Length::Pct(100.0)))
            .child(stack)
            .build()
            .with_key("composer-model-tuning-scroll")
    } else if controls.len() >= 3 {
        let mut controls = controls.into_iter();
        let lead = controls
            .next()
            .expect("invariant: at least three tuning controls");
        let packed = Container::column()
            .style(Style::new().width(Length::Pct(100.0)).row_gap(RIGHT_GAP))
            .children(controls)
            .build();
        Container::column()
            .height(RIGHT_INNER_HEIGHT)
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .justify(JustifyContent::SPACE_BETWEEN),
            )
            .child(lead)
            .child(packed)
            .build()
    } else {
        Container::column()
            .height(RIGHT_INNER_HEIGHT)
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .row_gap(RIGHT_GAP)
                    .justify(JustifyContent::START),
            )
            .children(controls)
            .build()
    };
    Some(
        Container::column()
            .width(RIGHT_WIDTH)
            .height(LEFT_HEIGHT)
            .clip(true)
            .style(
                Style::new()
                    .flex_shrink(0.0)
                    .padding(Length::Px(RIGHT_PADDING))
                    .radius(Length::Px(RIGHT_RADIUS))
                    .background(palette.pane)
                    .shadows(palette.pane_shadows()),
            )
            .child(body)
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
    let left = Container::column()
        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
        .child(model_engine_bar(
            theme,
            palette,
            &engines,
            frame.spied,
            frame.engine_pill_x,
            tooltip_target,
            dispatch,
        ))
        .child(model_list_pane(
            theme,
            palette,
            host,
            picker,
            current,
            frame.scroll,
            dispatch,
        ))
        .build();
    let right = right_pane(
        theme,
        palette,
        host,
        picker,
        current,
        &frame.axis_thumbs,
        &TuningActions {
            dispatch,
            target: tooltip_target,
        },
    );
    let width = SHELL_MAX_WIDTH.min((viewport.w - MENU_VIEWPORT_MARGIN).max(SHELL_MIN_WIDTH));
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
            Style::new()
                .width(Length::Pct(100.0))
                .radius(Length::Px(SHELL_RADIUS)),
        )
        .child(shell_backdrop(palette, SHELL_RADIUS))
        .child(content)
        .child(editor_ui::carved::face::Outline::of(theme).layer(SHELL_RADIUS))
        .build();
    Container::column()
        .style(
            Style::new()
                .width(Length::Px(width))
                .radius(Length::Px(SHELL_RADIUS))
                .shadows(palette.overlay_shadows()),
        )
        .child(shell_inner)
        .build()
        .with_key("composer-model-menu")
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
