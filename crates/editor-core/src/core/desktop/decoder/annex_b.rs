const SEQUENCE_PARAMETERS: u8 = 7;
const PICTURE_PARAMETERS: u8 = 8;
#[cfg(any(target_vendor = "apple", test))]
const DELIMITER: u8 = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Parameters {
    pub sequence: Vec<u8>,
    pub picture: Vec<u8>,
}

pub(super) struct AccessUnit<'a> {
    units: Vec<&'a [u8]>,
}

const fn kind(unit: &[u8]) -> u8 {
    unit[0] & 0x1f
}

impl<'a> AccessUnit<'a> {
    pub(super) fn split(stream: &'a [u8]) -> Self {
        let mut starts = Vec::new();
        let mut at = 0;
        while at + 3 <= stream.len() {
            if stream[at..at + 3] == [0, 0, 1] {
                starts.push(at);
                at += 3;
            } else {
                at += 1;
            }
        }
        let ends = starts.iter().skip(1).copied().chain([stream.len()]);
        let units = starts
            .iter()
            .zip(ends)
            .map(|(start, end)| {
                let unit = &stream[start + 3..end];
                let trailing = unit.iter().rev().take_while(|byte| **byte == 0).count();
                &unit[..unit.len() - trailing]
            })
            .filter(|unit| !unit.is_empty())
            .collect();
        Self { units }
    }

    pub(super) fn parameters(&self) -> Option<Parameters> {
        let find = |wanted| {
            self.units
                .iter()
                .find(|unit| kind(unit) == wanted)
                .map(|unit| unit.to_vec())
        };
        Some(Parameters {
            sequence: find(SEQUENCE_PARAMETERS).filter(|sequence| sequence.len() >= 4)?,
            picture: find(PICTURE_PARAMETERS)?,
        })
    }

    #[cfg(any(windows, target_arch = "wasm32", test))]
    pub(super) fn with_sequence(&self, sequence: &[u8]) -> Vec<u8> {
        self.units.iter().fold(Vec::new(), |mut stream, unit| {
            stream.extend([0, 0, 0, 1]);
            stream.extend_from_slice(match kind(unit) {
                SEQUENCE_PARAMETERS => sequence,
                _ => unit,
            });
            stream
        })
    }

    #[cfg(any(target_vendor = "apple", test))]
    pub(super) fn length_prefixed(&self) -> Vec<u8> {
        let mut sample = Vec::new();
        for unit in self.units.iter().filter(|unit| {
            !matches!(
                kind(unit),
                SEQUENCE_PARAMETERS | PICTURE_PARAMETERS | DELIMITER
            )
        }) {
            let length =
                u32::try_from(unit.len()).expect("invariant: a remote video unit is under 64 MB");
            sample.extend(length.to_be_bytes());
            sample.extend_from_slice(unit);
        }
        sample
    }
}

#[cfg(any(target_arch = "wasm32", test))]
impl Parameters {
    pub(super) fn codec(&self) -> String {
        format!("avc1.{}", hex(&self.sequence[1..4]))
    }
}

#[cfg(any(target_arch = "wasm32", test))]
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").expect("invariant: writing to a string succeeds");
        text
    })
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/annex_b.rs"]
mod tests;
