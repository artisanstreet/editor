use super::{Form, Problem};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, RgbaImage, imageops::FilterType};
use qrcodegen::{QrCode, QrCodeEcc};

pub(super) struct Picture {
    image: DynamicImage,
    x: i32,
    y: i32,
    zoom: i32,
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn choose() -> Result<Option<Picture>, Problem> {
    use aqua::prelude::{DialogRequest, FileFilter};
    let Some(path) = DialogRequest::open_file()
        .title("Choose a profile picture")
        .filter(FileFilter::new("Images", &["png", "jpg", "jpeg", "webp"]))
        .execute()
        .map_err(|source| {
            Problem::detailed("Couldn’t open the file picker.", source.to_string())
        })?
    else {
        return Ok(None);
    };
    let mut input = image::ImageReader::open(path)
        .and_then(image::ImageReader::with_guessed_format)
        .map_err(|source| Problem::caused_by("Couldn’t open the picture.", &source))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    input.limits(limits);
    let image = input.decode().map_err(|source| {
        Problem::caused_by("Choose a smaller JPEG, PNG or WebP image.", &source)
    })?;
    Ok(Some(Picture {
        image,
        x: 50,
        y: 50,
        zoom: 10,
    }))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn choose() -> Result<Option<Picture>, Problem> {
    Err(Problem::new("Choose a picture in the desktop Editor."))
}

impl Picture {
    pub(super) fn adjust(&mut self, x: i32, y: i32, zoom: i32) {
        self.x = (self.x + x).clamp(0, 100);
        self.y = (self.y + y).clamp(0, 100);
        self.zoom = (self.zoom + zoom).clamp(10, 50);
    }

    fn crop(&self) -> RgbaImage {
        let (width, height) = (self.image.width(), self.image.height());
        let positive =
            |value| u32::try_from(value).expect("invariant: crop percentages are nonnegative");
        let edge = (width.min(height) * 10 / positive(self.zoom)).max(1);
        let x = (width - edge) * positive(self.x) / 100;
        let y = (height - edge) * positive(self.y) / 100;
        let mut pixels = self
            .image
            .crop_imm(x, y, edge, edge)
            .resize_exact(256, 256, FilterType::Triangle)
            .to_rgba8();
        for pixel in pixels.pixels_mut() {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel.0[..3] {
                let mixed = u16::from(*channel) * alpha + 255 * (255 - alpha);
                *channel =
                    u8::try_from(mixed / 255).expect("invariant: blended channels fit in one byte");
            }
            pixel[3] = 255;
        }
        pixels
    }

    pub(super) fn encode(&self) -> Result<String, Problem> {
        let mut buffer = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, 86)
            .encode_image(&DynamicImage::ImageRgba8(self.crop()).to_rgb8())
            .map_err(|error| Problem::caused_by("Couldn’t prepare your picture.", &error))?;
        Ok(format!(
            "data:image/jpeg;base64,{}",
            STANDARD.encode(buffer)
        ))
    }
}

fn qr(url: &str) -> Result<RgbaImage, Problem> {
    let code = QrCode::encode_text(url, QrCodeEcc::Medium)
        .map_err(|error| Problem::caused_by("Couldn’t draw your authenticator code.", &error))?;
    let size = u32::try_from(code.size() + 8).expect("invariant: QR dimensions are positive") * 4;
    let coordinate =
        |value: u32| i32::try_from(value / 4).expect("invariant: QR module index fits in i32") - 4;
    Ok(RgbaImage::from_fn(size, size, |x, y| {
        let shade = if code.get_module(coordinate(x), coordinate(y)) {
            0
        } else {
            255
        };
        image::Rgba([shade, shade, shade, 255])
    }))
}

impl super::super::controller::SettingsController {
    pub fn prepare_account_image(
        &mut self,
        core: &editor_core::Core,
        assets: &aqua::images::ImageAssets,
    ) {
        let form: &mut Form = &mut self.management;
        if form.preview.is_some() || form.error.is_some() {
            return;
        }
        let source = match (&form.picture, core.account().management().enrollment()) {
            (Some(picture), _) => Ok(picture.crop()),
            (None, Some(setup)) => qr(&setup.otpauth_url),
            (None, None) => return,
        };
        match source.and_then(|image| {
            let decoded = aqua::images::DecodedImage::from_rgba(
                image.width(),
                image.height(),
                image.into_raw(),
            )
            .expect("invariant: picture pixels match their image dimensions");
            assets
                .insert(decoded)
                .map_err(|error| Problem::caused_by("Couldn’t show the preview.", &error))
        }) {
            Ok(image) => form.preview = Some(image.into()),
            Err(problem) => form.error = Some(problem),
        }
    }
}
