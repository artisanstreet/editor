use super::{EncodeError, rgba};
use aqua_media::decode::{
    animation::{
        AnimationFormat, AnimationFrame, AnimationLoops, FrameStream, frame_stream, reader_frames,
    },
    still::MAX_DETAIL_PIXELS,
};
use image::{DynamicImage, RgbaImage, imageops::FilterType};

const MAX_DURATION: u32 = 0x00ff_ffff;

pub(super) fn encode(bytes: &[u8], edge: u32, limit: usize) -> Result<Vec<u8>, EncodeError> {
    fit_transfer(edge, |edge| {
        let frames = frame_stream(bytes, MAX_DETAIL_PIXELS * 4).map_err(EncodeError::Media)?;
        convert(frames, edge, limit)
    })
}

pub(super) fn encode_reader(
    reader: &mut (impl std::io::BufRead + std::io::Seek),
    format: AnimationFormat,
    edge: u32,
    limit: usize,
) -> Result<Vec<u8>, EncodeError> {
    fit_transfer(edge, |edge| {
        reader.rewind().map_err(EncodeError::Rewind)?;
        let frames = reader_frames(&mut *reader, format, MAX_DETAIL_PIXELS * 4)
            .map_err(EncodeError::Media)?;
        convert(frames, edge, limit)
    })
}

fn fit_transfer(
    mut edge: u32,
    mut attempt: impl FnMut(u32) -> Result<Vec<u8>, EncodeError>,
) -> Result<Vec<u8>, EncodeError> {
    loop {
        match attempt(edge) {
            Err(EncodeError::TooLargeToSend) if edge > 1 => edge /= 2,
            result => return result,
        }
    }
}

fn convert(
    (loops, mut frames): (AnimationLoops, FrameStream<'_>),
    edge: u32,
    limit: usize,
) -> Result<Vec<u8>, EncodeError> {
    let first = frames
        .next()
        .ok_or(EncodeError::NoFrames)?
        .map_err(EncodeError::Media)?;
    let (mut previous, delay) = fitted(first, edge)?;
    let Some(second) = frames.next() else {
        return super::encode(&DynamicImage::ImageRgba8(previous));
    };
    let canvas = previous.dimensions();
    let mut output = header(canvas, loops);
    append(&mut output, &previous, (0, 0), delay, limit)?;
    for frame in std::iter::once(second).chain(frames) {
        let (current, delay) = fitted(frame.map_err(EncodeError::Media)?, edge)?;
        if current.dimensions() != canvas {
            return Err(EncodeError::Canvas {
                canvas,
                frame: current.dimensions(),
            });
        }
        let (x, y, width, height) = changes(&previous, &current);
        let region = image::imageops::crop_imm(&current, x, y, width, height);
        append(&mut output, &region.to_image(), (x, y), delay, limit)?;
        previous = current;
    }
    let length =
        u32::try_from(output.len() - 8).expect("invariant: Forge transfers fit a WebP container");
    output[4..8].copy_from_slice(&length.to_le_bytes());
    Ok(output)
}

fn fitted(frame: AnimationFrame, edge: u32) -> Result<(RgbaImage, u32), EncodeError> {
    let source = rgba(frame.image)?;
    let image = if source.width().max(source.height()) > edge {
        DynamicImage::ImageRgba8(source)
            .resize(edge, edge, FilterType::Triangle)
            .into_rgba8()
    } else {
        source
    };
    let delay = if frame.delay.is_zero() {
        100
    } else {
        u32::try_from(frame.delay.as_millis().max(1)).unwrap_or(u32::MAX)
    };
    Ok((image, delay))
}

fn changes(previous: &RgbaImage, current: &RgbaImage) -> (u32, u32, u32, u32) {
    let (mut left, mut top) = current.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for (y, (before, after)) in previous.rows().zip(current.rows()).enumerate() {
        let mut row = before.zip(after);
        if let Some(start) = row.position(|(a, b)| a != b) {
            let x = u32::try_from(start).expect("invariant: column belongs to the image");
            let y = u32::try_from(y).expect("invariant: row belongs to the image");
            let end = row.rev().position(|(a, b)| a != b).map_or(x + 1, |offset| {
                current.width()
                    - u32::try_from(offset).expect("invariant: offset belongs to the row")
            });
            left = left.min(x & !1);
            top = top.min(y & !1);
            right = right.max(end);
            bottom = y + 1;
        }
    }
    if bottom == 0 {
        (0, 0, 1, 1)
    } else {
        (left, top, right - left, bottom - top)
    }
}

fn push_u24(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes()[..3]);
}

fn header((width, height): (u32, u32), loops: AnimationLoops) -> Vec<u8> {
    let mut output = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
    output.extend_from_slice(&10_u32.to_le_bytes());
    output.extend_from_slice(&[0x12, 0, 0, 0]);
    push_u24(&mut output, width - 1);
    push_u24(&mut output, height - 1);
    output.extend_from_slice(b"ANIM");
    output.extend_from_slice(&6_u32.to_le_bytes());
    output.extend_from_slice(&[0; 4]);
    let count = match loops {
        AnimationLoops::Infinite => 0,
        AnimationLoops::Count(count) => u16::try_from(count.get()).unwrap_or(u16::MAX),
    };
    output.extend_from_slice(&count.to_le_bytes());
    output
}

fn append(
    output: &mut Vec<u8>,
    image: &RgbaImage,
    (x, y): (u32, u32),
    mut delay: u32,
    limit: usize,
) -> Result<(), EncodeError> {
    let (width, height) = image.dimensions();
    let encoded = lossless(image)?;
    let payload = encoded
        .strip_prefix(b"RIFF")
        .and_then(|riff| riff.get(4..))
        .and_then(|webp| webp.strip_prefix(b"WEBP"))
        .filter(|payload| payload.starts_with(b"VP8L"))
        .expect("invariant: the lossless encoder produces a WebP with one VP8L chunk");
    let length =
        u32::try_from(16 + payload.len()).expect("invariant: each display frame fits a WebP chunk");
    while delay > 0 {
        if output.len() + 8 + length as usize > limit {
            return Err(EncodeError::TooLargeToSend);
        }
        let duration = delay.min(MAX_DURATION);
        output.extend_from_slice(b"ANMF");
        output.extend_from_slice(&length.to_le_bytes());
        push_u24(output, x / 2);
        push_u24(output, y / 2);
        push_u24(output, width - 1);
        push_u24(output, height - 1);
        push_u24(output, duration);
        output.push(2);
        output.extend_from_slice(payload);
        delay -= duration;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn lossless(image: &RgbaImage) -> Result<Vec<u8>, EncodeError> {
    let (width, height) = image.dimensions();
    webp::Encoder::from_rgba(image.as_raw(), width, height)
        .encode_advanced(&super::lossless()?)
        .map(|encoded| encoded.to_vec())
        .map_err(|failure| EncodeError::Still {
            width,
            height,
            failure,
        })
}

#[cfg(target_arch = "wasm32")]
fn lossless(image: &RgbaImage) -> Result<Vec<u8>, EncodeError> {
    let mut bytes = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
        .encode(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(EncodeError::BrowserStill)?;
    Ok(bytes)
}
