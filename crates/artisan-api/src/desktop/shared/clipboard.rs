use super::envelope::Blob;
use serde::{Deserialize, Serialize};

pub const TEXT_LIMIT: usize = 1024 * 1024;
pub const IMAGE_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("clipboard text is {bytes} bytes, more than 1 MB")]
pub struct TextTooLarge {
    bytes: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ClipboardText(String);

impl ClipboardText {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ClipboardText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClipboardText({} bytes)", self.0.len())
    }
}

impl TryFrom<String> for ClipboardText {
    type Error = TextTooLarge;

    fn try_from(text: String) -> Result<Self, TextTooLarge> {
        if text.len() > TEXT_LIMIT {
            return Err(TextTooLarge { bytes: text.len() });
        }
        Ok(Self(text))
    }
}

impl From<ClipboardText> for String {
    fn from(text: ClipboardText) -> Self {
        text.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipboardContent {
    Text(ClipboardText),
    Png(Blob),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipboardCommand {
    Read,
    Write(ClipboardContent),
}
