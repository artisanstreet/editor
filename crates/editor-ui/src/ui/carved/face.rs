use std::sync::Arc;

use aqua_core::{
    BackgroundPaint, BackgroundStop, DisplayItem, GradientColorSpace, Rect, Transform2D,
    vector::{LineCap, LineJoin, PathCommand, PathPaint, VectorPath},
};
use aqua_ui::element::{Canvas, Element};
use aqua_ui::style::Style;

use super::Carve;
use crate::ui::chrome::card::hex;
use crate::ui::theme::{ArtisanTheme, Contrast, Oklch};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    at: f32,
    color: Oklch,
}

#[must_use]
const fn stop(at: f32, color: Oklch) -> Stop {
    Stop { at, color }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Solid(Oklch),
    Radial {
        rx: f32,
        ry: f32,
        cx: f32,
        cy: f32,
        stops: Vec<Stop>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    dx: f32,
    dy: f32,
    color: Oklch,
}

#[must_use]
const fn line(dx: f32, dy: f32, color: Oklch) -> Line {
    Line { dx, dy, color }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    fill: Fill,
    inset: f32,
    radius: f32,
    lines: Vec<Line>,
}

#[must_use]
fn rgb(red: u8, green: u8, blue: u8) -> Oklch {
    let [lightness, chroma, hue, _] = color::AlphaColor::<color::Srgb>::new([
        f32::from(red) / 255.0,
        f32::from(green) / 255.0,
        f32::from(blue) / 255.0,
        1.0,
    ])
    .convert::<color::Oklch>()
    .components;
    Oklch::new(lightness, chroma, if hue.is_nan() { 0.0 } else { hue })
}

#[must_use]
fn horizon() -> Vec<Stop> {
    vec![
        stop(0.0, rgb(0xc6, 0xdb, 0xf0)),
        stop(0.25, rgb(0x6f, 0x9b, 0xcb)),
        stop(0.58, rgb(0x33, 0x59, 0x9a)),
        stop(0.92, rgb(0x1d, 0x32, 0x70)),
    ]
}

#[must_use]
fn pill() -> Vec<Stop> {
    vec![
        stop(0.0, rgb(0xc6, 0xdb, 0xf0)),
        stop(0.26, rgb(0x6f, 0x9b, 0xcb)),
        stop(0.60, rgb(0x39, 0x60, 0xa4)),
        stop(1.0, rgb(0x26, 0x42, 0x82)),
    ]
}

#[must_use]
fn ember() -> Vec<Stop> {
    vec![
        stop(0.0, Oklch::new(0.86, 0.07, 20.0)),
        stop(0.25, Oklch::new(0.68, 0.16, 22.0)),
        stop(0.58, Oklch::new(0.52, 0.18, 25.0)),
        stop(0.92, Oklch::new(0.38, 0.14, 26.0)),
    ]
}

impl Face {
    #[must_use]
    pub(crate) fn horizon(radius: f32) -> Self {
        Self {
            fill: Fill::Radial {
                rx: 1.3,
                ry: 1.4,
                cx: 0.5,
                cy: 1.25,
                stops: horizon(),
            },
            inset: 1.0,
            radius,
            lines: Vec::new(),
        }
    }

    #[must_use]
    pub(crate) fn pill(radius: f32) -> Self {
        Self {
            fill: Fill::Radial {
                rx: 1.4,
                ry: 1.35,
                cx: 0.5,
                cy: 1.2,
                stops: pill(),
            },
            inset: 1.0,
            radius,
            lines: Vec::new(),
        }
    }

    #[must_use]
    pub(crate) fn ember(radius: f32) -> Self {
        Self {
            fill: Fill::Radial {
                rx: 1.3,
                ry: 1.4,
                cx: 0.5,
                cy: 1.25,
                stops: ember(),
            },
            inset: 1.0,
            radius,
            lines: Vec::new(),
        }
    }

    #[must_use]
    pub(crate) fn secondary(carve: &Carve, radius: f32, hovered: bool) -> Self {
        let (center, outer, reach) = if hovered {
            (carve.toward_ink(carve.bg, 0.11), carve.bg_raised, 0.75)
        } else {
            (carve.toward_ink(carve.bg, 0.07), carve.bg, 0.70)
        };
        Self {
            fill: Fill::Radial {
                rx: 0.7,
                ry: 1.1,
                cx: 0.5,
                cy: 1.15,
                stops: vec![stop(0.0, center), stop(reach, outer)],
            },
            inset: 1.0,
            radius,
            lines: Vec::new(),
        }
    }

    #[must_use]
    pub(crate) fn thumb(carve: &Carve, radius: f32) -> Self {
        if carve.dark {
            Self {
                fill: Fill::Radial {
                    rx: 0.7,
                    ry: 1.1,
                    cx: 0.5,
                    cy: 1.15,
                    stops: vec![
                        stop(0.0, carve.toward_ink(carve.bg, 0.14)),
                        stop(0.7, carve.toward_ink(carve.bg, 0.04)),
                    ],
                },
                inset: 1.0,
                radius,
                lines: Vec::new(),
            }
        } else {
            Self {
                fill: Fill::Radial {
                    rx: 100.0,
                    ry: 1.0,
                    cx: 0.5,
                    cy: 0.0,
                    stops: vec![
                        stop(0.0, super::white(1.0)),
                        stop(1.0, Oklch::new(0.95, 0.0, 0.0)),
                    ],
                },
                inset: 1.0,
                radius,
                lines: Vec::new(),
            }
        }
    }

    #[must_use]
    pub(crate) fn avatar(radius: f32) -> Self {
        Self {
            fill: Fill::Radial {
                rx: 1.3,
                ry: 1.4,
                cx: 0.5,
                cy: 1.25,
                stops: horizon(),
            },
            inset: 0.0,
            radius,
            lines: vec![
                line(0.0, 1.0, super::white(0.32)),
                line(1.0, 0.0, super::white(0.14)),
                line(-1.0, 0.0, super::white(0.14)),
                line(0.0, -1.0, super::black(0.45)),
                line(0.0, 2.0, super::white(0.1)),
                line(2.0, 0.0, super::white(0.06)),
                line(-2.0, 0.0, super::white(0.06)),
                line(0.0, -2.0, super::black(0.2)),
            ],
        }
    }

    #[must_use]
    fn svg(&self, w: f32, h: f32) -> String {
        let w = w.max(1.0);
        let h = h.max(1.0);
        let r = self.radius.min(w / 2.0).min(h / 2.0);
        let edge = self.inset;
        let (iw, ih) = (
            2.0f32.mul_add(-edge, w).max(0.0),
            2.0f32.mul_add(-edge, h).max(0.0),
        );
        let ir = (r - edge).max(0.0);
        let (gradient, paint) = match &self.fill {
            Fill::Solid(color) => (String::new(), paint_of(*color)),
            Fill::Radial {
                rx,
                ry,
                cx,
                cy,
                stops,
            } => {
                let (cx, cy) = (iw.mul_add(*cx, edge), ih.mul_add(*cy, edge));
                let (rx, ry) = (iw * rx, ih * ry);
                let stops = stops
                    .iter()
                    .map(|stop| {
                        format!(
                            r#"<stop offset="{}" stop-color="{}" stop-opacity="{}"/>"#,
                            stop.at,
                            hex(stop.color),
                            stop.color.to_paint().alpha
                        )
                    })
                    .collect::<Vec<_>>()
                    .concat();
                (
                    format!(
                        r#"<radialGradient id="f" gradientUnits="userSpaceOnUse" cx="{cx}" cy="{cy}" r="{rx}" gradientTransform="translate({cx} {cy}) scale(1 {s}) translate(-{cx} -{cy})">{stops}</radialGradient>"#,
                        s = ry / rx.max(0.001),
                    ),
                    r#"fill="url(#f)""#.to_owned(),
                )
            }
        };
        let inner = rounded(edge, edge, iw, ih, ir);
        let outer = rounded(0.0, 0.0, w, h, r);
        let lines = self
            .lines
            .iter()
            .map(|line| {
                format!(
                    r#"<path clip-path="url(#c)" fill-rule="evenodd" d="{inner} {}" {}/>"#,
                    rounded(edge + line.dx, edge + line.dy, iw, ih, ir),
                    paint_of(line.color)
                )
            })
            .collect::<Vec<_>>()
            .concat();
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><defs>{gradient}<clipPath id="c"><path d="{inner}"/></clipPath></defs><path d="{outer}" {paint}/>{lines}</svg>"#
        )
    }

    #[must_use]
    pub(crate) fn item(&self, bounds: Rect) -> DisplayItem {
        DisplayItem::SvgMask {
            bounds,
            source: Arc::<str>::from(self.svg(bounds.w, bounds.h)),
            tint: None,
            opacity: 1.0,
        }
    }

    #[must_use]
    pub(crate) fn layer(self) -> Element {
        Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .scroll_stable()
            .on_paint(move |bounds| vec![self.item(bounds)])
            .build()
            .exclude_from_hit_testing()
    }
}

fn paint_of(color: Oklch) -> String {
    format!(
        r#"fill="{}" fill-opacity="{}""#,
        hex(color),
        color.to_paint().alpha
    )
}

#[must_use]
fn rounded(left: f32, top: f32, width: f32, height: f32, radius: f32) -> String {
    let r = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let (right, bottom) = (left + width, top + height);
    format!(
        "M{l} {top}H{rr}A{r} {r} 0 0 1 {right} {tr}V{br}A{r} {r} 0 0 1 {rr} {bottom}H{l}A{r} {r} 0 0 1 {left} {br}V{tr}A{r} {r} 0 0 1 {l} {top}Z",
        l = left + r,
        rr = right - r,
        tr = top + r,
        br = bottom - r,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
    rim: [Oklch; 2],
    glint: [Oklch; 2],
}

impl Outline {
    pub(crate) const INSETS: [f32; 2] = [0.5, 1.5];

    #[must_use]
    pub fn of(theme: &ArtisanTheme) -> Self {
        let outline = Self::new(theme.colors.mode.is_dark());
        match theme.colors.contrast {
            Contrast::Standard => outline,
            Contrast::High => outline.with_rim(theme.colors.line_strong),
        }
    }

    fn new(dark: bool) -> Self {
        if dark {
            Self {
                rim: [super::black(0.40), super::black(0.64)],
                glint: [super::white(0.18), super::white(0.045)],
            }
        } else {
            let shade = Oklch::new(0.21, 0.034, 264.665);
            Self {
                rim: [shade.with_alpha(0.10), shade.with_alpha(0.16)],
                glint: [super::white(0.92), super::white(0.35)],
            }
        }
    }

    #[must_use]
    pub(crate) fn with_rim(mut self, color: Oklch) -> Self {
        self.rim = [color; 2];
        self
    }

    #[must_use]
    pub(crate) fn section(self, from: f32, to: f32) -> Self {
        let slice =
            |[top, bottom]: [Oklch; 2]| [top.animate_to(bottom, from), top.animate_to(bottom, to)];
        Self {
            rim: slice(self.rim),
            glint: slice(self.glint),
        }
    }

    #[must_use]
    pub fn layer(self, radius: f32) -> Element {
        Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .scroll_stable()
            .on_paint(move |bounds| self.item(bounds, radius).into_iter().collect())
            .build()
            .exclude_from_hit_testing()
    }

    #[must_use]
    pub(crate) fn item(self, bounds: Rect, radius: f32) -> Option<DisplayItem> {
        let (w, h) = (bounds.w, bounds.h);
        if w <= 1.0 || h <= 1.0 {
            return None;
        }
        let gradient = |id: &str, [top, bottom]: [Oklch; 2]| {
            format!(
                r#"<linearGradient id="{id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{}" stop-opacity="{}"/><stop offset="1" stop-color="{}" stop-opacity="{}"/></linearGradient>"#,
                hex(top),
                top.to_paint().alpha,
                hex(bottom),
                bottom.to_paint().alpha
            )
        };
        let ring = |id: &str, inset: f32| {
            let (width, height) = (2.0f32.mul_add(-inset, w), 2.0f32.mul_add(-inset, h));
            if width <= 0.0 || height <= 0.0 {
                return String::new();
            }
            let rx = (radius - inset).max(0.0);
            format!(
                r#"<rect x="{inset}" y="{inset}" width="{width}" height="{height}" rx="{rx}" fill="none" stroke="url(#{id})" stroke-width="1"/>"#
            )
        };
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><defs>{}{}</defs>{}{}</svg>"#,
            gradient("r", self.rim),
            gradient("g", self.glint),
            ring("r", Self::INSETS[0]),
            ring("g", Self::INSETS[1]),
        );
        Some(DisplayItem::SvgMask {
            bounds,
            source: source.into(),
            tint: None,
            opacity: 1.0,
        })
    }

    pub fn paths(
        self,
        bounds: Rect,
        mut trace: impl FnMut(f32) -> Option<Vec<PathCommand>>,
    ) -> impl Iterator<Item = Arc<VectorPath>> {
        Self::INSETS
            .into_iter()
            .zip([self.rim, self.glint])
            .filter_map(move |(inset, colors)| {
                Some(Arc::new(VectorPath {
                    commands_local: trace(inset)?,
                    origin_window_logical: bounds.origin(),
                    element_transform: Transform2D::IDENTITY,
                    style: PathPaint::Stroke {
                        width: 1.0,
                        cap: LineCap::Butt,
                        join: LineJoin::Round,
                        dash: Vec::new(),
                        dash_offset: 0.0,
                    },
                    background: BackgroundPaint::LinearGradient {
                        angle: 180.0,
                        color_space: GradientColorSpace::Srgb,
                        stops: [
                            BackgroundStop {
                                percentage: 0.0,
                                color: colors[0].to_reference_paint(),
                            },
                            BackgroundStop {
                                percentage: 1.0,
                                color: colors[1].to_reference_paint(),
                            },
                        ],
                    },
                }))
            })
    }
}

#[must_use]
pub fn outline_layer(carve: &Carve, radius: f32) -> Element {
    carve.outline().layer(radius)
}

#[must_use]
pub fn bevel(carve: &Carve) -> Element {
    let carve = *carve;
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(move |bounds| {
            let band = |y: f32, color: Oklch| DisplayItem::BackgroundPaint {
                bounds: Rect {
                    x: bounds.x + 1.0,
                    y,
                    w: (bounds.w - 2.0).max(0.0),
                    h: 1.0,
                },
                corners: aqua_core::CornerRadii::uniform(0.0),
                background: BackgroundPaint::Solid(color.to_reference_paint()),
            };
            vec![
                band(bounds.y - 1.0, carve.rule_shade),
                band(bounds.y, carve.rule_light),
            ]
        })
        .build()
        .exclude_from_hit_testing()
}
