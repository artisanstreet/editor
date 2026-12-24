use image::{
    DynamicImage, ImageDecoder, ImageEncoder as _, ImageError, Limits, RgbaImage,
    codecs::{
        bmp::BmpDecoder,
        png::{PngDecoder, PngEncoder},
    },
};
use std::{borrow::Cow, io::Cursor};

const LONGEST_SIDE: u32 = 16_384;
const MOST_MEMORY: u64 = 512 * 1024 * 1024;
const HEADER: usize = 124;
const SRGB: u32 = 0x7352_4742;
const WITH_MASKS: u32 = 3;
const V4_HEADER: usize = 108;
const COMPRESSION: usize = 16;
const MASKS: std::ops::Range<usize> = 40..52;

#[derive(Debug, thiserror::Error)]
pub(super) enum PictureError {
    #[error("read a copied picture")]
    Read(#[source] ImageError),
    #[error("store a copied picture")]
    Write(#[source] ImageError),
    #[error("a copied picture measures {width} by {height}")]
    Size { width: u32, height: u32 },
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(LONGEST_SIDE);
    limits.max_image_height = Some(LONGEST_SIDE);
    limits.max_alloc = Some(MOST_MEMORY);
    limits
}

fn pixels(mut decoder: impl ImageDecoder) -> Result<RgbaImage, PictureError> {
    decoder.set_limits(limits()).map_err(PictureError::Read)?;
    DynamicImage::from_decoder(decoder)
        .map(DynamicImage::into_rgba8)
        .map_err(PictureError::Read)
}

pub(super) fn check(png: &[u8]) -> Result<(), PictureError> {
    let decoder =
        PngDecoder::with_limits(Cursor::new(png), limits()).map_err(PictureError::Read)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(PictureError::Size { width, height });
    }
    Ok(())
}

fn number(bitmap: &[u8], at: usize) -> Option<u32> {
    let bytes = bitmap.get(at..at + 4)?;
    Some(u32::from_le_bytes(
        bytes
            .try_into()
            .expect("invariant: four bytes make a number"),
    ))
}

fn with_repeated_masks(bitmap: &[u8]) -> Cow<'_, [u8]> {
    let masked = number(bitmap, COMPRESSION) == Some(WITH_MASKS);
    let header = [V4_HEADER, HEADER].into_iter().find(|size| {
        number(bitmap, 0).is_some_and(|found| usize::try_from(found) == Ok(*size))
            && bitmap.len() >= *size
    });
    match header {
        Some(header) if masked && !bitmap[header..].starts_with(&bitmap[MASKS]) => {
            Cow::Owned([&bitmap[..header], &bitmap[MASKS], &bitmap[header..]].concat())
        }
        Some(_) | None => Cow::Borrowed(bitmap),
    }
}

pub(super) fn from_bitmap(bitmap: &[u8]) -> Result<Vec<u8>, PictureError> {
    let bitmap = with_repeated_masks(bitmap);
    let decoder =
        BmpDecoder::new_without_file_header(Cursor::new(&*bitmap)).map_err(PictureError::Read)?;
    let mut picture = pixels(decoder)?;
    if picture.pixels().all(|pixel| pixel.0[3] == 0) {
        for pixel in picture.pixels_mut() {
            pixel.0[3] = 255;
        }
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            picture.as_raw(),
            picture.width(),
            picture.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(PictureError::Write)?;
    Ok(png)
}

fn header(width: u32, height: u32) -> Vec<u8> {
    let bytes = width * height * 4;
    let numbers: [&[u32]; 4] = [
        &[124, width, height],
        &[1 | 32 << 16, WITH_MASKS, bytes, 0, 0, 0, 0],
        &[0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000, SRGB],
        &[0; 16],
    ];
    let header: Vec<u8> = numbers
        .concat()
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    assert_eq!(
        header.len(),
        HEADER,
        "invariant: a bitmap header has a fixed length"
    );
    header
}

pub(super) fn to_bitmap(png: &[u8]) -> Result<Vec<u8>, PictureError> {
    let decoder =
        PngDecoder::with_limits(Cursor::new(png), limits()).map_err(PictureError::Read)?;
    let picture = pixels(decoder)?;
    let (width, height) = picture.dimensions();
    if width == 0 || height == 0 {
        return Err(PictureError::Size { width, height });
    }
    let mut bitmap = header(width, height);
    bitmap.reserve(picture.as_raw().len());
    for row in picture.as_raw().chunks_exact(width as usize * 4).rev() {
        for [red, green, blue, alpha] in row.as_chunks::<4>().0 {
            bitmap.extend_from_slice(&[*blue, *green, *red, *alpha]);
        }
    }
    Ok(bitmap)
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/picture.rs"]
mod tests;
