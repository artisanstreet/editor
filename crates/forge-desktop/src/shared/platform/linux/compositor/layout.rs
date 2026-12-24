use artisan_api::desktop::shared::{
    At, Display, DisplayId, Displays, Extent, Position, Rotation, Scale,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub quarters: u8,
    pub mirrored: bool,
}

impl Turn {
    const fn new(quarters: u8, mirrored: bool) -> Self {
        Self { quarters, mirrored }
    }

    pub const fn from_wire(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::new(0, false)),
            1 => Some(Self::new(1, false)),
            2 => Some(Self::new(2, false)),
            3 => Some(Self::new(3, false)),
            4 => Some(Self::new(0, true)),
            5 => Some(Self::new(1, true)),
            6 => Some(Self::new(2, true)),
            7 => Some(Self::new(3, true)),
            _ => None,
        }
    }

    pub const fn sideways(self) -> bool {
        self.quarters % 2 == 1
    }

    pub const fn upright(self, buffer: Extent) -> Extent {
        if self.sideways() {
            Extent {
                width: buffer.height,
                height: buffer.width,
            }
        } else {
            buffer
        }
    }

    pub const fn rotation(self) -> Rotation {
        match self.quarters {
            0 => Rotation::Upright,
            1 => Rotation::ThreeQuarters,
            2 => Rotation::Half,
            3 => Rotation::Quarter,
            quarters => unreachable!("invariant: a turn has 0 to 3 quarters, got {quarters}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub connector: String,
    pub label: String,
    pub hardware: String,
    pub mode: Extent,
    pub turn: Turn,
    pub logical: Logical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Logical {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
}

impl Output {
    pub fn id(&self) -> DisplayId {
        DisplayId::stable(&format!("{}|{}", self.connector, self.hardware))
    }

    pub const fn pixels(&self) -> Extent {
        self.turn.upright(self.mode)
    }

    fn percent(&self) -> Scale {
        let exact = f64::from(self.pixels().width) * 100.0 / f64::from(self.logical.width.max(1));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is clamped to the range of a scale"
        )]
        let percent = exact.round().clamp(25.0, 1000.0) as u16;
        Scale::try_from(percent).expect("invariant: the scale was clamped to its range")
    }

    fn display(&self) -> Display {
        Display {
            id: self.id(),
            name: self.label.clone(),
            position: Position {
                x: self.logical.x,
                y: self.logical.y,
            },
            pixels: self.pixels(),
            scale: self.percent(),
            rotation: self.turn.rotation(),
        }
    }

    pub fn spot(&self, x: u32, y: u32) -> Spot {
        let pixels = self.pixels();
        let along = |pixel: u32, pixels: u32, start: i32, length: u32| {
            let inside = pixel.min(pixels.saturating_sub(1));
            (f64::from(inside) + INSIDE).mul_add(
                f64::from(length) / f64::from(pixels.max(1)),
                f64::from(start),
            )
        };
        Spot {
            x: along(x, pixels.width, self.logical.x, self.logical.width),
            y: along(y, pixels.height, self.logical.y, self.logical.height),
        }
    }

    pub fn holds(&self, spot: Spot) -> bool {
        let Logical {
            x,
            y,
            width,
            height,
        } = self.logical;
        (f64::from(x)..f64::from(x) + f64::from(width)).contains(&spot.x)
            && (f64::from(y)..f64::from(y) + f64::from(height)).contains(&spot.y)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the pixel is clamped to the display"
    )]
    pub fn pixel(&self, spot: Spot) -> At {
        let pixels = self.pixels();
        let along = |value: f64, start: i32, length: u32, pixels: u32| {
            ((value - f64::from(start)) * f64::from(pixels) / f64::from(length.max(1)))
                .floor()
                .clamp(0.0, f64::from(pixels.saturating_sub(1))) as u32
        };
        At {
            display: self.id(),
            x: along(spot.x, self.logical.x, self.logical.width, pixels.width),
            y: along(spot.y, self.logical.y, self.logical.height, pixels.height),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Measure {
    #[default]
    Pixels,
    Points,
}

impl Measure {
    pub(crate) fn learn(self, output: &Output, aimed: Spot, seen: (i32, i32)) -> Self {
        let near = |x: f64, y: f64| {
            (f64::from(seen.0) - x).abs() <= 1.0 && (f64::from(seen.1) - y).abs() <= 1.0
        };
        let at = output.pixel(aimed);
        let in_pixels = near(f64::from(at.x), f64::from(at.y));
        let in_points = near(
            aimed.x - f64::from(output.logical.x),
            aimed.y - f64::from(output.logical.y),
        );
        match (in_pixels, in_points) {
            (true, false) => Self::Pixels,
            (false, true) => Self::Points,
            (true, true) | (false, false) => self,
        }
    }

    pub(crate) fn pixel(self, output: &Output, seen: (i32, i32)) -> Option<(u32, u32)> {
        let (x, y) = match self {
            Self::Pixels => (u32::try_from(seen.0).ok()?, u32::try_from(seen.1).ok()?),
            Self::Points => {
                let spot = Spot {
                    x: f64::from(output.logical.x) + f64::from(seen.0),
                    y: f64::from(output.logical.y) + f64::from(seen.1),
                };
                if !output.holds(spot) {
                    return None;
                }
                let at = output.pixel(spot);
                (at.x, at.y)
            }
        };
        let pixels = output.pixels();
        (x < pixels.width && y < pixels.height).then_some((x, y))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    outputs: Vec<Output>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fraction {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

const PRECISION: f64 = 64.0;
const INSIDE: f64 = 0.25;

impl Layout {
    pub fn new(mut outputs: Vec<Output>) -> Self {
        outputs.retain(|output| {
            output.mode.width > 0
                && output.mode.height > 0
                && output.logical.width > 0
                && output.logical.height > 0
        });
        outputs.sort_by(|a, b| {
            (a.logical.y, a.logical.x, &a.connector).cmp(&(b.logical.y, b.logical.x, &b.connector))
        });
        let mut seen = std::collections::BTreeSet::new();
        outputs.retain(|output| seen.insert(output.id()));
        Self { outputs }
    }

    pub fn find(&self, id: DisplayId) -> Option<&Output> {
        self.outputs.iter().find(|output| output.id() == id)
    }

    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    pub fn displays(&self) -> Option<Displays> {
        let primary = self.outputs.first()?.id();
        Some(
            Displays::new(primary, self.outputs.iter().map(Output::display).collect())
                .expect("invariant: outputs are distinct, have pixels and include the first"),
        )
    }

    pub fn spot(&self, at: At) -> Option<Spot> {
        self.find(at.display).map(|output| output.spot(at.x, at.y))
    }

    pub fn at(&self, spot: Spot) -> Option<At> {
        self.outputs
            .iter()
            .find(|output| output.holds(spot))
            .map(|output| output.pixel(spot))
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the position is clamped to the layout"
    )]
    pub fn fraction(&self, spot: Spot) -> Option<Fraction> {
        let left = self.outputs.iter().map(|o| o.logical.x).min()?;
        let top = self.outputs.iter().map(|o| o.logical.y).min()?;
        let right = self
            .outputs
            .iter()
            .map(|o| i64::from(o.logical.x) + i64::from(o.logical.width))
            .max()?;
        let bottom = self
            .outputs
            .iter()
            .map(|o| i64::from(o.logical.y) + i64::from(o.logical.height))
            .max()?;
        let span = |end: i64, start: i32| {
            u32::try_from(end - i64::from(start))
                .expect("invariant: a layout of positive outputs has a positive span")
        };
        let (width, height) = (span(right, left), span(bottom, top));
        let along = |value: f64, start: i32, length: u32| {
            ((value - f64::from(start)).clamp(0.0, f64::from(length)) * PRECISION).round() as u32
        };
        Some(Fraction {
            x: along(spot.x, left, width),
            y: along(spot.y, top, height),
            width: width.saturating_mul(PRECISION as u32),
            height: height.saturating_mul(PRECISION as u32),
        })
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/compositor/layout.rs"]
mod tests;
