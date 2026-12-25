use artisan_api::desktop::shared::Rotation;

const SCRGB_WHITE: f32 = 1000.0;
const HALVES: usize = 1 << 16;

#[derive(Clone, Copy, Debug)]
pub(super) struct Rows<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) pitch: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

impl Rows<'_> {
    fn line(&self, y: usize, pixel: usize) -> &[u8] {
        let start = y * self.pitch;
        &self.bytes[start..start + self.width * pixel]
    }

    pub(super) fn copy(&self) -> Vec<u8> {
        let mut packed = Vec::with_capacity(self.width * self.height * 4);
        for y in 0..self.height {
            packed.extend_from_slice(self.line(y, 4));
        }
        packed
    }
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from(bits >> 10 & 0x1f);
    let fraction = f32::from(bits & 0x3ff) / 1024.0;
    match exponent {
        0 => sign * fraction * 2_f32.powi(-14),
        31 if fraction > 0.0 => 0.0,
        31 => sign * 65_504.0,
        _ => sign * (1.0 + fraction) * 2_f32.powi(exponent - 15),
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to a byte"
)]
fn encode(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let encoded = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055_f32.mul_add(linear.powf(1.0 / 2.4), -0.055)
    };
    encoded.mul_add(255.0, 0.5) as u8
}

#[derive(Debug)]
pub(super) struct Tones {
    linear: Vec<f32>,
    encoded: Vec<u8>,
}

impl Tones {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a display's white level is a small number"
    )]
    pub(super) fn new(white: u32) -> Self {
        let brightness = white as f32 / SCRGB_WHITE;
        let linear: Vec<f32> = (0..=u16::MAX).map(|bits| half(bits) / brightness).collect();
        debug_assert_eq!(linear.len(), HALVES, "every half value has a tone");
        let encoded = linear.iter().map(|value| encode(*value)).collect();
        Self { linear, encoded }
    }

    fn pixel(&self, [red, green, blue]: [usize; 3]) -> [u8; 4] {
        let brightest = self.linear[red]
            .max(self.linear[green])
            .max(self.linear[blue]);
        if brightest <= 1.0 {
            return [
                self.encoded[blue],
                self.encoded[green],
                self.encoded[red],
                255,
            ];
        }
        let dimmed = |channel: usize| encode(self.linear[channel] / brightest);
        [dimmed(blue), dimmed(green), dimmed(red), 255]
    }

    pub(super) fn copy(&self, rows: &Rows<'_>) -> Vec<u8> {
        let mut packed = Vec::with_capacity(rows.width * rows.height * 4);
        for y in 0..rows.height {
            for pixel in rows.line(y, 8).as_chunks::<8>().0 {
                let [r0, r1, g0, g1, b0, b1, _, _] = *pixel;
                packed.extend_from_slice(&self.pixel([
                    usize::from(u16::from_le_bytes([r0, r1])),
                    usize::from(u16::from_le_bytes([g0, g1])),
                    usize::from(u16::from_le_bytes([b0, b1])),
                ]));
            }
        }
        packed
    }
}

pub(super) fn turn(
    packed: Vec<u8>,
    width: usize,
    height: usize,
    rotation: Rotation,
) -> (Vec<u8>, usize, usize) {
    let source = packed.as_chunks::<4>().0;
    let (across, down) = match rotation {
        Rotation::Upright => return (packed, width, height),
        Rotation::Half => (width, height),
        Rotation::Quarter | Rotation::ThreeQuarters => (height, width),
    };
    let mut turned = Vec::with_capacity(packed.len());
    for y in 0..down {
        for x in 0..across {
            let (from_x, from_y) = match rotation {
                Rotation::Upright => (x, y),
                Rotation::Quarter => (y, height - 1 - x),
                Rotation::Half => (width - 1 - x, height - 1 - y),
                Rotation::ThreeQuarters => (width - 1 - y, x),
            };
            turned.extend_from_slice(&source[from_y * width + from_x]);
        }
    }
    (turned, across, down)
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/pixels.rs"]
mod tests;
