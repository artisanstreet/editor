use crate::ui::chrome::card::{POLAR_BLUE, POLAR_HAZE, POLAR_NAVY, POLAR_SKY};
use crate::ui::kit::control::link::gradient_label;
use crate::ui::kit::tokens::{Space, Spaced, TextRole};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace, Insets};
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element, Text};
use aqua_ui::style::{Length, Style};

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
const BLACK: Oklch = Oklch::new(0.0, 0.0, 0.0);
const GRAY_900: Oklch = Oklch::new(0.21, 0.034, 264.665);
const GAP: Space = Space::S4;
const LINE: f32 = 1.0;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Divider {
    Rule,
    Seam,
    Labelled(String),
}

fn shades(theme: &ArtisanTheme) -> (Oklch, Oklch) {
    if theme.colors.mode.is_dark() {
        (BLACK.with_alpha(0.22), WHITE.with_alpha(0.08))
    } else {
        (GRAY_900.with_alpha(0.08), WHITE.with_alpha(0.9))
    }
}

fn line(color: Oklch) -> Element {
    Container::new()
        .height(LINE)
        .style(super::surface::solid(color))
        .build()
}

fn rule(theme: &ArtisanTheme) -> Container {
    let (shade, light) = shades(theme);
    Container::column().child(line(shade)).child(line(light))
}

impl Divider {
    pub fn leading_label(theme: &ArtisanTheme, label: &str) -> Element {
        let (ink, outer) = if theme.colors.mode.is_dark() {
            (POLAR_SKY.animate_to(POLAR_HAZE, 0.28), POLAR_NAVY)
        } else {
            (POLAR_BLUE, POLAR_SKY)
        };
        let rule = |start: Oklch, end: Oklch| {
            Container::new()
                .height(LINE)
                .style(
                    Style::new().background_paint(BackgroundPaint::LinearGradient {
                        angle: 90.0,
                        color_space: GradientColorSpace::Oklab,
                        stops: [
                            BackgroundStop {
                                percentage: 0.0,
                                color: start.to_reference_paint(),
                            },
                            BackgroundStop {
                                percentage: 1.0,
                                color: end.to_reference_paint(),
                            },
                        ],
                    }),
                )
        };
        Container::row()
            .width(Length::Pct(100.0))
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::CENTER))
            .child(rule(outer, ink).width(Space::S32.px()).build())
            .child(gradient_label(theme, label))
            .child(
                rule(ink, outer.fade(0.0))
                    .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                    .build(),
            )
            .build()
    }

    pub(crate) fn comparison(center: f32, highlighted: bool) -> Element {
        let shade = BLACK.with_alpha(0.35);
        let light = WHITE.with_alpha(if highlighted { 0.40 } else { 0.24 });
        Container::row()
            .style(Style::new().absolute_at(Some(center - LINE), Some(0.0), None, Some(0.0)))
            .children([shade, light].map(|color| {
                Container::new()
                    .width(LINE)
                    .style(
                        Style::new()
                            .background_paint(BackgroundPaint::Solid(color.to_reference_paint())),
                    )
                    .build()
            }))
            .build()
            .exclude_from_hit_testing()
    }

    #[must_use]
    pub fn guide(theme: &ArtisanTheme) -> Style {
        Style::new().background_paint(BackgroundPaint::Solid(
            theme.colors.line.to_reference_paint(),
        ))
    }

    const fn gap(&self) -> f32 {
        match self {
            Self::Rule | Self::Labelled(_) => GAP.px(),
            Self::Seam => 0.0,
        }
    }

    #[must_use]
    pub fn height(&self, theme: &ArtisanTheme) -> f32 {
        let body = match self {
            Self::Rule | Self::Seam => 2.0 * LINE,
            Self::Labelled(_) => TextRole::Caption.line_px(theme),
        };
        2.0f32.mul_add(self.gap(), body)
    }

    #[must_use]
    pub fn build(self, theme: &ArtisanTheme, bleed: f32) -> Element {
        let margin = Insets {
            left: -bleed,
            right: -bleed,
            top: self.gap(),
            bottom: self.gap(),
        };
        match self {
            Self::Rule | Self::Seam => rule(theme)
                .style(Style::new().flex_shrink(0.0).margin_insets(margin))
                .build(),
            Self::Labelled(label) => {
                let grow = || {
                    rule(theme)
                        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                        .build()
                };
                Container::new()
                    .gap(Space::S12.px())
                    .style(
                        Style::new()
                            .align(AlignItems::CENTER)
                            .flex_shrink(0.0)
                            .margin_insets(margin),
                    )
                    .child(grow())
                    .child(
                        Text::new(label)
                            .text_style(TextRole::Caption.style(theme))
                            .hsl_color(theme.colors.text_muted.to_reference_text_color())
                            .build(),
                    )
                    .child(grow())
                    .build()
            }
        }
    }
}
