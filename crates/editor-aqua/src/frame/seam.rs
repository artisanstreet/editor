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
            let mut motion = targeting.borrow_mut();
            motion.place(sheet);
            motion.target(local, tab, clock.now(), true);
            drop(motion);
            let panel = tree
                .sole_node_with_key(key)
                .and_then(|id| tree.visual_rect(id));
            measured.set(Some((sheet, panel)));
        })
        .on_paint(move |bounds| {
            let Some((sheet, panel)) = geometry.get() else {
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
            let mut items = vec![DisplayItem::Shape {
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
                transition: transition(reduced, target),
            }];
            if let Some(panel) = panel
                && let Some(drawer) =
                    outline::Drawer::new(local, Some(target), panel.translate(-bounds.x, -bounds.y))
            {
                let clip = Rect::from_edges(
                    sheet.x,
                    bounds.y,
                    panel.right(),
                    sheet.y - outline::LIFT + 1.0,
                );
                items.extend(drawer_fill(&theme, bounds, clip, &drawer));
            }
            items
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

fn drawer_fill(
    theme: &ArtisanTheme,
    bounds: Rect,
    clip: Rect,
    drawer: &outline::Drawer,
) -> [DisplayItem; 3] {
    let path = Arc::new(VectorPath {
        commands_local: drawer.cap(),
        origin_window_logical: bounds.origin(),
        element_transform: Transform2D::IDENTITY,
        style: PathPaint::Fill {
            rule: FillRule::NonZero,
        },
        background: BackgroundPaint::Solid(crate::ui::kit::surface::drawer::header_color(theme)),
    });
    [
        DisplayItem::PushClip {
            bounds: clip,
            radius: 0.0,
        },
        DisplayItem::VectorPath {
            transformed_window_logical_bounds: bounds,
            path,
        },
        DisplayItem::PopClip,
    ]
}

pub(crate) fn drawer_edge(theme: &ArtisanTheme, motion: Rc<RefCell<motion::Motion>>) -> Element {
    let outline = Outline::of(theme);
    let theme = *theme;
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
            let Some(panel) = geometry.get() else {
                return Vec::new();
            };
            let motion = motion.borrow();
            let (sheet, _) = motion.placement();
            let local = |rect: Rect| rect.translate(-bounds.x, -bounds.y);
            let Some(drawer) =
                outline::Drawer::new(local(sheet), motion.destination(), local(panel))
            else {
                return Vec::new();
            };
            let clip = Rect::from_edges(sheet.x, sheet.y - outline::LIFT, panel.right(), panel.y);
            let edges = outline
                .paths(bounds, |inset| drawer.edge(inset))
                .map(|path| DisplayItem::VectorPath {
                    transformed_window_logical_bounds: bounds,
                    path,
                });
            drawer_fill(&theme, bounds, clip, &drawer)
                .into_iter()
                .chain(edges)
                .collect()
        })
        .build()
        .exclude_from_hit_testing()
}

const DARK: usize = 8;
const HIGH_CONTRAST: usize = 9;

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

fn transition(reduced: bool, target: Rect) -> ShapeTransition {
    ShapeTransition {
        duration: std::time::Duration::from_millis(match (reduced, target.h > 0.001) {
            (true, _) => 0,
            (false, true) => 250,
            (false, false) => 150,
        }),
        easing: [0.22, 1.0, 0.36, 1.0],
        vertical_reveal: true,
    }
}

pub(crate) fn fade(
    motion: Rc<RefCell<motion::Motion>>,
    color: Hsla,
    scale: f32,
    reduced: bool,
) -> Element {
    aqua::ui::Canvas::new()
        .styles([Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))])
        .on_paint(move |bounds| {
            let (sheet, target) = motion.borrow().placement();
            let sheet = sheet.translate(-bounds.x, -bounds.y);
            vec![DisplayItem::Shape {
                bounds,
                damage: bounds,
                target,
                transition: transition(reduced, target),
                program: Arc::new(ShapeProgram {
                    name: "artisan.thread-fade".into(),
                    parameters: [
                        color.h, color.s, color.l, color.a, sheet.x, sheet.y, sheet.w, sheet.h,
                        scale,
                    ]
                    .into(),
                    paint: paint_fade,
                }),
            }]
        })
        .build()
}

#[expect(
    clippy::disallowed_types,
    reason = "the contiguous gradient rectangles share a single outer clip"
)]
fn paint_fade(bounds: Rect, target: Rect, parameters: &[f32]) -> Vec<DisplayItem> {
    let solid = Hsla {
        h: parameters[0],
        s: parameters[1],
        l: parameters[2],
        a: parameters[3],
    };
    let sheet = Rect {
        x: parameters[4],
        y: parameters[5],
        w: parameters[6],
        h: parameters[7],
    }
    .translate(bounds.x, bounds.y);
    let reach = bounds.h - outline::LIFT;
    let fade_between = |[from, to]: [f32; 2]| {
        let span = (to - from).max(f32::EPSILON);
        let stop = |depth: f32, color: Hsla| aqua_core::BackgroundStop {
            percentage: (depth - from) / span,
            color,
        };
        BackgroundPaint::LinearGradient {
            angle: 180.0,
            color_space: aqua_core::GradientColorSpace::Oklab,
            stops: [stop(0.0, solid), stop(reach, Hsla { a: 0.0, ..solid })],
        }
    };
    let bands = outline::fade_profile(bounds, sheet, target, parameters[8])
        .into_iter()
        .map(|band| DisplayItem::BackgroundPaint {
            bounds: band.bounds,
            corners: aqua_core::CornerRadii::uniform(0.0),
            background: fade_between(band.depth),
        });
    std::iter::once(clip_to_sheet(bounds, sheet, target, outline::EDGE))
        .chain(bands)
        .chain([DisplayItem::PopClip])
        .collect()
}

fn clip_to_sheet(bounds: Rect, sheet: Rect, tab: Rect, curve_inset: f32) -> DisplayItem {
    DisplayItem::PushPathClip {
        bounds,
        path: Arc::new(VectorPath {
            commands_local: outline::content_clip(bounds, sheet, tab, curve_inset),
            origin_window_logical: bounds.origin(),
            element_transform: Transform2D::IDENTITY,
            style: PathPaint::Fill {
                rule: FillRule::NonZero,
            },
            background: BackgroundPaint::Solid(Hsla {
                h: 0.0,
                s: 0.0,
                l: 1.0,
                a: 1.0,
            }),
        }),
    }
}

pub(crate) fn contour(
    motion: Rc<RefCell<motion::Motion>>,
) -> crate::conversation::view::TranscriptContour {
    let canvas = || {
        aqua::ui::Canvas::new().styles([Style::new().absolute_at(
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.0),
        )])
    };
    let open = canvas()
        .on_paint(move |bounds| {
            let (sheet, tab) = motion.borrow().placement();
            vec![clip_to_sheet(bounds, sheet, tab, outline::TEXT_EDGE)]
        })
        .build()
        .exclude_from_hit_testing();
    let close = canvas()
        .on_paint(|_| vec![DisplayItem::PopClip])
        .build()
        .exclude_from_hit_testing();
    crate::conversation::view::TranscriptContour {
        lift: outline::LIFT,
        open,
        close,
    }
}
