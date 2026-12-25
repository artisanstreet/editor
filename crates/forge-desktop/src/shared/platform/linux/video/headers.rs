use super::Shape;

pub(super) const FRAME_NUMBER_BITS: u32 = 8;
pub(super) const ORDER_BITS: u32 = 8;
const MACROBLOCK: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Profile {
    High,
    Main,
    Baseline,
}

#[derive(Debug, Default)]
struct Bits {
    bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for bit in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let last = self
                .bytes
                .last_mut()
                .expect("invariant: a byte was just added");
            let one = u8::try_from(value >> bit & 1).expect("invariant: a bit fits in a byte");
            *last |= one << (7 - self.used % 8);
            self.used += 1;
        }
    }

    fn flag(&mut self, value: bool) {
        self.put(u32::from(value), 1);
    }

    fn unsigned(&mut self, value: u32) {
        let coded = value + 1;
        let length = 32 - coded.leading_zeros();
        self.put(0, length - 1);
        self.put(coded, length);
    }

    fn signed(&mut self, value: i32) {
        let magnitude = value.unsigned_abs();
        self.unsigned(if value > 0 {
            magnitude * 2 - 1
        } else {
            magnitude * 2
        });
    }

    fn finish(&mut self) {
        self.flag(true);
        while !self.used.is_multiple_of(8) {
            self.flag(false);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub(super) bytes: Vec<u8>,
    pub(super) bits: u32,
}

fn unit(kind: u8, bits: &Bits) -> Header {
    let mut bytes = vec![0, 0, 0, 1, kind];
    let mut zeros = 0;
    let mut added = 0;
    for byte in &bits.bytes {
        if zeros == 2 && *byte <= 3 {
            bytes.push(3);
            added += 8;
            zeros = 0;
        }
        bytes.push(*byte);
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
    }
    let bits = 40 + bits.used + added;
    Header {
        bytes,
        bits: u32::try_from(bits).expect("invariant: a header is short"),
    }
}

pub(super) const fn level(shape: Shape) -> u32 {
    let blocks = shape.width.div_ceil(MACROBLOCK) * shape.height.div_ceil(MACROBLOCK);
    match blocks {
        0..=8192 => 42,
        8193..=22080 => 50,
        22081..=36864 => 52,
        _ => 62,
    }
}

pub(super) fn sequence(shape: Shape, profile: Profile) -> Header {
    let mut bits = Bits::default();
    let (number, constraints) = match profile {
        Profile::High => (100, 0),
        Profile::Main => (77, 0x40),
        Profile::Baseline => (66, 0xc0),
    };
    bits.put(number, 8);
    bits.put(constraints, 8);
    bits.put(level(shape), 8);
    bits.unsigned(0);
    if profile == Profile::High {
        bits.unsigned(1);
        bits.unsigned(0);
        bits.unsigned(0);
        bits.flag(false);
        bits.flag(false);
    }
    bits.unsigned(FRAME_NUMBER_BITS - 4);
    bits.unsigned(0);
    bits.unsigned(ORDER_BITS - 4);
    bits.unsigned(1);
    bits.flag(false);
    let (wide, tall) = (
        shape.width.div_ceil(MACROBLOCK),
        shape.height.div_ceil(MACROBLOCK),
    );
    bits.unsigned(wide - 1);
    bits.unsigned(tall - 1);
    bits.flag(true);
    bits.flag(true);
    let (right, bottom) = (
        (wide * MACROBLOCK - shape.width) / 2,
        (tall * MACROBLOCK - shape.height) / 2,
    );
    let cropped = right > 0 || bottom > 0;
    bits.flag(cropped);
    if cropped {
        bits.unsigned(0);
        bits.unsigned(right);
        bits.unsigned(0);
        bits.unsigned(bottom);
    }
    bits.flag(true);
    bits.flag(false);
    bits.flag(false);
    bits.flag(true);
    bits.put(5, 3);
    bits.flag(false);
    bits.flag(true);
    bits.put(1, 8);
    bits.put(1, 8);
    bits.put(1, 8);
    bits.flag(false);
    bits.flag(false);
    bits.flag(false);
    bits.flag(false);
    bits.flag(false);
    bits.flag(true);
    bits.flag(true);
    bits.unsigned(0);
    bits.unsigned(0);
    bits.unsigned(12);
    bits.unsigned(12);
    bits.unsigned(0);
    bits.unsigned(1);
    bits.finish();
    unit(0x67, &bits)
}

pub(super) fn picture(profile: Profile) -> Header {
    let mut bits = Bits::default();
    bits.unsigned(0);
    bits.unsigned(0);
    bits.flag(profile != Profile::Baseline);
    bits.flag(false);
    bits.unsigned(0);
    bits.unsigned(0);
    bits.unsigned(0);
    bits.flag(false);
    bits.put(0, 2);
    bits.signed(0);
    bits.signed(0);
    bits.signed(0);
    bits.flag(true);
    bits.flag(false);
    bits.flag(false);
    if profile == Profile::High {
        bits.flag(true);
        bits.flag(false);
        bits.signed(0);
    }
    bits.finish();
    unit(0x68, &bits)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Key { number: u16 },
    Delta { frame: u16 },
}

impl Kind {
    pub(super) const fn frame(self) -> u16 {
        match self {
            Self::Key { .. } => 0,
            Self::Delta { frame } => frame % (1 << FRAME_NUMBER_BITS),
        }
    }

    pub(super) const fn order(self) -> u16 {
        match self {
            Self::Key { .. } => 0,
            Self::Delta { frame } => frame.wrapping_mul(2) % (1 << ORDER_BITS),
        }
    }
}

pub(super) fn slice(kind: Kind, profile: Profile) -> Header {
    let mut bits = Bits::default();
    let key = matches!(kind, Kind::Key { .. });
    bits.unsigned(0);
    bits.unsigned(if key { 7 } else { 5 });
    bits.unsigned(0);
    bits.put(u32::from(kind.frame()), FRAME_NUMBER_BITS);
    if let Kind::Key { number } = kind {
        bits.unsigned(u32::from(number));
    }
    bits.put(u32::from(kind.order()), ORDER_BITS);
    bits.flag(false);
    bits.flag(false);
    if !key {
        bits.flag(false);
        if profile != Profile::Baseline {
            bits.unsigned(0);
        }
    }
    bits.signed(0);
    bits.unsigned(0);
    bits.signed(0);
    bits.signed(0);
    unit(if key { 0x65 } else { 0x61 }, &bits)
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/video/headers.rs"]
mod tests;
