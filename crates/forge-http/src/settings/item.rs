use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Item {
    Setting {
        key: String,
    },
    DefaultEngine,
    ModelConfig {
        model: String,
    },
    HarnessConfig {
        engine: String,
    },
    ModelGroups {
        engine: String,
    },
    Prompt,
    Server {
        name: String,
    },
    Skill {
        name: String,
    },
    DisabledSkill {
        id: String,
    },
    Memory {
        project: Option<String>,
        name: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Entry<I = Item, V = Value> {
    pub item: I,
    pub value: V,
}

pub(super) type Upload<'a> = Entry<&'a Item, Payload<'a>>;

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum Payload<'a> {
    Buffered(&'a Value),
    Streamed(&'a Value),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EntryError {
    #[error("encode an account setting for compression")]
    Encode(#[source] serde_json::Error),
    #[error("compress an account setting")]
    Compress(#[source] std::io::Error),
    #[error("decompress an account setting")]
    Decompress(#[source] std::io::Error),
    #[error("an account setting is larger than {MAX_ENTRY_BYTES} bytes")]
    TooLarge,
    #[error("an account setting isn't Unicode")]
    Text(#[source] std::string::FromUtf8Error),
}

const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;

impl Item {
    pub(super) fn name(&self) -> String {
        serde_json::to_string(self).expect("invariant: setting names serialize")
    }

    pub(super) fn parse(name: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(name)
    }
}

pub(super) fn fingerprint(value: &Value) -> String {
    measure(value).0
}

pub(super) fn measure(value: &Value) -> (String, Payload<'_>) {
    let (hash, bytes) = crate::json::measure(value);
    let payload = if bytes >= 128 * 1024 {
        Payload::Streamed(value)
    } else {
        Payload::Buffered(value)
    };
    (hash, payload)
}

pub(super) fn compress(entry: &Upload<'_>) -> Result<Vec<u8>, EntryError> {
    match entry.value {
        Payload::Buffered(_) => {
            let text = serde_json::to_vec(entry).expect("invariant: account settings serialize");
            zstd::encode_all(text.as_slice(), 3).map_err(EntryError::Compress)
        }
        Payload::Streamed(_) => {
            let encoder =
                zstd::stream::Encoder::new(Vec::new(), 3).map_err(EntryError::Compress)?;
            let mut output = std::io::BufWriter::with_capacity(1024, encoder);
            serde_json::to_writer(&mut output, entry).map_err(EntryError::Encode)?;
            output
                .into_inner()
                .map_err(|error| EntryError::Compress(error.into_error()))?
                .finish()
                .map_err(EntryError::Compress)
        }
    }
}

pub(super) fn decompress(bytes: &[u8]) -> Result<String, EntryError> {
    use std::io::Read as _;
    let mut text = Vec::new();
    zstd::Decoder::new(bytes)
        .map_err(EntryError::Decompress)?
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut text)
        .map_err(EntryError::Decompress)?;
    if text.len() as u64 > MAX_ENTRY_BYTES {
        return Err(EntryError::TooLarge);
    }
    String::from_utf8(text).map_err(EntryError::Text)
}

#[cfg(test)]
#[path = "../../tests/settings/item.rs"]
mod tests;
