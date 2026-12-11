pub mod motion;
pub mod outline;

use crate::ui::chrome::card::{Edge, rest_shadows};
use crate::ui::kit::Radius;
use crate::ui::theme::{ArtisanTheme, ThemeMode};
use aqua::Style;
use aqua_core::shape::{ShapeProgram, ShapeTransition};
use aqua_core::vector::{FillRule, PathPaint, VectorPath};
use aqua_core::{DisplayItem, GradientColorSpace, Hsla, Rect, Transform2D};
use aqua_ui::element::Element;
use palette::FromColor;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub(crate) struct Seam {
    pub(crate) motion: Rc<RefCell<motion::Motion>>,
    pub(crate) clock: crate::core::Clock,
}

pub(crate) const ACTIVE: &str = "artisan-active-thread-tab";
pub(crate) const SHEET: &str = "artisan-thread-sheet";

#[expect(
    clippy::too_many_lines,
    reason = "one canvas whose prepaint measures, targets and paints the seam in a single pass"
)]
pub(crate) fn surface(theme: &ArtisanTheme, seam: Seam, reduced: bool) -> Element {
    let Seam { motion, clock } = seam;
    let theme = *theme;
    let geometry = Rc::new(Cell::new(None));
    let measured = Rc::clone(&geometry);
    let targeting = Rc::clone(&motion);
    aqua::ui::Canvas::new()
        .styles([Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))])
        .on_prepaint(move |tree, canvas| {
            measured.set(None);
            let Some(parent) = tree.get(canvas).and_then(|node| node.parent) else {
                return;
            };
            let mut nodes = vec![parent];
            let mut sheet = None;
            let mut tab = None;
            while let Some(id) = nodes.pop() {
                let Some(node) = tree.get(id) else {
                    continue;
                };
                match node.debug_selector.as_deref() {
                    Some(SHEET) => {
                        sheet = tree.rect(id);
                        continue;
                    }
                    Some(ACTIVE) => {
                        tab = node.key.zip(tree.rect(id).zip(tree.visual_transform(id)));
                    }
                    _ => {}
                }
                nodes.extend(node.children.iter().copied());
            }
            let Some(sheet) = sheet else {
                return;
            };
            let Some(bounds) = tree.rect(canvas) else {
                return;
            };
            let local = sheet.translate(-bounds.x, -bounds.y);
            let tab = tab.map(|(key, (rect, placed))| {
                let band = Rect::from_edges(
                    0.0,
                    (rect.h - crate::frame::strip::height(&theme)) * 0.5,
                    rect.w,
                    rect.h,
                )
                .transform(placed);
                (
                    key,
                    Rect::from_edges(band.x, band.y, band.right(), sheet.y)
                        .translate(-bounds.x, -bounds.y),
                )
            });
            targeting.borrow_mut().target(local, tab, clock.now(), true);
            measured.set(Some(sheet));
        })
        .on_paint(move |bounds| {
            let Some(sheet) = geometry.get() else {
                return Vec::new();
            };
            let local = sheet.translate(-bounds.x, -bounds.y);
            let target = motion
                .borrow()
                .destination()
                .unwrap_or_else(|| Rect::from_edges(local.x, local.y, local.x, local.y));
            let edge = Edge::of(theme.colors.background, theme.colors.text);
            let colors = [
                edge.rim_top,
                edge.rim_bottom,
                edge.highlight_top,
                edge.highlight_bottom,
                theme.colors.background,
            ];
            let mut parameters = vec![local.x, local.y, local.w, local.h];
            for color in colors {
                let color = color.to_reference_paint();
                parameters.extend([color.h, color.s, color.l, color.a]);
            }
            parameters.push(f32::from(u8::from(theme.colors.mode.is_dark())));
            vec![DisplayItem::Shape {
                bounds,
                damage: Rect::from_edges(
                    sheet.x - 24.0,
                    bounds.y - 24.0,
                    sheet.right() + 24.0,
                    sheet.y + Radius::Shell.px() + 24.0,
                ),
                program: Arc::new(ShapeProgram {
                    name: "artisan.thread-seam".into(),
                    parameters: parameters.into(),
                    paint: paint_shape,
                }),
                target,
                transition: ShapeTransition {
                    duration: std::time::Duration::from_millis(match (reduced, target.h > 0.001) {
                        (true, _) => 0,
                        (false, true) => 250,
                        (false, false) => 150,
                    }),
                    easing: [0.22, 1.0, 0.36, 1.0],
                    vertical_reveal: true,
                },
            }]
        })
        .build()
        .with_key("artisan-thread-outline")
        .exclude_from_hit_testing()
}

const DARK: usize = 24;

#[expect(
    clippy::disallowed_types,
    reason = "the seam sheet is a path-traced silhouette painted layer by layer; no kit surface can draw it"
)]
#[expect(
    clippy::too_many_lines,
    reason = "one shader parameter block laid out field by field in shader order"
)]
fn paint_shape(bounds: Rect, target: Rect, parameters: &[f32]) -> Vec<DisplayItem> {
    let local = Rect {
        x: parameters[0],
        y: parameters[1],
        w: parameters[2],
        h: parameters[3],
    };
    let sheet = local.translate(bounds.x, bounds.y);
    let tab = (target.h > 0.001).then_some(target);
    let colors: [Hsla; 5] = std::array::from_fn(|i| {
        let offset = 4 + i * 4;
        Hsla {
            h: parameters[offset],
            s: parameters[offset + 1],
            l: parameters[offset + 2],
            a: parameters[offset + 3],
        }
    });
    let gradient = |start, end| aqua::style::BackgroundPaint::LinearGradient {
        angle: 180.0,
        color_space: GradientColorSpace::Srgb,
        stops: [
            aqua::style::BackgroundStop {
                percentage: 0.0,
                color: start,
            },
            aqua::style::BackgroundStop {
                percentage: 1.0,
                color: end,
            },
        ],
    };
    let layers = [
        gradient(colors[0], colors[1]),
        gradient(colors[2], colors[3]),
        aqua::style::BackgroundPaint::Solid(colors[4]),
    ];
    let mode = if parameters[DARK] > 0.5 {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let mut items = rest_shadows(ArtisanTheme::for_mode(mode))
        .into_iter()
        .map(|layer| DisplayItem::Shadow {
            bounds: sheet,
            corners: aqua_core::CornerRadii::uniform(Radius::Shell.px()),
            layer,
        })
        .collect::<Vec<_>>();
    for (inset, background) in (0_u8..).zip(layers) {
        let inset = f32::from(inset);
        let (commands, body) = outline::split(local, tab, inset);
        let gradient_top = tab
            .filter(|tab| {
                tab.right() > local.x + inset
                    && tab.x < local.right() - inset
                    && tab.y + inset < local.y + inset
            })
            .map_or(local.y + inset, |tab| tab.y + inset);
        let gradient_bottom = local.bottom() - inset;
        if body.w > 0.0 && body.h > 0.0 {
            let radius = (Radius::Shell.px() - inset)
                .max(0.0)
                .min(body.w * 0.5)
                .min(inset.mul_add(-2.0, local.h).max(0.0) * 0.5);
            items.push(DisplayItem::BackgroundPaint {
                bounds: body.translate(bounds.x, bounds.y),
                corners: aqua_core::CornerRadii {
                    top_left: 0.0,
                    top_right: 0.0,
                    bottom_left: radius,
                    bottom_right: radius,
                },
                background: gradient_slice(
                    background,
                    gradient_top,
                    gradient_bottom,
                    body.y,
                    body.bottom(),
                ),
            });
        }
        let path_bottom = if body.h > 0.0 {
            body.y + 1.0
        } else {
            gradient_bottom
        };
        items.push(DisplayItem::VectorPath {
            transformed_window_logical_bounds: bounds,
            path: Arc::new(VectorPath {
                commands_local: commands,
                origin_window_logical: bounds.origin(),
                element_transform: Transform2D::IDENTITY,
                style: PathPaint::Fill {
                    rule: FillRule::NonZero,
                },
                background: gradient_slice(
                    background,
                    gradient_top,
                    gradient_bottom,
                    gradient_top,
                    path_bottom,
                ),
            }),
        });
    }
    items
}

#[expect(
    clippy::disallowed_types,
    reason = "slices the seam sheet's painted gradient layers to each path segment"
)]
fn gradient_slice(
    background: aqua::style::BackgroundPaint,
    from: f32,
    to: f32,
    top: f32,
    bottom: f32,
) -> aqua::style::BackgroundPaint {
    match background {
        aqua::style::BackgroundPaint::LinearGradient {
            angle,
            color_space,
            stops,
        } => {
            let start = stops[0].color.to_srgba();
            let end = stops[1].color.to_srgba();
            let sample = |y: f32| {
                let fraction = ((y - from) / (to - from).max(f32::EPSILON)).clamp(0.0, 1.0);
                let rgba: [f32; 4] =
                    std::array::from_fn(|i| (end[i] - start[i]).mul_add(fraction, start[i]));
                let color = palette::Hsla::from_color(palette::Srgba::new(
                    rgba[0], rgba[1], rgba[2], rgba[3],
                ));
                Hsla {
                    h: color.hue.into_positive_degrees() / 360.0,
                    s: color.saturation,
                    l: color.lightness,
                    a: color.alpha,
                }
            };
            aqua::style::BackgroundPaint::LinearGradient {
                angle,
                color_space,
                stops: [
                    aqua::style::BackgroundStop {
                        percentage: 0.0,
                        color: sample(top),
                    },
                    aqua::style::BackgroundStop {
                        percentage: 1.0,
                        color: sample(bottom),
                    },
                ],
            }
        }
        solid @ aqua::style::BackgroundPaint::Solid(_) => solid,
    }
}
