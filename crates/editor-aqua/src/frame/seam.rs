pub mod motion;
pub mod outline;

use crate::ui::carved::face::Outline;
use crate::ui::chrome::card::rest_shadows;
use crate::ui::kit::Radius;
use crate::ui::theme::{ArtisanTheme, Contrast, ThemeMode};
use aqua::Style;
use aqua_core::shape::{ShapeProgram, ShapeTransition};
use aqua_core::vector::{FillRule, PathPaint, VectorPath};
use aqua_core::{BackgroundPaint, DisplayItem, Hsla, Rect, Transform2D};
use aqua_ui::element::Element;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub(crate) struct Seam {
    pub(crate) motion: Rc<RefCell<motion::Motion>>,
    pub(crate) clock: crate::core::Clock,
}

pub(crate) const ACTIVE: &str = "artisan-active-thread-tab";
pub(crate) const SHEET: &str = "artisan-thread-sheet";

pub(crate) fn surface(theme: &ArtisanTheme, seam: Seam, reduced: bool) -> Element {
    let Seam { motion, clock } = seam;
    let theme = *theme;
    let geometry = Rc::new(Cell::new(None));
    let measured = Rc::clone(&geometry);
    let targeting = Rc::clone(&motion);
    let key = drawer_key();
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
                    Some(ACTIVE) => tab = node.key.zip(tree.rect(id)),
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
            let tab = tab.map(|(key, rect)| {
                (
                    key,
                    Rect::from_edges(
                        rect.x,
                        (rect.h - crate::frame::strip::height(&theme)).mul_add(0.5, rect.y),
                        rect.right(),
                        sheet.y,
                    )
                    .translate(-bounds.x, -bounds.y),
                )
            });
            targeting.borrow_mut().target(local, tab, clock.now(), true);
            let reveal = tab
                .filter(|(_, tab)| tab.w > 0.0)
                .and_then(|(_, tab)| {
                    let drawer = tree.visual_rect(tree.sole_node_with_key(key)?)?;
                    Some(((drawer.right() - sheet.x) / tab.w).clamp(0.0, 1.0))
                })
                .unwrap_or(0.0);
            measured.set(Some((sheet, reveal)));
        })
        .on_paint(move |bounds| {
            let Some((sheet, reveal)) = geometry.get() else {
                return Vec::new();
            };
            let local = sheet.translate(-bounds.x, -bounds.y);
            let target = motion
                .borrow()
                .destination()
                .unwrap_or_else(|| Rect::from_edges(local.x, local.y, local.x, local.y));
            let fill = theme.colors.background.to_reference_paint();
            let mut parameters = vec![
                local.x, local.y, local.w, local.h, fill.h, fill.s, fill.l, fill.a,
            ];
            parameters.push(f32::from(u8::from(theme.colors.mode.is_dark())));
            parameters.push(f32::from(u8::from(theme.colors.contrast == Contrast::High)));
            parameters.push(reveal);
            vec![DisplayItem::Shape {
                bounds,
                damage: Rect::from_edges(
                    sheet.x - 24.0,
                    sheet.y - crate::frame::strip::height(&theme) - 24.0,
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

fn drawer_key() -> u64 {
    aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
        crate::ui::kit::surface::drawer::TURN_SHEET,
    ))
}

pub(crate) fn drawer_edge(theme: &ArtisanTheme, motion: Rc<RefCell<motion::Motion>>) -> Element {
    let outline = Outline::of(theme);
    let key = drawer_key();
    let geometry = Rc::new(Cell::new(None));
    let measured = Rc::clone(&geometry);
    aqua::ui::Canvas::new()
        .styles([Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))])
        .on_prepaint(move |tree, _| {
            measured.set(
                tree.sole_node_with_key(key)
                    .and_then(|id| tree.visual_rect(id)),
            );
        })
        .on_paint(move |bounds| {
            let Some(sheet) = geometry.get() else {
                return Vec::new();
            };
            let drawer = sheet.translate(-bounds.x, -bounds.y);
            let tab = motion.borrow().destination();
            let right = bounds.w - crate::frame::view::SHEET_PADDING;
            outline
                .paths(bounds, |inset| outline::drawer(drawer, tab, right, inset))
                .map(|path| DisplayItem::VectorPath {
                    transformed_window_logical_bounds: bounds,
                    path,
                })
                .collect()
        })
        .build()
        .exclude_from_hit_testing()
}

const DARK: usize = 8;
const HIGH_CONTRAST: usize = 9;
const DRAWER_REVEAL: usize = 10;

#[expect(
    clippy::disallowed_types,
    reason = "the seam sheet is a path-traced silhouette painted layer by layer; no kit surface can draw it"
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
    let background = BackgroundPaint::Solid(Hsla {
        h: parameters[4],
        s: parameters[5],
        l: parameters[6],
        a: parameters[7],
    });
    let mode = if parameters[DARK] > 0.5 {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let contrast = if parameters[HIGH_CONTRAST] > 0.5 {
        Contrast::High
    } else {
        Contrast::Standard
    };
    let theme = ArtisanTheme::for_mode_and_contrast(mode, contrast);
    let mut items = rest_shadows(theme)
        .into_iter()
        .map(|layer| DisplayItem::Shadow {
            bounds: sheet,
            corners: aqua_core::CornerRadii::uniform(Radius::Shell.px()),
            layer,
        })
        .collect::<Vec<_>>();
    let (commands, body) = outline::split(local, tab, 0.0);
    if body.w > 0.0 && body.h > 0.0 {
        let radius = Radius::Shell.px().min(body.w * 0.5).min(local.h * 0.5);
        items.push(DisplayItem::BackgroundPaint {
            bounds: body.translate(bounds.x, bounds.y),
            corners: aqua_core::CornerRadii {
                top_left: 0.0,
                top_right: 0.0,
                bottom_left: radius,
                bottom_right: radius,
            },
            background,
        });
    }
    let fill = Arc::new(VectorPath {
        commands_local: commands,
        origin_window_logical: bounds.origin(),
        element_transform: Transform2D::IDENTITY,
        style: PathPaint::Fill {
            rule: FillRule::NonZero,
        },
        background,
    });
    items.push(DisplayItem::VectorPath {
        transformed_window_logical_bounds: bounds,
        path: fill,
    });
    let reveal = parameters[DRAWER_REVEAL];
    if let Some(tab) = tab.filter(|_| reveal > 0.0) {
        let radius = crate::frame::strip::RADIUS
            .px()
            .min(tab.w * 0.5)
            .min(tab.h * 0.5);
        let mut color = crate::ui::chrome::card::Surfaces::of(theme)
            .inner
            .to_reference_paint();
        color.a *= reveal;
        items.push(DisplayItem::BackgroundPaint {
            bounds: tab.translate(bounds.x, bounds.y),
            corners: aqua_core::CornerRadii {
                top_left: radius,
                top_right: radius,
                ..aqua_core::CornerRadii::default()
            },
            background: BackgroundPaint::Solid(color),
        });
    }
    let outline = Outline::of(theme);
    items.extend(
        outline
            .paths(bounds, |inset| Some(outline::trace(local, tab, inset)))
            .map(|path| DisplayItem::VectorPath {
                transformed_window_logical_bounds: bounds,
                path,
            }),
    );
    items
}
