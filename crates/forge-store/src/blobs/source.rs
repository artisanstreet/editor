use super::{BlobFailure, MAX_BLOB_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, Result, encode_image};
use artisan_api::Edge;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};
use std::fs::File;
use std::io::{BufReader, Read as _, Seek as _};

#[derive(Clone, Copy, Debug)]
pub enum ImageTarget {
    ProjectIcon,
    Generated,
    Attached,
}

impl ImageTarget {
    fn extent(self, width: u32, height: u32) -> (u32, u32) {
        let long = width.max(height);
        let short = width.min(height);
        let edge = match self {
            Self::ProjectIcon => Edge::SMALLEST.pixels(),
            Self::Generated | Self::Attached => {
                let bound = (MAX_IMAGE_PIXELS * u64::from(long) / u64::from(short)).isqrt();
                u32::try_from(bound.min(u64::from(MAX_IMAGE_SIDE)))
                    .expect("invariant: an image edge fits in u32")
            }
        };
        if long <= edge {
            return (width, height);
        }
        let fitted = ((u64::from(short) * u64::from(edge) + u64::from(long / 2)) / u64::from(long))
            .clamp(1, MAX_IMAGE_PIXELS / u64::from(edge));
        let fitted = u32::try_from(fitted).expect("invariant: the short edge fits in u32");
        if width >= height {
            (edge, fitted)
        } else {
            (fitted, edge)
        }
    }
}

pub(super) fn convert(file: File, target: ImageTarget) -> Result<Vec<u8>> {
    let read = |source| BlobFailure::Image(image::ImageError::IoError(source));
    let size = file.metadata().map_err(read)?.len();
    let mut input = BufReader::new(file);
    let reader = ImageReader::new(&mut input)
        .with_guessed_format()
        .map_err(read)?;
    let webp = reader.format() == Some(ImageFormat::WebP);
    let mut decoder = reader.into_decoder().map_err(BlobFailure::Image)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(BlobFailure::Image(image::ImageError::IoError(
            std::io::ErrorKind::InvalidData.into(),
        )));
    }
    if webp && size <= MAX_BLOB_BYTES as u64 && target.extent(width, height) == (width, height) {
        drop(decoder);
        input.rewind().map_err(read)?;
        let mut bytes = Vec::new();
        input.take(size).read_to_end(&mut bytes).map_err(read)?;
        if bytes.len() as u64 != size {
            return Err(read(std::io::ErrorKind::UnexpectedEof.into()));
        }
        return Ok(bytes);
    }
    let mut limits = image::Limits::default();
    limits
        .reserve(decoder.total_bytes())
        .map_err(BlobFailure::Image)?;
    decoder.set_limits(limits).map_err(BlobFailure::Image)?;
    let orientation = decoder.orientation().map_err(BlobFailure::Image)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(BlobFailure::Image)?;
    image.apply_orientation(orientation);
    let extent = target.extent(image.width(), image.height());
    if extent != (image.width(), image.height()) {
        image = image.thumbnail_exact(extent.0, extent.1);
    }
    encode_image(image)
}
