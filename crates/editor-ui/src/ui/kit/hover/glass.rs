use crate::ui::theme::{ArtisanTheme, Contrast, Oklch};
use aqua_core::vector::{
    Brush, Drawing, GradientStop, PaintedPath, PathCommand, Stroke, VectorSource,
};
use aqua_core::{CornerRadii, DisplayItem, Point, Rect, Size, Transform2D};
use std::cell::RefCell;
use std::sync::Arc;

const DARK_RIM: &[(f32, f32)] = &[
    (0.0, 0.345),
    (0.12, 0.185),
    (0.31, 0.108),
    (0.48, 0.097),
    (0.68, 0.147),
    (0.88, 0.225),
    (1.0, 0.345),
];
const LIGHT_RIM: &[(f32, f32)] = &[
    (0.0, 0.228),
    (0.14, 0.126),
    (0.32, 0.078),
    (0.51, 0.064),
    (0.72, 0.076),
    (0.89, 0.13),
    (1.0, 0.16),
];

const NEUTRAL_DENSITY: f32 = 1.0;
const DESTRUCTIVE_DENSITY: f32 = 4.0;

fn stops(color: Oklch, values: &[(f32, f32)]) -> Arc<[GradientStop]> {
    values
        .iter()
        .map(|&(position, opacity)| GradientStop {
            position,
            color: color.with_alpha(opacity).to_paint(),
        })
        .collect()
}

pub(super) struct Glass {
    ink: Oklch,
    fill: Oklch,
    density: f32,
    white: Oklch,
    dark: bool,
    contrast: Contrast,
    line: Oklch,
    cache: RefCell<Option<(Size, CornerRadii, Arc<Drawing>)>>,
}

impl Glass {
    pub(super) fn neutral(theme: &ArtisanTheme) -> Self {
        let ink = theme.colors.text;
        Self {
            ink,
            fill: ink,
            density: NEUTRAL_DENSITY,
            white: theme.colors.white,
            dark: theme.colors.mode.is_dark(),
            contrast: theme.colors.contrast,
            line: theme.colors.line_strong,
            cache: RefCell::new(None),
        }
    }

    pub(super) fn destructive(theme: &ArtisanTheme) -> Self {
        let ink = theme.colors.destructive_text;
        Self {
            ink,
            fill: theme.colors.destructive,
            density: DESTRUCTIVE_DENSITY,
            line: ink,
            ..Self::neutral(theme)
        }
    }

    pub(super) fn draw(&self, bounds: Rect, corners: CornerRadii) -> DisplayItem {
        let size = bounds.size();
        let mut cache = self.cache.borrow_mut();
        let drawing = match cache.as_ref() {
            Some((previous, radii, source)) if *previous == size && *radii == corners => {
                Arc::clone(source)
            }
            _ => {
                let source = Arc::new(self.drawing(size, corners));
                *cache = Some((size, corners, Arc::clone(&source)));
                source
            }
        };
        DisplayItem::Vector {
            bounds,
            source: VectorSource::Drawing(drawing),
            opacity: 1.0,
        }
    }

    fn drawing(&self, size: Size, corners: CornerRadii) -> Drawing {
        let (top, bottom) = if self.dark {
            (0.034, 0.063)
        } else {
            (0.048, 0.027)
        };
        let face = PaintedPath::fill(
            outline(size, corners, 0.0, 1.0),
            Brush::Linear {
                start: Point::ZERO,
                end: Point::new(0.0, size.h),
                stops: stops(
                    self.fill,
                    &[(0.0, top * self.density), (1.0, bottom * self.density)],
                ),
            },
        );
        let reflection = self.reflection(size, corners);
        let rim = PaintedPath::stroke(
            outline(size, corners, 0.5, 1.0),
            Stroke::new(self.rim(size), 0.94),
        );
        Drawing {
            view_box: Rect::from_origin_size(Point::ZERO, size),
            paths: vec![face, reflection, rim],
        }
    }

    fn reflection(&self, size: Size, corners: CornerRadii) -> PaintedPath {
        let radius = 0.95 * size.h;
        let stretch = 0.69 * size.w / radius;
        let center = Point::new(0.49 * size.w / stretch, 1.12 * size.h);
        let light = if self.dark {
            stops(
                self.fill,
                &[
                    (0.0, 0.036 * self.density),
                    (0.65, 0.009 * self.density),
                    (1.0, 0.0),
                ],
            )
        } else {
            stops(self.white, &[(0.0, 0.355), (0.77, 0.057), (1.0, 0.0)])
        };
        let mut path = PaintedPath::fill(
            outline(size, corners, 0.0, stretch),
            Brush::Radial {
                center,
                focal: center,
                radius,
                stops: light,
            },
        );
        path.transform = Transform2D::scale(stretch, 1.0);
        path
    }

    fn rim(&self, size: Size) -> Brush {
        match self.contrast {
            Contrast::High => Brush::Solid(self.line.to_paint()),
            Contrast::Standard => {
                let w = size.w - 1.0;
                let h = size.h - 1.0;
                let diagonal = 2.0 * w * h / w.mul_add(w, h * h);
                Brush::Linear {
                    start: Point::new(0.5, 0.5),
                    end: Point::new(h.mul_add(diagonal, 0.5), w.mul_add(diagonal, 0.5)),
                    stops: stops(self.ink, if self.dark { DARK_RIM } else { LIGHT_RIM }),
                }
            }
        }
    }
}

fn outline(size: Size, corners: CornerRadii, inset: f32, stretch: f32) -> Vec<PathCommand> {
    use PathCommand::{Close, Line, Move};
    let point = |x: f32, y| Point::new(x / stretch, y);
    let arc = |radius, x, y| PathCommand::Arc {
        radii: point(radius, radius),
        rotation_radians: 0.0,
        large: false,
        sweep: true,
        to: point(x, y),
    };
    let right = size.w - inset;
    let bottom = size.h - inset;
    let tl = (corners.top_left - inset).max(0.0);
    let tr = (corners.top_right - inset).max(0.0);
    let br = (corners.bottom_right - inset).max(0.0);
    let bl = (corners.bottom_left - inset).max(0.0);
    vec![
        Move(point(inset + tl, inset)),
        Line(point(right - tr, inset)),
        arc(tr, right, inset + tr),
        Line(point(right, bottom - br)),
        arc(br, right - br, bottom),
        Line(point(inset + bl, bottom)),
        arc(bl, inset, bottom - bl),
        Line(point(inset, inset + tl)),
        arc(tl, inset + tl, inset),
        Close,
    ]
}
