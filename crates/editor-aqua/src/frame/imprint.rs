pub mod engraving;

use crate::ui::kit::Radius;
use crate::ui::theme::ThemeMode;
use aqua::images::{DecodedImage, ImageAssetError, ImageAssets, ImageHandle};
use aqua_core::{ImageRef, image::ImageFit};
use aqua_ui::element::{Container, Element, Media};
use aqua_ui::style::Length;
use editor_core::Artwork;
use engraving::{Canvas, Picture};
use image::ImageEncoder as _;
use std::sync::{Arc, mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub(crate) artwork: Artwork,
    pub(crate) canvas: Canvas,
    pub(crate) mode: ThemeMode,
}

struct Rendered {
    wanted: Wanted,
    width: u32,
    height: u32,
    png: Vec<u8>,
}

enum Work {
    Idle,
    Rendering(mpsc::Receiver<Rendered>),
}

struct Shown {
    wanted: Wanted,
    image: Arc<ImageHandle>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImprintError {
    #[error("start the worker that engraves {artwork:?} at {width}x{height}")]
    Spawn {
        artwork: Artwork,
        width: u32,
        height: u32,
        #[source]
        source: std::io::Error,
    },
    #[error("upload the {artwork:?} thumbnail")]
    Thumbnail {
        artwork: Artwork,
        #[source]
        source: ImageAssetError,
    },
    #[error("upload the engraved {artwork:?} at {width}x{height}")]
    Upload {
        artwork: Artwork,
        width: u32,
        height: u32,
        #[source]
        source: ImageAssetError,
    },
}

pub struct Imprint {
    wanted: Option<Wanted>,
    work: Work,
    shown: Option<Shown>,
}

impl std::fmt::Debug for Imprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Imprint")
            .field("wanted", &self.wanted)
            .field("rendering", &self.rendering())
            .finish_non_exhaustive()
    }
}

impl Default for Imprint {
    fn default() -> Self {
        Self {
            wanted: None,
            work: Work::Idle,
            shown: None,
        }
    }
}

impl Imprint {
    #[must_use]
    pub(crate) fn image(&self) -> Option<Arc<ImageHandle>> {
        self.shown.as_ref().map(|shown| Arc::clone(&shown.image))
    }

    #[must_use]
    pub(crate) const fn rendering(&self) -> bool {
        matches!(self.work, Work::Rendering(_))
    }

    pub(crate) fn want(&mut self, wanted: Option<Wanted>) -> Result<bool, ImprintError> {
        self.wanted = wanted;
        let Some(wanted) = wanted else {
            return Ok(self.shown.take().is_some());
        };
        if self.rendering()
            || self
                .shown
                .as_ref()
                .is_some_and(|shown| shown.wanted == wanted)
        {
            return Ok(false);
        }
        self.start(wanted)?;
        Ok(false)
    }

    pub(crate) fn poll(&mut self, assets: &ImageAssets) -> Result<bool, ImprintError> {
        let Work::Rendering(done) = &self.work else {
            return Ok(false);
        };
        let rendered = match done.try_recv() {
            Ok(rendered) => rendered,
            Err(mpsc::TryRecvError::Empty) => return Ok(false),
            Err(mpsc::TryRecvError::Disconnected) => {
                unreachable!("invariant: the imprint worker sends its engraving before it ends")
            }
        };
        self.work = Work::Idle;
        let changed = if self.wanted == Some(rendered.wanted) {
            self.show(
                rendered.wanted,
                rendered.width,
                rendered.height,
                rendered.png,
                assets,
            )?;
            true
        } else {
            false
        };
        match self.wanted {
            Some(wanted)
                if self
                    .shown
                    .as_ref()
                    .is_none_or(|shown| shown.wanted != wanted) =>
            {
                self.start(wanted)?;
            }
            Some(_) | None => {}
        }
        Ok(changed)
    }

    fn show(
        &mut self,
        wanted: Wanted,
        width: u32,
        height: u32,
        png: Vec<u8>,
        assets: &ImageAssets,
    ) -> Result<(), ImprintError> {
        let image = assets.decode(png).map_err(|source| ImprintError::Upload {
            artwork: wanted.artwork,
            width,
            height,
            source,
        })?;
        self.shown = Some(Shown {
            wanted,
            image: Arc::new(image),
        });
        Ok(())
    }

    fn start(&mut self, wanted: Wanted) -> Result<(), ImprintError> {
        let (send, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("artisan-imprint".to_owned())
            .spawn(move || {
                let picture = Picture::of(wanted.artwork);
                let dots = engraving::dots(&picture, wanted.canvas, wanted.mode);
                drop(picture);
                let pixels = engraving::paint(&dots, wanted.canvas, wanted.mode);
                drop(dots);
                let (width, height) = pixels.dimensions();
                let mut png = Vec::new();
                let encoder = image::codecs::png::PngEncoder::new_with_quality(
                    &mut png,
                    image::codecs::png::CompressionType::Fast,
                    image::codecs::png::FilterType::NoFilter,
                );
                encoder
                    .write_image(
                        pixels.as_raw(),
                        width,
                        height,
                        image::ExtendedColorType::Rgba8,
                    )
                    .expect("invariant: encoding an engraving PNG into memory succeeds");
                drop(pixels);
                if send
                    .send(Rendered {
                        wanted,
                        width,
                        height,
                        png,
                    })
                    .is_err()
                {
                    tracing::debug!(
                        artwork = ?wanted.artwork,
                        width = wanted.canvas.width,
                        height = wanted.canvas.height,
                        "the window closed before its engraving finished"
                    );
                }
            })
            .map_err(|source| ImprintError::Spawn {
                artwork: wanted.artwork,
                width: wanted.canvas.width,
                height: wanted.canvas.height,
                source,
            })?;
        self.work = Work::Rendering(done);
        Ok(())
    }
}

#[must_use]
pub(crate) fn layer(image: &Arc<ImageHandle>) -> Element {
    let lease: Arc<dyn std::any::Any + Send + Sync> = Arc::<ImageHandle>::clone(image);
    Container::new()
        .style(
            Radius::Shell
                .style()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)),
        )
        .clip(true)
        .child(
            Media::new(ImageRef::with_lease(image.id(), lease))
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .fit(ImageFit::Fill)
                .build(),
        )
        .build()
        .with_key("artisan-displayed-artwork")
        .exclude_from_hit_testing()
        .aria_hidden()
}

pub struct Thumbnails(Vec<(Artwork, Arc<ImageHandle>)>);

impl std::fmt::Debug for Thumbnails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Thumbnails").field(&self.0.len()).finish()
    }
}

impl Thumbnails {
    pub(crate) fn load(assets: &ImageAssets) -> Result<Self, ImprintError> {
        Artwork::ALL
            .into_iter()
            .map(|artwork| {
                let pixels = image::load_from_memory(crate::ui::artwork::files(artwork).thumbnail)
                    .unwrap_or_else(|error| {
                        unreachable!(
                            "invariant: the bundled {artwork:?} thumbnail decodes: {error}"
                        )
                    })
                    .to_rgba8();
                let (width, height) = pixels.dimensions();
                let decoded = DecodedImage::from_rgba(width, height, pixels.into_raw())
                    .expect("invariant: a decoded thumbnail holds one RGBA pixel per pixel");
                assets
                    .insert(decoded)
                    .map(|image| (artwork, Arc::new(image)))
                    .map_err(|source| ImprintError::Thumbnail { artwork, source })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    #[must_use]
    pub(crate) fn picture(&self, artwork: Artwork) -> Option<ImageRef> {
        self.0
            .iter()
            .find(|(shown, _)| *shown == artwork)
            .map(|(_, image)| {
                let lease: Arc<dyn std::any::Any + Send + Sync> = Arc::<ImageHandle>::clone(image);
                ImageRef::with_lease(image.id(), lease)
            })
    }
}
