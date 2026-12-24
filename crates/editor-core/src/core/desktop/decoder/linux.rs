use super::{
    worker::{Machine, Worker},
    yuv::{Planes, to_rgba},
};
use artisan_api::desktop::shared::Extent;
use openh264::formats::YUVSource as _;

#[derive(Debug, thiserror::Error)]
pub(in crate::core::desktop) enum DecodeError {
    #[error("start the H.264 decoder")]
    Start(#[source] openh264::Error),
    #[error("decode a remote video frame")]
    Decode(#[source] openh264::Error),
    #[error("the decoded video frame is smaller than the remote screen")]
    Short,
    #[error("start the video decoder thread")]
    Thread(#[source] std::io::Error),
    #[error("the video decoder stopped")]
    Stopped,
}

struct Software {
    decoder: openh264::decoder::Decoder,
    extent: Extent,
}

pub(super) struct Decoder(Worker);

pub(super) fn available() -> impl Future<Output = bool> {
    std::future::ready(true)
}

impl Decoder {
    pub(super) fn start(extent: Extent) -> Result<Self, DecodeError> {
        Worker::start(move || {
            openh264::decoder::Decoder::new()
                .map(|decoder| Software { decoder, extent })
                .map_err(DecodeError::Start)
        })
        .map(Self)
    }

    pub(super) async fn decode(&self, access_unit: &[u8]) -> Result<Option<Vec<u8>>, DecodeError> {
        self.0.decode(access_unit).await
    }
}

impl Machine for Software {
    fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Vec<u8>>, DecodeError> {
        self.decoder
            .decode(access_unit)
            .map_err(DecodeError::Decode)?
            .map(|frame| {
                let planes = Planes::separate((frame.y(), frame.u(), frame.v()), frame.strides());
                let (width, height) = frame.dimensions();
                let covered =
                    self.extent.width as usize <= width && self.extent.height as usize <= height;
                covered
                    .then(|| to_rgba(&planes, self.extent))
                    .flatten()
                    .ok_or(DecodeError::Short)
            })
            .transpose()
    }
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/platform.rs"]
mod tests;
