use super::{Form, Problem};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, RgbaImage, imageops::FilterType};
use qrcodegen::{QrCode, QrCodeEcc};

const EDGE: u32 = 256;
const BASE_ZOOM: u32 = 10;
const MAX_ZOOM: u32 = 5 * BASE_ZOOM;

pub struct Picture {
    image: RgbaImage,
    x: u32,
    y: u32,
    zoom: u32,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("dimensions", &self.image.dimensions())
            .field("x", &self.x)
            .field("y", &self.y)
            .field("zoom", &self.zoom)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
pub(super) enum Selection {
    #[default]
    Empty,
    #[cfg(not(target_arch = "wasm32"))]
    Preparing {
        result: Box<editor_core::delivery::Delivery<Result<Picture, Problem>>>,
        _task: editor_core::runtime::AbortOnDropHandle<()>,
    },
    Ready(Picture),
}

impl Selection {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn load(path: std::path::PathBuf, wake: aqua::mailbox::Sender<()>) -> Self {
        use editor_core::{delivery::Delivery, runtime};
        let result = Box::new(Delivery::with_wake(std::num::NonZeroUsize::MIN, wake));
        let sender = result.sender();
        let task = runtime::runtime().spawn(async move {
            let read = runtime::spawn_blocking(move || {
                let file = std::fs::File::open(&path)
                    .map_err(|error| Problem::caused_by("Couldn’t open the picture.", &error))?;
                Picture::read(std::io::BufReader::new(file))
                    .map_err(|error| Problem::caused_by("Couldn’t read the picture.", &error))
            });
            let picture = match runtime::AbortOnDropHandle::new(read).await {
                Ok(result) => result,
                Err(error) => Err(Problem::caused_by("Couldn’t prepare your picture.", &error)),
            };
            sender.offer(picture).await;
        });
        Self::Preparing {
            result,
            _task: runtime::AbortOnDropHandle::new(task),
        }
    }

    pub(super) fn chosen(&self) -> Option<&Picture> {
        match self {
            Self::Ready(picture) => Some(picture),
            Self::Empty => None,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Preparing { .. } => None,
        }
    }

    fn completed(&mut self) -> Option<Result<Picture, Problem>> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Preparing { result, .. } => result.drain_one(),
            Self::Empty | Self::Ready(_) => None,
        }
    }
}

impl Form {
    pub(in crate::settings) fn drain_picture(&mut self) -> bool {
        match self.picture.completed() {
            None => return false,
            Some(Ok(picture)) => self.picture = Selection::Ready(picture),
            Some(Err(problem)) => {
                self.reset();
                self.error = Some(problem);
            }
        }
        true
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the desktop picker fails before it returns a selection"
)]
pub(super) fn choose(_wake: aqua::mailbox::Sender<()>) -> Result<Option<Selection>, Problem> {
    Ok(Some(Selection::Empty))
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub(super) fn choose(wake: aqua::mailbox::Sender<()>) -> Result<Option<Selection>, Problem> {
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
    Ok(Some(Selection::load(path, wake)))
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub struct Encoded(std::rc::Rc<[u8]>);

#[cfg(target_arch = "wasm32")]
impl std::fmt::Debug for Encoded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encoded")
            .field("bytes", &self.0.len())
            .finish()
    }
}

#[cfg(target_arch = "wasm32")]
impl Encoded {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        Self(bytes.into())
    }

    pub(super) fn decode(&self) -> Result<Picture, Problem> {
        Picture::read(std::io::Cursor::new(&*self.0))
            .map_err(|error| Problem::caused_by("Couldn’t read the picture.", &error))
    }
}

#[cfg(not(target_arch = "wasm32"))]
type DecodeFailure = aqua_media::decode::MediaError;
#[cfg(target_arch = "wasm32")]
type DecodeFailure = image::ImageError;

#[derive(Debug, thiserror::Error)]
pub enum ReadPictureError {
    #[error("identify the picture format")]
    Header(#[source] std::io::Error),
    #[error("choose a JPEG, PNG or WebP image")]
    Format,
    #[error("read the picture dimensions")]
    Dimensions(#[source] image::ImageError),
    #[error("return to the beginning of the picture")]
    Rewind(#[source] std::io::Error),
    #[error("prepare the {width}×{height} picture for cropping")]
    Decode {
        width: u32,
        height: u32,
        #[source]
        source: DecodeFailure,
    },
}

impl Picture {
    pub fn read(
        mut input: impl std::io::BufRead + std::io::Seek,
    ) -> Result<Self, ReadPictureError> {
        let reader = image::ImageReader::new(&mut input)
            .with_guessed_format()
            .map_err(ReadPictureError::Header)?;
        let format = match reader.format() {
            Some(image::ImageFormat::Png) => Format::Png,
            Some(image::ImageFormat::Jpeg) => Format::Jpeg,
            Some(image::ImageFormat::WebP) => Format::WebP,
            None | Some(_) => return Err(ReadPictureError::Format),
        };
        let (width, height) = reader
            .into_dimensions()
            .map_err(ReadPictureError::Dimensions)?;
        input.rewind().map_err(ReadPictureError::Rewind)?;
        let side = width
            .max(height)
            .saturating_mul(EDGE * (MAX_ZOOM / BASE_ZOOM))
            .div_ceil(width.min(height).max(1));
        let image = fitted(input, format, side).map_err(|source| ReadPictureError::Decode {
            width,
            height,
            source,
        })?;
        Ok(Self {
            image,
            x: 50,
            y: 50,
            zoom: BASE_ZOOM,
        })
    }

    pub fn adjust(&mut self, x: i32, y: i32, zoom: i32) {
        self.x = self.x.saturating_add_signed(x).min(100);
        self.y = self.y.saturating_add_signed(y).min(100);
        self.zoom = self
            .zoom
            .saturating_add_signed(zoom)
            .clamp(BASE_ZOOM, MAX_ZOOM);
    }

    fn crop(&self) -> RgbaImage {
        let (width, height) = self.image.dimensions();
        let edge = (width.min(height) * BASE_ZOOM / self.zoom).max(1);
        let x = (width - edge) * self.x / 100;
        let y = (height - edge) * self.y / 100;
        let square = image::imageops::crop_imm(&self.image, x, y, edge, edge);
        let mut pixels = image::imageops::resize(&*square, EDGE, EDGE, FilterType::Triangle);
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

    pub fn encode(&self) -> Result<String, Problem> {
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

#[derive(Clone, Copy)]
enum Format {
    Png,
    Jpeg,
    WebP,
}

#[cfg(not(target_arch = "wasm32"))]
fn fitted(
    input: impl std::io::BufRead + std::io::Seek,
    format: Format,
    side: u32,
) -> Result<RgbaImage, DecodeFailure> {
    use aqua_media::decode::{Detail, StillFormat, still::decode_still_reader};
    let format = match format {
        Format::Png => StillFormat::Png,
        Format::Jpeg => StillFormat::Jpeg,
        Format::WebP => StillFormat::WebP,
    };
    let detail = Detail::at_most(side);
    let pixels = decode_still_reader(
        input,
        format,
        detail,
        u64::from(detail.long_side()).pow(2) * 4,
    )?
    .image;
    Ok(
        RgbaImage::from_raw(pixels.width(), pixels.height(), pixels.into_pixels())
            .expect("invariant: decoded picture pixels match the fitted dimensions"),
    )
}

#[cfg(target_arch = "wasm32")]
fn fitted(
    input: impl std::io::BufRead + std::io::Seek,
    format: Format,
    side: u32,
) -> Result<RgbaImage, DecodeFailure> {
    let format = match format {
        Format::Png => image::ImageFormat::Png,
        Format::Jpeg => image::ImageFormat::Jpeg,
        Format::WebP => image::ImageFormat::WebP,
    };
    let decoded = image::ImageReader::with_format(input, format).decode()?;
    Ok(if decoded.width().max(decoded.height()) > side {
        decoded
            .resize(side, side, FilterType::Triangle)
            .into_rgba8()
    } else {
        decoded.into_rgba8()
    })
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
        let source = match (
            form.picture.chosen(),
            core.account().management().enrollment(),
        ) {
            (Some(picture), _) => Ok(picture.crop()),
            (None, Some(setup)) if form.edit == Some(super::Edit::Enroll) => qr(&setup.otpauth_url),
            (None, _) => return,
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
