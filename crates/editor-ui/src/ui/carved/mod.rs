pub mod avatar;
pub mod button;
pub mod download;
pub mod face;
pub mod glyph;
pub mod lamp;
pub mod menu;
pub mod tabs;
pub mod well;

use crate::ui::kit::Face;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua::ShadowLayer;
use aqua_text::{FontWeight, TextStyle};

pub mod tokens {
    use super::{Oklch, Type};
    include!(concat!(env!("OUT_DIR"), "/carved.rs"));
}

pub use tokens::{RADIUS_MD, RADIUS_SM};
pub const RADIUS_CARD: f32 = 16.0;
pub const RADIUS_SHELL: f32 = 20.0;

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
const BLACK: Oklch = Oklch::new(0.0, 0.0, 0.0);
const GRAY_50: Oklch = Oklch::new(0.985, 0.002, 247.839);
const GRAY_100: Oklch = Oklch::new(0.967, 0.003, 264.542);
const GRAY_200: Oklch = Oklch::new(0.928, 0.006, 264.531);
const GRAY_300: Oklch = Oklch::new(0.872, 0.01, 258.338);
const GRAY_600: Oklch = Oklch::new(0.446, 0.03, 256.802);
const POLAR_400: Oklch = Oklch::new(0.6154, 0.0, 0.0);
const POLAR_600: Oklch = Oklch::new(0.2801, 0.0, 0.0);
const POLAR_700: Oklch = Oklch::new(0.2484, 0.0, 0.0);
const POLAR_800: Oklch = Oklch::new(0.21, 0.0, 0.0);
const POLAR_950: Oklch = Oklch::new(0.1394, 0.0, 0.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Carve {
    outline: face::Outline,
    dark: bool,
    pub ink: Oklch,
    pub ink_dim: Oklch,
    pub ink_faint: Oklch,
    pub frame: Oklch,
    pub bg: Oklch,
    bg_raised: Oklch,
    line: Oklch,
    line_soft: Oklch,
    pub card: Oklch,
    pub well: Oklch,
    tint: Oklch,
    rule_shade: Oklch,
    rule_light: Oklch,
    pub ok: Oklch,
    pub warn: Oklch,
    pub err: Oklch,
}

impl Carve {
    #[must_use]
    pub fn of(theme: &ArtisanTheme) -> Self {
        let dark = theme.colors.mode.is_dark();
        let index = usize::from(dark);
        Self {
            outline: face::Outline::of(theme),
            dark,
            ink: tokens::INK[index],
            ink_dim: tokens::INK_DIM[index],
            ink_faint: if dark { POLAR_400 } else { GRAY_600 },
            frame: if dark { POLAR_950 } else { GRAY_100 },
            bg: tokens::BG[index],
            bg_raised: if dark { POLAR_800 } else { GRAY_50 },
            line: if dark { POLAR_700 } else { GRAY_200 },
            line_soft: if dark { POLAR_600 } else { GRAY_300 },
            card: tokens::CARD[index],
            well: tokens::WELL[index],
            tint: tokens::TINT[index],
            rule_shade: tokens::RULE_SHADE[index],
            rule_light: tokens::RULE_LIGHT[index],
            ok: tokens::OK[index],
            warn: if dark {
                Oklch::new(0.769, 0.188, 70.08)
            } else {
                Oklch::new(0.48, 0.14, 58.0)
            },
            err: tokens::ERR[index],
        }
    }

    #[must_use]
    pub const fn outline(&self) -> face::Outline {
        self.outline
    }

    fn shadows(&self, layers: &[[f32; 5]], inset: bool) -> Vec<ShadowLayer> {
        layers
            .iter()
            .map(|&[dy, blur, spread, light, dark]| {
                let alpha = if self.dark { dark } else { light };
                layer(0.0, dy, blur, spread, inset, self.tint.with_alpha(alpha))
            })
            .collect()
    }

    #[must_use]
    pub fn rest(&self) -> Vec<ShadowLayer> {
        self.shadows(tokens::REST, false)
    }

    #[must_use]
    fn press(&self) -> Vec<ShadowLayer> {
        self.shadows(tokens::PRESS, false)
    }

    #[must_use]
    pub fn overlay(&self) -> Vec<ShadowLayer> {
        let casts: [(f32, f32, f32); 4] = if self.dark {
            [
                (1.0, 2.0, 0.12),
                (4.0, 8.0, 0.12),
                (12.0, 24.0, 0.12),
                (28.0, 56.0, 0.10),
            ]
        } else {
            [
                (1.0, 2.0, 0.04),
                (4.0, 8.0, 0.04),
                (16.0, 32.0, 0.05),
                (32.0, 64.0, 0.04),
            ]
        };
        casts
            .into_iter()
            .map(|(dy, blur, alpha)| drop_shadow(dy, blur, 0.0, self.tint.with_alpha(alpha)))
            .collect()
    }

    #[must_use]
    pub fn inset(&self) -> Vec<ShadowLayer> {
        self.shadows(tokens::INSET, true)
    }

    #[must_use]
    fn toward_ink(&self, base: Oklch, amount: f32) -> Oklch {
        mix(base, self.ink, amount)
    }
}

#[must_use]
fn mix(from: Oklch, to: Oklch, amount: f32) -> Oklch {
    from.animate_to(to, amount)
}

#[must_use]
fn black(alpha: f32) -> Oklch {
    BLACK.with_alpha(alpha)
}

#[must_use]
fn white(alpha: f32) -> Oklch {
    WHITE.with_alpha(alpha)
}

fn layer(dx: f32, dy: f32, blur: f32, spread: f32, inset: bool, color: Oklch) -> ShadowLayer {
    ShadowLayer {
        dx,
        dy,
        blur,
        spread,
        inset,
        color: color.to_paint(),
    }
}

#[must_use]
fn drop_shadow(dy: f32, blur: f32, spread: f32, color: Oklch) -> ShadowLayer {
    layer(0.0, dy, blur, spread, false, color)
}

#[must_use]
pub(crate) fn inner_shadow(dx: f32, dy: f32, blur: f32, spread: f32, color: Oklch) -> ShadowLayer {
    layer(dx, dy, blur, spread, true, color)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    size: f32,
    line: f32,
    weight: FontWeight,
    face: Face,
}

impl Type {
    #[must_use]
    pub const fn sans(size: f32, line: f32, weight: u16) -> Self {
        Self {
            size,
            line,
            weight: FontWeight(weight),
            face: Face::Sans,
        }
    }

    #[must_use]
    pub const fn mono(size: f32, line: f32, weight: u16) -> Self {
        Self {
            size,
            line,
            weight: FontWeight(weight),
            face: Face::Mono,
        }
    }

    #[must_use]
    pub fn style(self, theme: &ArtisanTheme) -> TextStyle {
        self.face.style(
            theme,
            theme.typography.size(self.size),
            theme.typography.size(self.line),
            self.weight,
        )
    }

    #[must_use]
    pub fn text(
        self,
        theme: &ArtisanTheme,
        color: Oklch,
        words: impl aqua_ui::element::TextSource,
    ) -> aqua_ui::element::Text {
        aqua_ui::element::Text::new(words)
            .text_style(self.style(theme))
            .hsl_color(color.to_reference_text_color())
    }
}
