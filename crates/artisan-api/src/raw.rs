use crate::tunnel::{CHUNK_RAW_BYTES, chunk_count};

pub const RAW_QUERY: &str = "raw=1";
const ANSWER: u8 = 0x02;
const PART: u8 = 0x03;
const PART_HEADER: usize = 25;

#[must_use]
pub fn raw_answer(id: &str, body: &[u8]) -> Vec<u8> {
    let length = u8::try_from(id.len()).expect("invariant: a tunneled call has a short id");
    let mut bytes = Vec::with_capacity(2 + id.len() + body.len());
    bytes.extend([ANSWER, length]);
    bytes.extend(id.as_bytes());
    bytes.extend(body);
    bytes
}

#[must_use]
pub fn is_raw_answer(bytes: &[u8]) -> bool {
    bytes.first() == Some(&ANSWER)
}

#[must_use]
pub fn read_raw_answer(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let (&[ANSWER, length], rest) = bytes.split_first_chunk::<2>()? else {
        return None;
    };
    let (id, body) = rest.split_at_checked(usize::from(length))?;
    match std::str::from_utf8(id) {
        Ok(id) => Some((id, body)),
        Err(error) => {
            tracing::debug!(%error, "read the id of a raw answer");
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawPart<'a> {
    pub(crate) transfer: u64,
    pub(crate) index: u32,
    pub(crate) total: u32,
    pub(crate) total_bytes: u64,
    pub(crate) bytes: &'a [u8],
}

impl<'a> RawPart<'a> {
    pub fn split(transfer: u64, bytes: &'a [u8]) -> impl Iterator<Item = Self> {
        let total = u32::try_from(chunk_count(bytes.len()))
            .expect("invariant: the tunnel limits how many parts an answer has");
        (0..total)
            .zip(bytes.chunks(CHUNK_RAW_BYTES))
            .map(move |(index, part)| Self {
                transfer,
                index,
                total,
                total_bytes: bytes.len() as u64,
                bytes: part,
            })
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut wire = Vec::with_capacity(PART_HEADER + self.bytes.len());
        wire.push(PART);
        wire.extend(self.transfer.to_le_bytes());
        wire.extend(self.index.to_le_bytes());
        wire.extend(self.total.to_le_bytes());
        wire.extend(self.total_bytes.to_le_bytes());
        wire.extend(self.bytes);
        wire
    }

    #[must_use]
    pub fn read(wire: &'a [u8]) -> Option<Self> {
        let (&[PART], rest) = wire.split_first_chunk::<1>()? else {
            return None;
        };
        let (transfer, rest) = rest.split_first_chunk()?;
        let (index, rest) = rest.split_first_chunk()?;
        let (total, rest) = rest.split_first_chunk()?;
        let (total_bytes, bytes) = rest.split_first_chunk()?;
        Some(Self {
            transfer: u64::from_le_bytes(*transfer),
            index: u32::from_le_bytes(*index),
            total: u32::from_le_bytes(*total),
            total_bytes: u64::from_le_bytes(*total_bytes),
            bytes,
        })
    }
}

#[cfg(test)]
#[path = "../tests/raw.rs"]
mod tests;
