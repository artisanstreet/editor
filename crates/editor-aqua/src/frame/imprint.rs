use crate::ui::kit::Radius;
use aqua::images::{DecodedImage, ImageAssetError, ImageAssets};
use aqua_core::{ImageRef, Point, Rect, image::ImageFit};
use aqua_ui::{
    element::{Container, Element, Media},
    style::{Length, Style},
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
pub fn layer(artwork: Artwork, image: ImageRef) -> Element {
    let corner = Radius::Shell
        .style()
        .absolute_at(Some(0.0), Some(0.0), None, None);
    let painting = match artwork {
        Artwork::CherryBlossom => Media::new(image)
            .style(
                corner
                    .width(Length::Pct(56.0))
                    .height(Length::Pct(46.0))
                    .max_width(Length::Px(420.0))
                    .max_height(Length::Px(280.0))
                    .opacity(0.18),
            )
            .fit(ImageFit::Contain)
            .position(Point::new(0.0, 0.0))
            .build(),
        Artwork::Swallows => Media::new(image)
            .style(
                corner
                    .width(Length::Pct(32.0))
                    .height(Length::Pct(27.0))
                    .max_width(Length::Px(270.0))
                    .max_height(Length::Px(166.0))
                    .opacity(0.78),
            )
            .fit(ImageFit::Contain)
            .position(Point::new(0.0, 0.0))
            .build(),
        Artwork::Koi => {
            let fish = |anchor: Style, position: Point, source: Rect| {
                Media::new(image.clone())
                    .style(
                        anchor
                            .width(Length::Pct(22.0))
                            .height(Length::Pct(30.0))
                            .max_width(Length::Px(264.0))
                            .max_height(Length::Px(264.0))
                            .opacity(0.72),
                    )
                    .fit(ImageFit::Contain)
                    .source_rect(source)
                    .position(position)
                    .build()
            };
            Container::new()
                .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
                .child(fish(
                    corner,
                    Point::new(0.0, 0.0),
                    Rect::from_edges(0.0, 0.0, 0.5, 0.5),
                ))
                .child(fish(
                    Radius::Shell
                        .style()
                        .absolute_at(None, None, Some(0.0), Some(0.0)),
                    Point::new(1.0, 1.0),
                    Rect::from_edges(0.5, 0.5, 1.0, 1.0),
                ))
                .build()
        }
        Artwork::Heron | Artwork::Jellyfish => Media::new(image)
            .style(
                Style::new()
                    .absolute_at(None, None, Some(22.0), Some(42.0))
                    .width(Length::Pct(21.0))
                    .height(Length::Pct(70.0))
                    .max_width(Length::Px(300.0))
                    .max_height(Length::Px(620.0))
                    .opacity(0.68),
            )
            .fit(ImageFit::Contain)
            .position(Point::new(1.0, 1.0))
            .build(),
    };
    painting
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
