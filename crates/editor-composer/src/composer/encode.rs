mod animation;

use aqua_media::decode::{self, Detail, StillFormat};
use image::{DynamicImage, GenericImageView as _};

#[cfg(not(target_arch = "wasm32"))]
const QUALITY: f32 = 85.0;
const LONG_EDGE: u32 = 2576;

#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    #[cfg(target_arch = "wasm32")]
    #[error("encode the image as WebP")]
    BrowserStill(#[source] image::ImageError),
    #[error("read the image header")]
    Header(#[source] std::io::Error),
    #[error("check the PNG animation header")]
    Png(#[source] image::ImageError),
    #[error("The converted animation exceeds the Forge transfer limit")]
    TooLargeToSend,
    #[error("The image format is unsupported")]
    Unsupported,
    #[error("the animation has no frames")]
    NoFrames,
    #[error("read image dimensions")]
    Dimensions(#[source] decode::MediaError),
    #[error("decode the image")]
    Media(#[source] decode::MediaError),
    #[error("decode the image: {width}×{height} pixels do not fill an image")]
    Pixels { width: u32, height: u32 },
    #[error("animation frame size changed from {canvas:?} to {frame:?}")]
    Canvas {
        canvas: (u32, u32),
        frame: (u32, u32),
    },
    #[cfg(not(target_arch = "wasm32"))]
    #[error("initialise the WebP encoder")]
    Encoder,
    #[cfg(not(target_arch = "wasm32"))]
    #[error("encode a {width}×{height} WebP: {failure:?}")]
    Still {
        width: u32,
        height: u32,
        failure: webp::WebPEncodingError,
    },
}

pub fn to_webp(bytes: &[u8]) -> Result<Vec<u8>, EncodeError> {
    let format = decode::still::sniff(bytes).ok_or(EncodeError::Unsupported)?;
    let (width, height) = decode::still::dimensions(bytes).map_err(EncodeError::Dimensions)?;
    let long_edge = width.max(height);
    if format == StillFormat::WebP
        && long_edge <= LONG_EDGE
        && bytes.len() <= artisan_api::TUNNEL_BODY_MAX_BYTES
    {
        decode::decode_still(
            bytes,
            Detail::SMALLEST,
            decode::still::MAX_DETAIL_PIXELS * 4,
        )
        .map_err(EncodeError::Media)?;
        return Ok(bytes.to_vec());
    }
    if decode::animation::is_animated(bytes) {
        return animation::encode(
            bytes,
            long_edge.min(LONG_EDGE),
            artisan_api::TUNNEL_BODY_MAX_BYTES,
        );
    }
    encode(&without_opaque_alpha(DynamicImage::ImageRgba8(pixels(
        bytes, LONG_EDGE,
    )?)))
}

pub(super) fn large_still(
    reader: &mut (impl std::io::BufRead + std::io::Seek),
) -> Result<Option<Vec<u8>>, EncodeError> {
    let mut header = [0; 32];
    reader
        .read_exact(&mut header)
        .map_err(EncodeError::Header)?;
    reader.rewind().map_err(EncodeError::Header)?;
    let format = decode::still::sniff(&header).ok_or(EncodeError::Unsupported)?;
    let stream = match format {
        StillFormat::Bmp | StillFormat::Jpeg | StillFormat::Tiff | StillFormat::Ico => true,
        StillFormat::WebP => !decode::animation::is_animated(&header),
        StillFormat::Png => {
            let animated = image::codecs::png::PngDecoder::new(&mut *reader)
                .and_then(|decoder| decoder.is_apng())
                .map_err(EncodeError::Png)?;
            reader.rewind().map_err(EncodeError::Header)?;
            !animated
        }
        StillFormat::Gif | StillFormat::Heic | StillFormat::Avif => false,
    };
    if !stream {
        return Ok(None);
    }
    let still = decode::still::decode_still_reader(
        reader,
        format,
        Detail::at_most(LONG_EDGE),
        u64::from(LONG_EDGE).pow(2) * 4,
    )
    .map_err(EncodeError::Media)?;
    encode(&without_opaque_alpha(DynamicImage::ImageRgba8(rgba(
        still.image,
    )?)))
    .map(Some)
}

fn pixels(bytes: &[u8], long_edge: u32) -> Result<image::RgbaImage, EncodeError> {
    let still = decode::decode_still(
        bytes,
        Detail::at_most(long_edge),
        u64::from(long_edge).pow(2) * 4,
    )
    .map_err(EncodeError::Media)?;
    rgba(still.image)
}

fn rgba(image: decode::DecodedImage) -> Result<image::RgbaImage, EncodeError> {
    let (width, height) = (image.width(), image.height());
    image::RgbaImage::from_raw(width, height, image.into_pixels())
        .ok_or(EncodeError::Pixels { width, height })
}

pub fn clipboard(bytes: &[u8]) -> Result<aqua_ui::input::PasteImage, EncodeError> {
    decode::still::dimensions(bytes).map_err(EncodeError::Dimensions)?;
    let image = pixels(bytes, 256)?;
    let (width, height) = image.dimensions();
    let preview =
        aqua_ui::input::PasteImage::new(width as usize, height as usize, image.into_raw().into())
            .ok_or(EncodeError::Pixels { width, height })?;
    Ok(preview.with_encoded(bytes.into()))
}

pub fn placeholder(bytes: &[u8]) -> Result<image::RgbaImage, EncodeError> {
    let preview = pixels(bytes, 144)?;
    if preview.width().max(preview.height()) < 144 {
        return Ok(DynamicImage::ImageRgba8(preview)
            .thumbnail(144, 144)
            .into_rgba8());
    }
    Ok(preview)
}

fn without_opaque_alpha(image: DynamicImage) -> DynamicImage {
    let opaque = image
        .as_rgba8()
        .is_some_and(|rgba| rgba.pixels().all(|pixel| pixel.0[3] == u8::MAX));
    if opaque {
        DynamicImage::ImageRgb8(image.into_rgb8())
    } else {
        image
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn lossy() -> Result<webp::WebPConfig, EncodeError> {
    let mut config = webp::WebPConfig::new().map_err(|()| EncodeError::Encoder)?;
    config.quality = QUALITY;
    config.method = 2;
    Ok(config)
}

#[cfg(not(target_arch = "wasm32"))]
fn lossless() -> Result<webp::WebPConfig, EncodeError> {
    let mut config = webp::WebPConfig::new().map_err(|()| EncodeError::Encoder)?;
    config.lossless = 1;
    config.quality = 0.0;
    config.method = 0;
    Ok(config)
}

#[cfg(not(target_arch = "wasm32"))]
fn encode(image: &DynamicImage) -> Result<Vec<u8>, EncodeError> {
    let (width, height) = image.dimensions();
    let pixels;
    let encoder = if image.color().has_alpha() {
        pixels = image.to_rgba8().into_raw();
        webp::Encoder::from_rgba(&pixels, width, height)
    } else {
        pixels = image.to_rgb8().into_raw();
        webp::Encoder::from_rgb(&pixels, width, height)
    };
    let (lossy, lossless) = (lossy()?, lossless()?);
    let (lossy, lossless) = std::thread::scope(|scope| {
        let lossless = scope.spawn(|| encoder.encode_advanced(&lossless).map(|webp| webp.to_vec()));
        let lossy = encoder.encode_advanced(&lossy).map(|webp| webp.to_vec());
        (
            lossy,
            lossless
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        )
    });
    let lossy = lossy.map_err(|failure| EncodeError::Still {
        width,
        height,
        failure,
    })?;
    Ok(match lossless {
        Ok(lossless) if lossless.len() < lossy.len() => lossless,
        Ok(_) => lossy,
        Err(failure) => {
            tracing::debug!(
                width,
                height,
                ?failure,
                "lossless WebP failed; keeping the lossy encoding"
            );
            lossy
        }
    })
}

#[cfg(test)]
#[path = "../../tests/composer/encode.rs"]
mod tests;

#[cfg(target_arch = "wasm32")]
fn encode(image: &DynamicImage) -> Result<Vec<u8>, EncodeError> {
    let (width, height) = image.dimensions();
    let mut bytes = Vec::new();
    let pixels = image.to_rgba8();
    image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
        .encode(
            pixels.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(EncodeError::BrowserStill)?;
    Ok(bytes)
}
