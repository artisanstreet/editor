use super::annex_b::AccessUnit;
use std::borrow::Cow;

const HIGH_PROFILES: [u32; 13] = [44, 83, 86, 100, 110, 118, 122, 128, 134, 135, 138, 139, 244];
const EXTENDED_ASPECT: u32 = 255;
const MOST_ORDER_OFFSETS: u32 = 255;
const MOST_SCHEDULES: u32 = 31;
const ABSENT_DETAILS: u32 = 8;
const BYTES_PER_PICTURE_LIMIT: u32 = 2;
const BITS_PER_BLOCK_LIMIT: u32 = 1;
const MOTION_RANGE: u32 = 16;

pub(super) fn shown_at_once(stream: &[u8]) -> Cow<'_, [u8]> {
    let unit = AccessUnit::split(stream);
    let Some(parameters) = unit.parameters() else {
        return Cow::Borrowed(stream);
    };
    let Some(sequence) = in_order(&parameters.sequence) else {
        tracing::debug!("the remote video describes itself in a way that cannot be read");
        return Cow::Borrowed(stream);
    };
    Cow::Owned(unit.with_sequence(&sequence))
}

enum Details {
    Absent { at: usize },
    Present { until: usize },
}

struct Layout {
    references: u32,
    details: Details,
}

fn in_order(sequence: &[u8]) -> Option<Vec<u8>> {
    let (header, escaped) = sequence.split_first()?;
    let bytes = unescaped(escaped);
    let layout = layout(&mut Reader {
        bytes: &bytes,
        at: 0,
    })?;
    let mut writer = Writer::default();
    let mut source = Reader {
        bytes: &bytes,
        at: 0,
    };
    let copied = match layout.details {
        Details::Absent { at } => at,
        Details::Present { until } => until,
    };
    for _ in 0..copied {
        writer.bit(source.bit()?);
    }
    if matches!(layout.details, Details::Absent { .. }) {
        writer.bit(true);
        writer.bits(0, ABSENT_DETAILS);
    }
    writer.bit(true);
    writer.bit(true);
    writer.number(BYTES_PER_PICTURE_LIMIT);
    writer.number(BITS_PER_BLOCK_LIMIT);
    writer.number(MOTION_RANGE);
    writer.number(MOTION_RANGE);
    writer.number(0);
    writer.number(layout.references);
    writer.bit(true);
    Some(escaped_unit(*header, &writer.bytes))
}

fn layout(reader: &mut Reader<'_>) -> Option<Layout> {
    let profile = reader.bits(8)?;
    reader.skip(16)?;
    reader.number()?;
    if HIGH_PROFILES.contains(&profile) {
        let chroma = reader.number()?;
        if chroma == 3 {
            reader.skip(1)?;
        }
        reader.number()?;
        reader.number()?;
        reader.skip(1)?;
        if reader.bit()? {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if reader.bit()? {
                    skip_scaling(reader, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    reader.number()?;
    match reader.number()? {
        0 => {
            reader.number()?;
        }
        1 => {
            reader.skip(1)?;
            reader.number()?;
            reader.number()?;
            let offsets = reader
                .number()
                .filter(|count| *count <= MOST_ORDER_OFFSETS)?;
            for _ in 0..offsets {
                reader.number()?;
            }
        }
        2 => {}
        _ => return None,
    }
    let references = reader.number()?;
    reader.skip(1)?;
    reader.number()?;
    reader.number()?;
    if !reader.bit()? {
        reader.skip(1)?;
    }
    reader.skip(1)?;
    if reader.bit()? {
        for _ in 0..4 {
            reader.number()?;
        }
    }
    let at = reader.at;
    let details = if reader.bit()? {
        skip_details(reader)?;
        Details::Present { until: reader.at }
    } else {
        Details::Absent { at }
    };
    Some(Layout {
        references,
        details,
    })
}

fn skip_scaling(reader: &mut Reader<'_>, size: usize) -> Option<()> {
    let (mut last, mut next) = (8_i64, 8_i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + reader.signed()?).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

fn skip_details(reader: &mut Reader<'_>) -> Option<()> {
    if reader.bit()? && reader.bits(8)? == EXTENDED_ASPECT {
        reader.skip(32)?;
    }
    if reader.bit()? {
        reader.skip(1)?;
    }
    if reader.bit()? {
        reader.skip(4)?;
        if reader.bit()? {
            reader.skip(24)?;
        }
    }
    if reader.bit()? {
        reader.number()?;
        reader.number()?;
    }
    if reader.bit()? {
        reader.skip(65)?;
    }
    let network = reader.bit()?;
    if network {
        skip_schedules(reader)?;
    }
    let video = reader.bit()?;
    if video {
        skip_schedules(reader)?;
    }
    if network || video {
        reader.skip(1)?;
    }
    reader.skip(1)
}

fn skip_schedules(reader: &mut Reader<'_>) -> Option<()> {
    let last = reader.number().filter(|last| *last <= MOST_SCHEDULES)?;
    reader.skip(8)?;
    for _ in 0..=last {
        reader.number()?;
        reader.number()?;
        reader.skip(1)?;
    }
    reader.skip(20)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn bit(&mut self) -> Option<bool> {
        let byte = self.bytes.get(self.at / 8)?;
        let bit = byte >> (7 - self.at % 8) & 1 == 1;
        self.at += 1;
        Some(bit)
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value, _| Some(value << 1 | u32::from(self.bit()?)))
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.at += count;
        (self.at <= self.bytes.len() * 8).then_some(())
    }

    fn number(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.bit()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.bits(zeros)?)
    }

    fn signed(&mut self) -> Option<i64> {
        let number = i64::from(self.number()?);
        Some(if number % 2 == 0 {
            -number / 2
        } else {
            number / 2 + 1
        })
    }
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    used: usize,
}

impl Writer {
    fn bit(&mut self, bit: bool) {
        if self.used.is_multiple_of(8) {
            self.bytes.push(0);
        }
        let last = self
            .bytes
            .last_mut()
            .expect("invariant: a byte was just made for this bit");
        *last |= u8::from(bit) << (7 - self.used % 8);
        self.used += 1;
    }

    fn bits(&mut self, value: u32, count: u32) {
        for place in (0..count).rev() {
            self.bit(value >> place & 1 == 1);
        }
    }

    fn number(&mut self, value: u32) {
        let coded = value + 1;
        let length = coded.ilog2();
        self.bits(0, length);
        self.bits(coded, length + 1);
    }
}

fn unescaped(bytes: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(bytes.len());
    let mut zeros = 0;
    for byte in bytes {
        if zeros >= 2 && *byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        plain.push(*byte);
    }
    plain
}

fn escaped_unit(header: u8, bytes: &[u8]) -> Vec<u8> {
    let mut unit = vec![header];
    let mut zeros = 0;
    for byte in bytes {
        if zeros >= 2 && *byte <= 3 {
            unit.push(3);
            zeros = 0;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        unit.push(*byte);
    }
    unit
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/ordering.rs"]
mod tests;
