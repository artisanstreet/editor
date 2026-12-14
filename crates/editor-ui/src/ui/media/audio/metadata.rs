use aqua::{ImageAssets, ImageHandle, mailbox::Wake};
use aqua_media::decode::{DecodedImage, Detail, decode_still};
use editor_core::runtime::{AbortOnDropHandle, runtime};
use std::{io::Cursor, sync::Arc, time::Duration};
use symphonia::core::{
    errors::Error,
    formats::FormatOptions,
    io::{MediaSourceStream, MediaSourceStreamOptions},
    meta::{Limit, MetadataOptions, MetadataRevision, StandardVisualKey},
    probe::{Hint, Instantiate},
};
use tokio::sync::oneshot;

const MAX_PICTURE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Default)]
pub(crate) struct Label {
    pub(crate) duration: Option<Duration>,
    pub(crate) artwork: Option<ImageHandle>,
}

struct Metadata {
    duration: Option<Duration>,
    artwork: Option<DecodedImage>,
}

pub(crate) struct Preview(Stage);

enum Stage {
    Reading {
        result: oneshot::Receiver<Result<Metadata, Error>>,
        _worker: AbortOnDropHandle<()>,
    },
    Ready(Label),
}

impl Preview {
    pub(crate) fn start(bytes: Arc<[u8]>, wake: Wake) -> Self {
        let (send, result) = oneshot::channel();
        let worker = runtime().spawn(async move {
            let permit = super::source::media_permit().await;
            let job = runtime().spawn_blocking(move || {
                let _permit = permit;
                read(bytes)
            });
            match job.await {
                Ok(metadata) => {
                    if send.send(metadata).is_ok() {
                        wake();
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "audio metadata reader stopped");
                    drop(send);
                    wake();
                }
            }
        });
        Self(Stage::Reading {
            result,
            _worker: AbortOnDropHandle::new(worker),
        })
    }

    pub(crate) fn label(&mut self, assets: &ImageAssets, waiter: u64) -> Label {
        let result = match &mut self.0 {
            Stage::Ready(label) => return label.clone(),
            Stage::Reading { result, .. } => result.try_recv(),
        };
        let label = match result {
            Err(oneshot::error::TryRecvError::Empty) => return Label::default(),
            Err(oneshot::error::TryRecvError::Closed) => {
                tracing::warn!(waiter, "audio metadata reader stopped");
                Label::default()
            }
            Ok(Err(error)) => {
                tracing::debug!(waiter, %error, "read audio metadata");
                Label::default()
            }
            Ok(Ok(metadata)) => Label {
                duration: metadata.duration,
                artwork: metadata
                    .artwork
                    .and_then(|image| match assets.insert(image) {
                        Ok(handle) => Some(handle),
                        Err(error) => {
                            tracing::debug!(waiter, %error, "register audio artwork");
                            None
                        }
                    }),
            },
        };
        self.0 = Stage::Ready(label.clone());
        label
    }
}

fn id3_chunk(bytes: &[u8]) -> Option<&[u8]> {
    let (header, mut chunks) = bytes.split_first_chunk::<12>()?;
    let len = match (&header[..4], &header[8..]) {
        (b"RIFF", b"WAVE") => u32::from_le_bytes,
        (b"FORM", b"AIFF" | b"AIFC") => u32::from_be_bytes,
        _ => return None,
    };
    while let Some((chunk, data)) = chunks.split_first_chunk::<8>() {
        let size = len(*chunk.last_chunk::<4>()?) as usize;
        if chunk[..4].eq_ignore_ascii_case(b"id3 ") {
            return data.get(..size).filter(|tag| tag.starts_with(b"ID3"));
        }
        chunks = data.get(size.checked_add(size % 2)?..)?;
    }
    None
}

fn read_chunk(tag: &[u8], options: &MetadataOptions) -> Result<MetadataRevision, Error> {
    let mut stream = MediaSourceStream::new(
        Box::new(Cursor::new(tag.to_vec())),
        MediaSourceStreamOptions::default(),
    );
    let Instantiate::Metadata(reader) = symphonia::default::get_probe().next(&mut stream)? else {
        return Err(Error::DecodeError("expected ID3 metadata in audio tag"));
    };
    reader(options).read_all(&mut stream)
}

fn read(bytes: Arc<[u8]>) -> Result<Metadata, Error> {
    let options = MetadataOptions {
        limit_visual_bytes: Limit::Maximum(MAX_PICTURE_BYTES),
        ..MetadataOptions::default()
    };
    let embedded = id3_chunk(&bytes)
        .filter(|tag| tag.len() <= MAX_PICTURE_BYTES)
        .and_then(|tag| match read_chunk(tag, &options) {
            Ok(tags) => Some(tags),
            Err(error) => {
                tracing::debug!(%error, "read embedded audio tag");
                None
            }
        });
    let stream = MediaSourceStream::new(
        Box::new(Cursor::new(bytes)),
        MediaSourceStreamOptions::default(),
    );
    let mut probe = symphonia::default::get_probe().format(
        &Hint::new(),
        stream,
        &FormatOptions {
            enable_gapless: true,
            ..FormatOptions::default()
        },
        &options,
    )?;
    let duration = probe.format.default_track().and_then(|track| {
        let params = &track.codec_params;
        let time = params.time_base?.calc_time(params.n_frames?);
        Some(Duration::from(time)).filter(|duration| !duration.is_zero())
    });
    let container = probe.format.metadata();
    let tags = probe.metadata.get();
    let pictures = container
        .current()
        .into_iter()
        .chain(
            tags.as_ref()
                .and_then(symphonia::core::meta::Metadata::current),
        )
        .chain(embedded.as_ref())
        .flat_map(MetadataRevision::visuals)
        .filter(|picture| !picture.data.is_empty() && picture.data.len() <= MAX_PICTURE_BYTES);
    let front = Some(StandardVisualKey::FrontCover);
    let artwork = pictures
        .clone()
        .filter(|picture| picture.usage == front)
        .chain(pictures.filter(|picture| picture.usage != front))
        .find_map(
            |picture| match decode_still(&picture.data, Detail::SMALLEST, 256 * 256 * 4) {
                Ok(still) => Some(still.image),
                Err(error) => {
                    tracing::debug!(%error, "decode embedded audio artwork");
                    None
                }
            },
        );
    Ok(Metadata { duration, artwork })
}

#[cfg(test)]
#[path = "../../../../tests/ui/media/audio/metadata.rs"]
mod tests;
