use aqua::AppCtx;
use aqua::prelude::ClipboardImage;
use editor_core::desktop::Clip;
use image::{
    ExtendedColorType, ImageEncoder as _,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

#[derive(Debug, thiserror::Error)]
pub(super) enum ClipboardError {
    #[error("use this device's clipboard")]
    Device(#[from] aqua::prelude::ClipboardError),
    #[error("convert the clipboard image")]
    Image(#[from] image::ImageError),
}

#[derive(Debug, Default)]
pub(super) struct Clipboard {
    known: Option<u64>,
    asked: bool,
}

fn mark(clip: &Clip) -> u64 {
    let mut hasher = DefaultHasher::new();
    match clip {
        Clip::Text(text) => (0_u8, text).hash(&mut hasher),
        Clip::Png(png) => (1_u8, png).hash(&mut hasher),
    }
    hasher.finish()
}

fn local(ctx: &mut AppCtx<'_>) -> Result<Option<Clip>, ClipboardError> {
    if let Some(text) = ctx.clipboard().get_text()?.filter(|text| !text.is_empty()) {
        return Ok(Some(Clip::Text(text)));
    }
    let image = match ctx.clipboard().get_image() {
        Ok(image) => image,
        Err(aqua::prelude::ClipboardError::Unsupported(_)) => None,
        Err(error) => return Err(error.into()),
    };
    image.map(|image| encoded(&image)).transpose()
}

fn encoded(image: &ClipboardImage) -> Result<Clip, ClipboardError> {
    let side = |length: usize| {
        u32::try_from(length).expect("invariant: a clipboard image side fits in u32")
    };
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub).write_image(
        image.rgba(),
        side(image.width()),
        side(image.height()),
        ExtendedColorType::Rgba8,
    )?;
    Ok(Clip::Png(png))
}

impl Clipboard {
    pub(super) fn offer(&mut self, ctx: &mut AppCtx<'_>) -> Result<Option<Clip>, ClipboardError> {
        let clip = local(ctx)?;
        let fresh = clip.filter(|clip| self.known != Some(mark(clip)));
        if let Some(clip) = &fresh {
            self.known = Some(mark(clip));
        }
        Ok(fresh)
    }

    pub(super) fn copied(&mut self, ctx: &mut AppCtx<'_>) {
        match local(ctx) {
            Ok(clip) => self.known = clip.as_ref().map(mark),
            Err(error) => {
                tracing::debug!(error = %diagnostics::chain(&error), "read the local clipboard");
            }
        }
    }

    pub(super) fn force(&mut self, ctx: &mut AppCtx<'_>) -> Result<Option<Clip>, ClipboardError> {
        let clip = local(ctx)?;
        self.known = clip.as_ref().map(mark);
        self.asked = true;
        Ok(clip)
    }

    pub(super) const fn ask(&mut self) {
        self.asked = true;
    }

    pub(super) const fn asked(&mut self) -> bool {
        std::mem::replace(&mut self.asked, false)
    }

    pub(super) fn receive(
        &mut self,
        ctx: &mut AppCtx<'_>,
        clip: Clip,
    ) -> Result<bool, ClipboardError> {
        let known = mark(&clip);
        match clip {
            Clip::Text(text) => ctx.clipboard().set_text(text)?,
            Clip::Png(png) => {
                let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)?
                    .into_rgba8();
                let side = |length: u32| {
                    usize::try_from(length).expect("invariant: image sides fit in memory")
                };
                let (width, height) = image.dimensions();
                ctx.clipboard().set_image(ClipboardImage::new(
                    side(width),
                    side(height),
                    image.into_raw(),
                )?)?;
            }
        }
        self.known = Some(known);
        Ok(self.asked())
    }
}
