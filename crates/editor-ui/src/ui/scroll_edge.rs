use super::motion::MotionDuration;
use super::theme::{ArtisanTheme, Oklch, Opacity, ThemeMode};
use aqua_core::NodeId;
use aqua_ui::element::{Container, Element, Key};
use aqua_ui::style::{LayoutStyle, Length, Style};
use std::cell::Cell;
use std::rc::Rc;
use web_time::Instant;

const SCROLL_EDGE_HEIGHT: f32 = 24.0;
const CONTOURED_EDGE_HEIGHT: f32 = 44.0;
const INSET_SHADOW_BLUR: f32 = 18.0;
const INSET_SHADOW_REACH: f32 = 26.0;
const SCROLL_EDGE_RAMP: f32 = 16.0;
const SETTLED: f32 = 0.01;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Edge {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EdgePaint {
    Gradient,
    ContouredTop,
    InsetShadow,
}

#[must_use]
pub fn inset_shadow_color(theme: &ArtisanTheme) -> Oklch {
    match theme.colors.mode {
        ThemeMode::Light => theme.colors.white.at(Opacity::ScrollEdgeTint),
        ThemeMode::Dark => theme.colors.black.at(Opacity::ScrollEdgeShade),
    }
}

#[must_use]
fn target(hidden: f32) -> f32 {
    (hidden / SCROLL_EDGE_RAMP).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeFade {
    shown: f32,
    at: Option<Instant>,
}

impl EdgeFade {
    #[must_use]
    pub const fn shown(self) -> f32 {
        self.shown
    }

    #[must_use]
    pub fn step(self, target: f32, reduced: bool, now: Instant) -> (Self, bool) {
        let shown = match self.at {
            _ if reduced => target,
            None => self.shown,
            Some(at) => {
                let tau = MotionDuration::Fast.as_duration().as_secs_f32() / 4.0;
                let t = 1.0 - (-now.saturating_duration_since(at).as_secs_f32() / tau).exp();
                (target - self.shown).mul_add(t, self.shown)
            }
        };
        let settled = (target - shown).abs() < SETTLED;
        let shown = if settled { target } else { shown };
        (
            Self {
                shown,
                at: (!settled).then_some(now),
            },
            !settled,
        )
    }
}

#[derive(Clone, Copy, Default)]
enum Entrance {
    #[default]
    Idle,
    Pending,
    Restored,
    Running(Instant),
}

#[derive(Clone, Default)]
pub struct ScrollEdges {
    fades: Rc<[Cell<EdgeFade>; 2]>,
    entrance: Rc<[Cell<Entrance>; 2]>,
}

impl std::fmt::Debug for ScrollEdges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollEdges").finish_non_exhaustive()
    }
}

impl PartialEq for ScrollEdges {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ScrollEdges {}

fn slot(edge: Edge) -> usize {
    match edge {
        Edge::Top => 0,
        Edge::Bottom => 1,
    }
}

fn gradient(edge: Edge, color: Oklch) -> Style {
    let clear = color.fade(0.0);
    let (top, bottom) = match edge {
        Edge::Top => (color, clear),
        Edge::Bottom => (clear, color),
    };
    Style::new().background_paint(aqua::style::BackgroundPaint::LinearGradient {
        angle: 180.0,
        color_space: aqua::style::GradientColorSpace::Oklab,
        stops: [
            aqua::style::BackgroundStop {
                percentage: 0.0,
                color: top.to_reference_paint(),
            },
            aqua::style::BackgroundStop {
                percentage: 1.0,
                color: bottom.to_reference_paint(),
            },
        ],
    })
}

#[must_use]
pub fn bottom_backdrop(color: Oklch, bottom: f32, fade: f32) -> Element {
    Container::new()
        .fill(color.to_paint())
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(bottom)))
        .child(
            gradient_band(Edge::Bottom, color, fade).style(Style::new().absolute_at(
                Some(0.0),
                Some(-fade),
                Some(0.0),
                None,
            )),
        )
        .build()
        .exclude_from_hit_testing()
}

#[must_use]
pub fn gradient_band(edge: Edge, color: Oklch, height: f32) -> Element {
    let (top, bottom) = match edge {
        Edge::Top => (Some(0.0), None),
        Edge::Bottom => (None, Some(0.0)),
    };
    Container::new()
        .width(Length::Pct(100.0))
        .height(height)
        .style(
            gradient(edge, color)
                .absolute_at(Some(0.0), top, Some(0.0), bottom)
                .flex_shrink(0.0),
        )
        .build()
        .exclude_from_hit_testing()
}

fn inset_shadow(edge: Edge, color: Oklch, shown: f32) -> Style {
    let dy = match edge {
        Edge::Top => INSET_SHADOW_REACH,
        Edge::Bottom => -INSET_SHADOW_REACH,
    };
    Style::new().hsla_shadows(vec![aqua_ui::style::HslaShadowLayer {
        dx: 0.0,
        dy,
        blur: INSET_SHADOW_BLUR,
        spread: -INSET_SHADOW_BLUR,
        inset: true,
        color: color.fade(shown).to_reference_paint(),
    }])
}

fn edge_style(paint: EdgePaint, edge: Edge, color: Oklch, shown: f32) -> Style {
    match paint {
        EdgePaint::ContouredTop if edge == Edge::Top => Style::new().opacity(shown),
        EdgePaint::Gradient | EdgePaint::ContouredTop => gradient(edge, color.fade(shown)),
        EdgePaint::InsetShadow => inset_shadow(edge, color, shown),
    }
}

impl ScrollEdges {
    fn fade(&self, edge: Edge) -> EdgeFade {
        self.fades[slot(edge)].get()
    }

    pub fn reset(&self) {
        self.entrance
            .iter()
            .for_each(|entrance| entrance.set(Entrance::Idle));
        self.fades
            .iter()
            .for_each(|fade| fade.set(EdgeFade::default()));
    }

    pub fn restore(&self, hidden: Hidden) {
        self.reset();
        for (edge, hidden) in [(Edge::Top, hidden.above), (Edge::Bottom, hidden.below)] {
            self.fades[slot(edge)].set(EdgeFade {
                shown: target(hidden),
                at: None,
            });
        }
    }

    pub fn reveal(&self) {
        self.reset();
        self.entrance
            .iter()
            .for_each(|entrance| entrance.set(Entrance::Pending));
    }

    fn advance_fade(
        &self,
        edge: Edge,
        target: f32,
        reduced: bool,
        now: Instant,
    ) -> (EdgeFade, bool) {
        let entrance = &self.entrance[slot(edge)];
        let started = match entrance.get() {
            Entrance::Idle => return self.fade(edge).step(target, reduced, now),
            Entrance::Restored => {
                entrance.set(Entrance::Idle);
                return self.fade(edge).step(target, true, now);
            }
            Entrance::Pending => {
                entrance.set(Entrance::Running(now));
                now
            }
            Entrance::Running(started) => started,
        };
        let progress = if reduced {
            1.0
        } else {
            (now.saturating_duration_since(started).as_secs_f32()
                / MotionDuration::Fast.as_duration().as_secs_f32())
            .clamp(0.0, 1.0)
        };
        let moving = progress < 1.0;
        if !moving {
            entrance.set(Entrance::Idle);
        }
        (
            EdgeFade {
                shown: target
                    * super::motion::MotionCurve::EaseInOut.sample_f32(f64::from(progress)),
                at: moving.then_some(now),
            },
            moving,
        )
    }

    pub fn contoured_top(&self, key: impl Into<Key>, lift: f32, contour: Element) -> Element {
        Container::new()
            .height(CONTOURED_EDGE_HEIGHT + lift)
            .opacity(self.fade(Edge::Top).shown())
            .clip(true)
            .child(contour)
            .build()
            .with_key(key)
            .exclude_from_hit_testing()
    }

    pub fn band(&self, key: impl Into<Key>, edge: Edge, color: Oklch) -> Element {
        gradient_band(
            edge,
            color.fade(self.fade(edge).shown()),
            SCROLL_EDGE_HEIGHT,
        )
        .with_key(key)
    }

    pub fn inset_band(
        &self,
        key: impl Into<Key>,
        edge: Edge,
        color: Oklch,
        radius: f32,
    ) -> Element {
        Container::new()
            .radius(radius)
            .style(
                inset_shadow(edge, color, self.fade(edge).shown()).absolute_at(
                    Some(0.0),
                    Some(0.0),
                    Some(0.0),
                    Some(0.0),
                ),
            )
            .build()
            .with_key(key)
            .exclude_from_hit_testing()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "advancing an edge reads its band, paint kind, colour, hidden amount, motion and clock"
    )]
    pub fn advance(
        &self,
        ui: &mut aqua::UiApp,
        edge: Edge,
        paint_kind: EdgePaint,
        band: NodeId,
        color: Oklch,
        hidden: f32,
        reduced: bool,
        now: Instant,
    ) -> bool {
        let (fade, moving) = self.advance_fade(edge, target(hidden), reduced, now);
        let previous = self.fade(edge);
        self.fades[slot(edge)].set(fade);
        if previous.shown().to_bits() != fade.shown().to_bits()
            && let Some(mut paint) = ui.tree().paint(band)
        {
            edge_style(paint_kind, edge, color, fade.shown())
                .apply_to(&mut LayoutStyle::default(), &mut paint);
            ui.tree_mut().set_paint(band, paint);
        }
        moving
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hidden {
    pub above: f32,
    pub below: f32,
}

#[must_use]
fn hidden_in(ui: &aqua::UiApp, scroller: NodeId) -> Option<Hidden> {
    let offset = ui.tree().scroll_offset(scroller)?;
    let viewport = ui.tree().rect(scroller)?;
    let content = ui.tree().content_size(scroller)?;
    let max = (content.h - viewport.h).max(0.0);
    Some(Hidden {
        above: offset.y.max(0.0),
        below: (max - offset.y).max(0.0),
    })
}

pub fn reveal_focus(ui: &mut aqua::UiApp, focused: NodeId) -> bool {
    let tree = ui.tree_mut();
    let mut moved = tree.scroll_into_view(focused);
    let mut current = focused;
    while let Some(parent) = tree.get(current).and_then(|node| node.parent) {
        if let Some(offset) = tree.scroll_offset(parent)
            && let Some(view) = tree.visual_rect(parent)
            && let Some(item) = tree.visual_rect(focused)
            && view.h > item.h
        {
            let gap = SCROLL_EDGE_HEIGHT.min((view.h - item.h) * 0.5);
            let upper = view.y + gap;
            let lower = (view.bottom() - gap - item.h).max(upper);
            let shift = item.y - item.y.clamp(upper, lower);
            if shift != 0.0 {
                moved |= tree.scroll_to(parent, aqua_core::Point::new(offset.x, offset.y + shift));
            }
        }
        current = parent;
    }
    moved
}

#[must_use]
pub fn keyed(ui: &aqua::UiApp, key: &str) -> Option<NodeId> {
    let key = aqua_ui::tree::hash_key(Key::from(key));
    ui.tree().sole_node_with_key(key)
}

#[derive(Debug, Clone)]
pub struct InsetBands {
    pub scroll: &'static str,
    pub top: &'static str,
    pub bottom: &'static str,
    pub color: Oklch,
    pub edges: ScrollEdges,
}

impl InsetBands {
    pub fn advance(&self, ui: &mut aqua::UiApp, reduced: bool, now: Instant) -> bool {
        EdgeSurface {
            edges: &self.edges,
            scroller: self.scroll,
            top: self.top,
            bottom: self.bottom,
            top_color: self.color,
            bottom_color: self.color,
            paint: EdgePaint::InsetShadow,
        }
        .advance(ui, reduced, now)
    }

    #[must_use]
    pub fn bands(&self, radius: f32) -> [Element; 2] {
        [
            self.edges
                .inset_band(self.top, Edge::Top, self.color, radius),
            self.edges
                .inset_band(self.bottom, Edge::Bottom, self.color, radius),
        ]
    }
}

#[derive(Debug)]
pub struct InsetSection<'a> {
    pub edges: &'a ScrollEdges,
    pub scroller: &'a str,
    pub top: &'a str,
    pub bottom: &'a str,
    pub color: Oklch,
    pub viewport_height: f32,
    pub offset: aqua_core::Point,
    pub surface: super::kit::Surface,
    pub row_top: f32,
    pub row_inset: f32,
}

impl InsetSection<'_> {
    #[must_use]
    pub fn build(self, rows: Container, header: Element) -> Element {
        let radius = self.surface.radius_px();
        let pad = self.surface.padding_px();
        let rows = rows
            .style(Style::new().padding_insets(aqua_core::Insets {
                top: self.row_top,
                left: self.row_inset,
                right: self.row_inset,
                bottom: pad,
            }))
            .build();
        Container::new()
            .clip(true)
            .style(
                Style::new()
                    .radius(Length::Px(radius))
                    .margin_insets(aqua_core::Insets::uniform(-pad)),
            )
            .child(
                aqua_ui::element::Scroll::new()
                    .offset(self.offset)
                    .width(Length::Pct(100.0))
                    .height(self.viewport_height)
                    .style(Style::new().column())
                    .child(rows)
                    .build()
                    .with_key(self.scroller),
            )
            .child(
                self.edges
                    .inset_band(self.top, Edge::Top, self.color, radius),
            )
            .child(
                self.edges
                    .inset_band(self.bottom, Edge::Bottom, self.color, radius),
            )
            .child(header.style(Style::new().absolute_at(Some(pad), Some(pad), Some(pad), None)))
            .build()
    }
}

#[derive(Debug)]
pub struct EdgeSurface<'a> {
    pub edges: &'a ScrollEdges,
    pub scroller: &'a str,
    pub top: &'a str,
    pub bottom: &'a str,
    pub top_color: Oklch,
    pub bottom_color: Oklch,
    pub paint: EdgePaint,
}

impl EdgeSurface<'_> {
    pub fn advance(&self, ui: &mut aqua::UiApp, reduced: bool, now: Instant) -> bool {
        let scroller = keyed(ui, self.scroller).or_else(|| ui.find_debug_selector(self.scroller));
        let Some(hidden) = scroller.and_then(|node| hidden_in(ui, node)) else {
            return false;
        };
        if hidden.above > 0.0 {
            for entrance in self.edges.entrance.iter() {
                if matches!(entrance.get(), Entrance::Pending) {
                    entrance.set(Entrance::Restored);
                }
            }
        }
        let top = keyed(ui, self.top);
        let bottom = keyed(ui, self.bottom);
        let upper = top.is_some_and(|band| {
            self.edges.advance(
                ui,
                Edge::Top,
                self.paint,
                band,
                self.top_color,
                hidden.above,
                reduced,
                now,
            )
        });
        let lower = bottom.is_some_and(|band| {
            self.edges.advance(
                ui,
                Edge::Bottom,
                self.paint,
                band,
                self.bottom_color,
                hidden.below,
                reduced,
                now,
            )
        });
        upper || lower
    }
}
