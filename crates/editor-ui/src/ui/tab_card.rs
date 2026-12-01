use std::rc::Rc;
use std::sync::Arc;

use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, GradientColorSpace, Point, Rect, Size,
    Transform2D,
    vector::{FillRule, LineCap, LineJoin, PathCommand, PathPaint, VectorPath},
};

use super::kit::{Inset, Radius};
use super::theme::{ArtisanTheme, Elevation, Oklch, ShadowLayer};

#[derive(Debug)]
pub struct TabCardStrip {
    pub reveal: f32,
    pub content: aqua_ui::element::Element,
}

#[derive(Debug)]
pub struct TabCard {
    pub id: String,
    pub tab: aqua_ui::element::Element,
    pub body: aqua_ui::element::Element,
    pub strip: Option<TabCardStrip>,
}

impl TabCard {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the tab card's prepaint and paint closures capture this theme copy"
    )]
    pub fn build(
        self,
        theme: ArtisanTheme,
        cache: Rc<std::cell::RefCell<GeometryCache>>,
    ) -> aqua_ui::element::Element {
        use aqua_ui::element::{Canvas, Container, Key};
        use aqua_ui::style::{Axis, Length, Style};
        let reveal = self
            .strip
            .as_ref()
            .map_or(0.0, |strip| strip.reveal.clamp(0.0, 1.0));
        let tab_key = aqua_ui::tree::hash_key(Key::from(format!("{}-tab", self.id)));
        let width = Rc::new(std::cell::Cell::new(None));
        let prepaint_width = Rc::clone(&width);
        let probe = Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .on_prepaint(move |tree, canvas| {
                let Some(shell) = tree.get(canvas).and_then(|node| node.parent) else {
                    return;
                };
                let mut nodes = vec![shell];
                prepaint_width.set(None);
                while let Some(node) = nodes.pop() {
                    let Some(record) = tree.get(node) else {
                        continue;
                    };
                    if record.key == Some(tab_key) {
                        prepaint_width.set(tree.rect(node).map(|rect| rect.w));
                        break;
                    }
                    nodes.extend(record.children.iter().copied());
                }
            })
            .on_paint(move |bounds| {
                let Some(tab_width) = width.get() else {
                    return Vec::new();
                };
                PreparedTabCard::new(&theme, bounds, tab_width, reveal, &mut cache.borrow_mut())
                    .display_items()
            })
            .build()
            .exclude_from_hit_testing();
        let tab = Container::new()
            .height(TAB_CARD_TAB_HEIGHT_PX)
            .style(
                Style::new()
                    .axis(Axis::Row)
                    .align(aqua_ui::AlignItems::CENTER)
                    .padding_insets(aqua_core::Insets::hv(TAB_CARD_PADDING_PX, 0.0)),
            )
            .child(self.tab)
            .build()
            .with_key(format!("{}-tab", self.id));
        let mut row = Container::new()
            .width(Length::Pct(100.0))
            .layout("row")
            .child(tab);
        if let Some(strip) = self.strip {
            let content = Container::new()
                .style(
                    Style::new()
                        .absolute_at(Some(0.0), Some(0.0), None, None)
                        .width(Length::Pct(strip.reveal.clamp(0.0, 1.0) * 100.0))
                        .height(Length::Pct(100.0)),
                )
                .clip(true)
                .child(strip.content)
                .build();
            row = row.child(
                Container::new()
                    .height(TAB_CARD_TAB_HEIGHT_PX)
                    .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                    .child(content)
                    .build(),
            );
        }
        Container::new()
            .width(Length::Pct(100.0))
            .style(
                Style::new()
                    .axis(Axis::Column)
                    .align(aqua_ui::AlignItems::START),
            )
            .child(probe)
            .child(row.build())
            .child(
                Container::new()
                    .width(Length::Pct(100.0))
                    .padding(TAB_CARD_PADDING_PX)
                    .child(self.body)
                    .build()
                    .with_key(format!("{}-body", self.id)),
            )
            .build()
            .with_key(self.id)
    }
}

pub const TAB_CARD_PADDING_PX: f32 = Inset::Edge.px();
pub const TAB_CARD_TAB_HEIGHT_PX: f32 = 36.0;
const TAB_RADIUS: f32 = Radius::Panel.px();
const FILLET_RADIUS: f32 = Inset::Frame.px();
const CARD_RADIUS: f32 = Radius::Panel.px();
const RIM: f32 = 0.09;
const SHEET_TO_SIDEBAR: f32 = 0.47;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeometryKey {
    size: Size,
    tab_width: f32,
    radius: f32,
    reveal: f32,
}

#[derive(Clone, Debug, Default)]
pub struct GeometryCache {
    key: Option<GeometryKey>,
    paths: Rc<Geometry>,
}

impl GeometryCache {
    fn get(&mut self, key: GeometryKey) -> Rc<Geometry> {
        if self.key != Some(key) {
            self.paths = Rc::new(Geometry::new(key));
            self.key = Some(key);
        }
        Rc::clone(&self.paths)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Geometry {
    shell: Vec<PathCommand>,
    edge: Vec<PathCommand>,
}

impl Geometry {
    fn new(key: GeometryKey) -> Self {
        let bounds = Rect::from_origin_size(Point::ZERO, key.size);
        let mut shell = trace_silhouette(bounds, key.tab_width, key.radius);
        if let Some(right) = strip_right(bounds, key.tab_width, key.reveal) {
            shell.extend(trace_strip(bounds, key.tab_width, key.radius, right));
        }
        let edge_bounds = Rect::from_edges(0.5, 0.5, key.size.w - 0.5, key.size.h - 0.5);
        let edge = trace_silhouette(edge_bounds, key.tab_width - 1.0, key.radius - 0.5);
        Self { shell, edge }
    }
}

fn arc(radius: f32, sweep: bool, x: f32, y: f32) -> PathCommand {
    PathCommand::Arc {
        radii: Point::new(radius, radius),
        rotation_radians: 0.0,
        large: false,
        sweep,
        to: Point::new(x, y),
    }
}
fn mov(x: f32, y: f32) -> PathCommand {
    PathCommand::Move(Point::new(x, y))
}
fn line(x: f32, y: f32) -> PathCommand {
    PathCommand::Line(Point::new(x, y))
}

fn trace_silhouette(bounds: Rect, tab_width: f32, radius: f32) -> Vec<PathCommand> {
    let (x0, y0, x1, y1) = (bounds.x, bounds.y, bounds.right(), bounds.bottom());
    let tab_x1 = x0 + tab_width;
    let body_y0 = y0 + TAB_CARD_TAB_HEIGHT_PX;
    vec![
        mov(x0, y0 + TAB_RADIUS),
        arc(TAB_RADIUS, true, x0 + TAB_RADIUS, y0),
        line(tab_x1 - TAB_RADIUS, y0),
        arc(TAB_RADIUS, true, tab_x1, y0 + TAB_RADIUS),
        line(tab_x1, body_y0 - FILLET_RADIUS),
        arc(FILLET_RADIUS, false, tab_x1 + FILLET_RADIUS, body_y0),
        line(x1 - radius, body_y0),
        arc(radius, true, x1, body_y0 + radius),
        line(x1, y1 - radius),
        arc(radius, true, x1 - radius, y1),
        line(x0 + radius, y1),
        arc(radius, true, x0, y1 - radius),
        PathCommand::Close,
    ]
}

fn strip_right(bounds: Rect, tab_width: f32, reveal: f32) -> Option<f32> {
    let start = bounds.x + tab_width + TAB_RADIUS;
    let end = bounds.right();
    (reveal > 0.0 && end > start).then(|| (end - start).mul_add(reveal.min(1.0), start))
}

#[derive(Clone, Copy)]
enum StripBottom {
    Rounded(f32),
    Down(f32),
}
#[derive(Clone, Copy)]
struct StripEnd {
    top: f32,
    bottom: StripBottom,
}

fn strip_end(bounds: Rect, tab_width: f32, radius: f32, right: f32) -> StripEnd {
    let tab_x1 = bounds.x + tab_width;
    let corner_x = bounds.right() - radius;
    let top = TAB_RADIUS.min((right - tab_x1) / 2.0);
    let bottom = if right > corner_x {
        let dx = (right - corner_x).min(radius);
        StripBottom::Down(radius - dx.mul_add(-dx, radius * radius).max(0.0).sqrt())
    } else {
        StripBottom::Rounded(top.min(corner_x - right))
    };
    StripEnd { top, bottom }
}

fn trace_strip(bounds: Rect, tab_width: f32, radius: f32, right: f32) -> Vec<PathCommand> {
    let y0 = bounds.y;
    let body_y0 = y0 + TAB_CARD_TAB_HEIGHT_PX;
    let tab_x1 = bounds.x + tab_width;
    let corner_x = bounds.right() - radius;
    let end = strip_end(bounds, tab_width, radius, right);
    let mut path = vec![
        mov(tab_x1 - TAB_RADIUS, y0),
        line(right - end.top, y0),
        arc(end.top, true, right, y0 + end.top),
    ];
    match end.bottom {
        StripBottom::Rounded(bottom) => {
            path.push(line(right, body_y0 - bottom));
            if bottom > 0.0 {
                path.push(arc(bottom, true, right - bottom, body_y0));
            }
        }
        StripBottom::Down(drop) => {
            path.push(line(right, body_y0 + drop));
            path.push(arc(radius, false, corner_x, body_y0));
        }
    }
    path.extend([
        line(tab_x1 + FILLET_RADIUS, body_y0),
        arc(FILLET_RADIUS, true, tab_x1, body_y0 - FILLET_RADIUS),
        line(tab_x1, y0 + TAB_RADIUS),
        arc(TAB_RADIUS, false, tab_x1 - TAB_RADIUS, y0),
        PathCommand::Close,
    ]);
    path
}

#[derive(Clone, Debug)]
pub struct ShadowPass {
    bounds: Rect,
    corners: CornerRadii,
    layer: ShadowLayer,
    clip: Rect,
}
#[derive(Clone, Debug)]
pub struct PathPass {
    transformed_window_logical_bounds: Rect,
    path: Arc<VectorPath>,
}
#[derive(Clone, Debug)]
pub struct PreparedTabCard {
    shadows: Vec<ShadowPass>,
    backdrop: aqua_core::DisplayItem,
    paths: Vec<PathPass>,
}

fn outside(rect: Rect, reach: Rect) -> [Rect; 4] {
    [
        Rect::from_edges(reach.x, reach.y, reach.right(), rect.y),
        Rect::from_edges(reach.x, rect.bottom(), reach.right(), reach.bottom()),
        Rect::from_edges(reach.x, rect.y, rect.x, rect.bottom()),
        Rect::from_edges(rect.right(), rect.y, reach.right(), rect.bottom()),
    ]
}

fn card_fills(theme: &ArtisanTheme) -> Vec<BackgroundPaint> {
    let glass =
        crate::ui::kit::surface::glass::fills(theme, crate::ui::kit::surface::glass::Shade::Clear);
    let settle = theme.colors.mode.is_dark().then(|| {
        BackgroundPaint::Solid(
            Oklch::new(0.0, 0.0, 0.0)
                .with_alpha(SHEET_TO_SIDEBAR)
                .to_reference_paint(),
        )
    });
    settle
        .into_iter()
        .chain(glass.into_iter().take(2))
        .collect()
}

fn background(from: Oklch, to: Oklch, angle: f32, end: f32) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: from.to_reference_paint(),
            },
            BackgroundStop {
                percentage: end,
                color: to.to_reference_paint(),
            },
        ],
    }
}

impl PreparedTabCard {
    fn display_items(&self) -> Vec<aqua_core::DisplayItem> {
        use aqua_core::DisplayItem;
        let mut items = Vec::new();
        for shadow in &self.shadows {
            items.push(DisplayItem::PushContentMask {
                bounds: shadow.clip,
            });
            items.push(DisplayItem::HslaShadow {
                bounds: shadow.bounds,
                corners: shadow.corners,
                layer: shadow.layer.into(),
            });
            items.push(DisplayItem::PopClip);
        }
        items.push(self.backdrop.clone());
        for path in &self.paths {
            items.push(DisplayItem::VectorPath {
                transformed_window_logical_bounds: path.transformed_window_logical_bounds,
                path: Arc::clone(&path.path),
            });
        }
        items
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one tab card constructor wiring its strip and geometry"
    )]
    fn new(
        theme: &ArtisanTheme,
        bounds: Rect,
        tab_width: f32,
        reveal: f32,
        cache: &mut GeometryCache,
    ) -> Self {
        let radius = CARD_RADIUS;
        let reveal = reveal.clamp(0.0, 1.0);
        let geometry = cache.get(GeometryKey {
            size: bounds.size(),
            tab_width,
            radius,
            reveal,
        });
        let local = Rect::from_origin_size(Point::ZERO, bounds.size());
        let strip = strip_right(local, tab_width, reveal);
        let mut shadows = Vec::new();
        let mut paths = Vec::new();
        if tab_width <= 0.0 {
            let backdrop = aqua_core::DisplayItem::BackdropBlurRounded {
                bounds: Rect::from_edges(
                    bounds.x,
                    bounds.y + TAB_CARD_TAB_HEIGHT_PX,
                    bounds.right(),
                    bounds.bottom(),
                ),
                corners: CornerRadii {
                    top_left: 0.0,
                    top_right: if reveal < 1.0 { radius } else { 0.0 },
                    bottom_right: radius,
                    bottom_left: radius,
                },
                radius: crate::ui::kit::surface::glass::BLUR,
            };
            return Self {
                shadows,
                backdrop,
                paths,
            };
        }
        let body_y = bounds.y + TAB_CARD_TAB_HEIGHT_PX;
        let (right, top_right, bottom_right, bottom) =
            strip.map_or((bounds.x + tab_width, TAB_RADIUS, 0.0, body_y), |right| {
                let end = strip_end(local, tab_width, radius, right);
                match end.bottom {
                    StripBottom::Rounded(corner) => (bounds.x + right, end.top, corner, body_y),
                    StripBottom::Down(drop) => (bounds.x + right, end.top, 0.0, body_y + drop),
                }
            });
        let body = Rect::from_edges(bounds.x, body_y, bounds.right(), bounds.bottom());
        let body_corners = CornerRadii {
            top_left: 0.0,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        };
        let tab_corners = CornerRadii {
            top_left: TAB_RADIUS,
            top_right,
            bottom_right,
            bottom_left: 0.0,
        };
        let reach = bounds.inflate(128.0);
        for layer in theme.elevation.drops(Elevation::Floating) {
            let tab = Rect::from_edges(
                bounds.x,
                bounds.y,
                right,
                (-layer.spread_radius).max(0.0).mul_add(2.0, bottom),
            );
            for clip in outside(body, reach) {
                shadows.push(ShadowPass {
                    bounds: tab,
                    corners: tab_corners,
                    layer: *layer,
                    clip,
                });
            }
            for clip in outside(tab, reach) {
                shadows.push(ShadowPass {
                    bounds: body,
                    corners: body_corners,
                    layer: *layer,
                    clip,
                });
            }
        }
        let backdrop = aqua_core::DisplayItem::BackdropBlurPath {
            transformed_window_logical_bounds: bounds,
            path: Arc::new(VectorPath {
                commands_local: geometry.shell.clone(),
                origin_window_logical: bounds.origin(),
                element_transform: Transform2D::IDENTITY,
                style: PathPaint::Fill {
                    rule: FillRule::NonZero,
                },
                background: BackgroundPaint::Solid(Oklch::new(1.0, 0.0, 0.0).to_reference_paint()),
            }),
            radius: crate::ui::kit::surface::glass::BLUR,
        };
        let fills = card_fills(theme);
        let mut push = |commands: &[PathCommand],
                        background: BackgroundPaint,
                        stroke: bool,
                        local_bounds: Rect| {
            let style = if stroke {
                PathPaint::Stroke {
                    width: 1.0,
                    cap: LineCap::Butt,
                    join: LineJoin::Miter,
                    dash: Vec::new(),
                    dash_offset: 0.0,
                }
            } else {
                PathPaint::Fill {
                    rule: FillRule::NonZero,
                }
            };
            paths.push(PathPass {
                transformed_window_logical_bounds: local_bounds.translate(bounds.x, bounds.y),
                path: Arc::new(VectorPath {
                    commands_local: commands.to_vec(),
                    origin_window_logical: bounds.origin(),
                    element_transform: Transform2D::IDENTITY,
                    style,
                    background,
                }),
            });
        };
        for fill in fills {
            push(&geometry.shell, fill, false, local);
        }
        let height = bounds.h.max(1.0);
        let reach = |span: f32| (span / height).clamp(0.0, 1.0);
        let [(_, light), (_, shade)] = crate::ui::kit::surface::glass::rims(
            theme,
            crate::ui::kit::surface::glass::Shade::Clear,
        );
        push(
            &geometry.edge,
            BackgroundPaint::Solid(light.with_alpha(RIM).to_reference_paint()),
            true,
            local,
        );
        push(
            &geometry.edge,
            background(shade, shade.with_alpha(0.0), 0.0, reach(radius)),
            true,
            local,
        );
        Self {
            shadows,
            backdrop,
            paths,
        }
    }
}
