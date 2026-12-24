use artisan_api::desktop::shared::{
    Blob, ClipboardContent, ClipboardFailure, ClipboardText, Envelope, IMAGE_LIMIT,
};

#[derive(Clone, PartialEq, Eq)]
pub enum ClipboardItem {
    Text(ClipboardText),
    Png(Vec<u8>),
}

impl ClipboardItem {
    pub(super) fn receive<T>(
        content: ClipboardContent,
        envelope: &Envelope<T>,
    ) -> Result<Self, ClipboardFailure> {
        match content {
            ClipboardContent::Text(text) => Ok(Self::Text(text)),
            ClipboardContent::Png(blob) => match envelope.bytes(blob) {
                Ok(png) if png.len() > IMAGE_LIMIT => Err(ClipboardFailure::TooLarge),
                Ok(png) => Ok(Self::Png(png.to_vec())),
                Err(error) => {
                    tracing::warn!(%error, "read a clipboard image");
                    Err(ClipboardFailure::Failed)
                }
            },
        }
    }

    pub(super) fn send(self, attach: impl FnOnce(Vec<u8>) -> Blob) -> ClipboardContent {
        match self {
            Self::Text(text) => ClipboardContent::Text(text),
            Self::Png(png) => ClipboardContent::Png(attach(png)),
        }
    }
}

impl std::fmt::Debug for ClipboardItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => text.fmt(f),
            Self::Png(png) => write!(f, "Png({} bytes)", png.len()),
        }
    }
}
