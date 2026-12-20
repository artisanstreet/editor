use crate::ui::kit::Radius;
use aqua::images::{DecodedImage, ImageAssetError, ImageAssets};
use aqua_core::{ImageRef, Point, image::ImageFit};
use aqua_ui::{
    element::{Element, Media},
    style::Length,
};
use editor_core::Artwork;

#[derive(Debug, thiserror::Error)]
#[error("upload the {artwork:?} artwork")]
pub struct ImprintError {
    artwork: Artwork,
    #[source]
    source: ImageAssetError,
}

#[must_use]
pub fn layer(image: ImageRef) -> Element {
    Media::new(image)
        .style(
            Radius::Shell
                .style()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .width(Length::Pct(56.0))
                .height(Length::Pct(46.0))
                .max_width(Length::Px(420.0))
                .max_height(Length::Px(280.0))
                .opacity(0.18),
        )
        .fit(ImageFit::Contain)
        .position(Point::new(0.0, 0.0))
        .build()
        .with_key("artisan-displayed-artwork")
        .exclude_from_hit_testing()
        .aria_hidden()
}

pub(crate) fn load(assets: &ImageAssets, artwork: Artwork) -> Result<ImageRef, ImprintError> {
    let pixels = image::load_from_memory(crate::ui::artwork::picture(artwork))
        .unwrap_or_else(|error| {
            unreachable!("invariant: the bundled {artwork:?} artwork decodes: {error}")
        })
        .into_rgba8();
    let (width, height) = pixels.dimensions();
    let decoded = DecodedImage::from_rgba(width, height, pixels.into_raw())
        .expect("invariant: decoded artwork holds one RGBA pixel per pixel");
    assets
        .insert(decoded)
        .map(ImageRef::from)
        .map_err(|source| ImprintError { artwork, source })
}
