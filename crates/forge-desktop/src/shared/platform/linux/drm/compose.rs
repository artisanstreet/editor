use artisan_api::desktop::shared::Extent;
use desktop_service::platform::linux::device::{Blend, Layer, Orientation, Turn};

const LINEAR: u64 = 0;
const UNSTATED: u64 = 0x00ff_ffff_ffff_ffff;
const OPAQUE: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    BlueFirst,
    RedFirst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Coding {
    depth: Depth,
    order: Order,
    transparent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Depth {
    Eight,
    Ten,
    Small,
}

impl Coding {
    fn of(format: u32) -> Option<Self> {
        let known = |depth, order, transparent| {
            Some(Self {
                depth,
                order,
                transparent,
            })
        };
        match &format.to_le_bytes() {
            b"XR24" => known(Depth::Eight, Order::BlueFirst, false),
            b"AR24" => known(Depth::Eight, Order::BlueFirst, true),
            b"XB24" => known(Depth::Eight, Order::RedFirst, false),
            b"AB24" => known(Depth::Eight, Order::RedFirst, true),
            b"XR30" => known(Depth::Ten, Order::BlueFirst, false),
            b"AR30" => known(Depth::Ten, Order::BlueFirst, true),
            b"XB30" => known(Depth::Ten, Order::RedFirst, false),
            b"AB30" => known(Depth::Ten, Order::RedFirst, true),
            b"RG16" => known(Depth::Small, Order::BlueFirst, false),
            _ => None,
        }
    }

    const fn bytes(self) -> usize {
        match self.depth {
            Depth::Eight | Depth::Ten => 4,
            Depth::Small => 2,
        }
    }

    fn read(self, raw: &[u8]) -> [u8; 4] {
        let byte = |value: u32| u8::try_from(value & 0xff).expect("invariant: the value is masked");
        let [first, second, third, alpha] = match self.depth {
            Depth::Eight => [raw[0], raw[1], raw[2], raw[3]],
            Depth::Ten => {
                let word = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                [
                    byte(word >> 2),
                    byte(word >> 12),
                    byte(word >> 22),
                    byte((word >> 30) * 85),
                ]
            }
            Depth::Small => {
                let word = u32::from(u16::from_le_bytes([raw[0], raw[1]]));
                [
                    byte((word & 31) * 255 / 31),
                    byte((word >> 5 & 63) * 255 / 63),
                    byte((word >> 11) * 255 / 31),
                    255,
                ]
            }
        };
        let alpha = if self.transparent { alpha } else { 255 };
        match self.order {
            Order::BlueFirst => [first, second, third, alpha],
            Order::RedFirst => [third, second, first, alpha],
        }
    }
}

pub(super) fn readable(layer: &Layer) -> bool {
    Coding::of(layer.buffer.format).is_some()
        && matches!(layer.buffer.modifier, None | Some(LINEAR | UNSTATED))
        && layer.buffer.slabs.len() == 1
}

#[derive(Debug)]
pub(super) struct Canvas {
    pub extent: Extent,
    pub bgra: Vec<u8>,
}

fn blend(under: &mut [u8; 4], over: [u8; 4], mode: Blend, alpha: u16) {
    let plane = u32::from(alpha >> 8);
    let own = match mode {
        Blend::Opaque => 255,
        Blend::Premultiplied | Blend::Coverage => u32::from(over[3]),
    };
    let covered = own * plane / 255;
    let strength = match mode {
        Blend::Premultiplied | Blend::Opaque => plane,
        Blend::Coverage => covered,
    };
    for (index, (channel, value)) in under.iter_mut().zip(over).enumerate() {
        let added = if index == 3 {
            covered
        } else {
            u32::from(value) * strength / 255
        };
        let kept = u32::from(*channel) * (255 - covered) / 255;
        *channel = u8::try_from((added + kept).min(255))
            .expect("invariant: the channel was limited to a byte");
    }
}

fn locate(
    orientation: Orientation,
    (x, y): (u32, u32),
    (wide, tall): (u32, u32),
) -> ((u32, u32), (u32, u32)) {
    let (right, bottom) = (wide - 1 - x, tall - 1 - y);
    let ((mut column, mut line), (columns, lines)) = match orientation.turn {
        Turn::None => ((x, y), (wide, tall)),
        Turn::Quarter => ((bottom, x), (tall, wide)),
        Turn::Half => ((right, bottom), (wide, tall)),
        Turn::ThreeQuarters => ((y, right), (tall, wide)),
    };
    if orientation.mirror_x {
        column = columns - 1 - column;
    }
    if orientation.mirror_y {
        line = lines - 1 - line;
    }
    ((column, line), (columns, lines))
}

impl Canvas {
    pub(super) fn new(extent: Extent, background: [u8; 4]) -> Self {
        let pixels = extent.width as usize * extent.height as usize;
        Self {
            extent,
            bgra: vec![background; pixels].into_flattened(),
        }
    }

    pub(super) fn draw(&mut self, layer: &Layer, memory: &[u8]) -> bool {
        let Some(coding) = Coding::of(layer.buffer.format) else {
            return false;
        };
        let [slab] = layer.buffer.slabs.as_slice() else {
            return false;
        };
        let (start, pitch) = (slab.offset as usize, slab.pitch as usize);
        let area = layer.buffer.area;
        let needed = start
            + pitch * (area.height as usize).saturating_sub(1)
            + area.width as usize * coding.bytes();
        if memory.len() < needed || area.width == 0 || area.height == 0 {
            return false;
        }
        let target = layer.target;
        let clip = |start: i32, length: u32, limit: u32| {
            let end = (i64::from(start) + i64::from(length)).clamp(0, i64::from(limit));
            let first = i64::from(start).clamp(0, i64::from(limit));
            (
                u32::try_from(first).expect("invariant: clipped to the canvas"),
                u32::try_from(end).expect("invariant: clipped to the canvas"),
            )
        };
        let (left, right) = clip(target.x, target.width, self.extent.width);
        let (top, bottom) = clip(target.y, target.height, self.extent.height);
        if left == right || top == bottom {
            return true;
        }
        let exact = layer.orientation == Orientation::default()
            && u64::from(layer.source.x) + u64::from(layer.source.width)
                <= (u64::from(area.width) << 16)
            && layer.source.width == target.width << 16
            && layer.source.height == target.height << 16;
        let solid = layer.alpha == OPAQUE && (!coding.transparent || layer.blend == Blend::Opaque);
        let across = self.extent.width as usize * 4;
        let inside = |value: u32, start: i32| {
            u32::try_from(i64::from(value) - i64::from(start))
                .expect("invariant: the canvas pixel is inside the layer")
        };
        for y in top..bottom {
            let local = inside(y, target.y);
            let row = &mut self.bgra[y as usize * across..][..across];
            let row = row.as_chunks_mut::<4>().0;
            if exact && solid && coding.depth == Depth::Eight && coding.order == Order::BlueFirst {
                let line = ((layer.source.y >> 16) + local).min(area.height - 1) as usize;
                let first = ((layer.source.x >> 16) + inside(left, target.x)) as usize;
                let count =
                    ((right - left) as usize).min((area.width as usize).saturating_sub(first));
                let source = &memory[start + line * pitch + first * 4..][..count * 4];
                for (out, pixel) in row[left as usize..]
                    .iter_mut()
                    .zip(source.as_chunks::<4>().0)
                {
                    *out = [pixel[0], pixel[1], pixel[2], 255];
                }
                continue;
            }
            for x in left..right {
                let place = (inside(x, target.x), local);
                let ((column, line), (columns, lines)) =
                    locate(layer.orientation, place, (target.width, target.height));
                let sample = |index: u32, count: u32, from: u32, length: u32, limit: u32| {
                    let along =
                        (2 * u64::from(index) + 1) * u64::from(length) / (2 * u64::from(count));
                    let pixel = (u64::from(from) + along) >> 16;
                    usize::try_from(pixel.min(u64::from(limit - 1)))
                        .expect("invariant: a pixel position fits in usize")
                };
                let column = sample(
                    column,
                    columns,
                    layer.source.x,
                    layer.source.width,
                    area.width,
                );
                let line = sample(
                    line,
                    lines,
                    layer.source.y,
                    layer.source.height,
                    area.height,
                );
                let raw = &memory[start + line * pitch + column * coding.bytes()..];
                let pixel = coding.read(&raw[..coding.bytes()]);
                blend(&mut row[x as usize], pixel, layer.blend, layer.alpha);
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/compose.rs"]
mod tests;
