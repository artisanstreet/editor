use super::{
    displays::Screen,
    pixels::{Rows, Tones, turn},
};
use crate::frame::{CaptureError, Size, Surface};
use artisan_api::desktop::shared::Rotation;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT,
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
                    DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
                    DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1,
                IDXGIOutput5, IDXGIOutput6, IDXGIOutputDuplication,
            },
        },
    },
    core::{Error as OsError, Interface as _},
};

const FIRST_WAIT: u32 = 200;

#[derive(Debug, thiserror::Error)]
pub(super) enum DuplicationError {
    #[error("list the graphics cards")]
    Cards(#[source] OsError),
    #[error("no graphics card shows {device}")]
    Missing { device: String },
    #[error("open the graphics card that shows {device}")]
    Device {
        device: String,
        #[source]
        source: OsError,
    },
    #[error("duplicate {device}")]
    Duplicate {
        device: String,
        #[source]
        source: OsError,
    },
    #[error("wait for a picture")]
    Wait(#[source] OsError),
    #[error("copy a picture from the graphics card")]
    Copy(#[source] OsError),
    #[error("the screen uses the unknown pixel format {format}")]
    Format { format: i32 },
    #[error("use a picture of the screen")]
    Picture(#[from] CaptureError),
}

pub(super) enum Seen {
    New(Surface),
    Same,
}

pub(super) struct Duplication {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: IDXGIOutputDuplication,
    staging: Option<(D3D11_TEXTURE2D_DESC, ID3D11Texture2D)>,
    rotation: Rotation,
    tones: Tones,
}

fn until_missing<T>(found: Result<T, OsError>) -> Result<Option<T>, DuplicationError> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => Ok(None),
        Err(error) => Err(DuplicationError::Cards(error)),
    }
}

fn find(device: &str) -> Result<(IDXGIAdapter1, IDXGIOutput), DuplicationError> {
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(DuplicationError::Cards)?;
    let mut card = 0;
    while let Some(adapter) = until_missing(unsafe { factory.EnumAdapters1(card) })? {
        let mut port = 0;
        while let Some(output) = until_missing(unsafe { adapter.EnumOutputs(port) })? {
            let described = unsafe { output.GetDesc() }.map_err(DuplicationError::Cards)?;
            if super::desktop::text(&described.DeviceName) == device {
                return Ok((adapter, output));
            }
            port += 1;
        }
        card += 1;
    }
    Err(DuplicationError::Missing {
        device: device.to_owned(),
    })
}

fn high_range(output: &IDXGIOutput) -> bool {
    output
        .cast::<IDXGIOutput6>()
        .and_then(|output| unsafe { output.GetDesc1() })
        .is_ok_and(|described| described.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
}

fn duplicate(
    output: &IDXGIOutput,
    device: &ID3D11Device,
) -> Result<IDXGIOutputDuplication, OsError> {
    if high_range(output) {
        let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        let wide = output
            .cast::<IDXGIOutput5>()
            .and_then(|output| unsafe { output.DuplicateOutput1(device, 0, &formats) });
        match wide {
            Ok(duplication) => return Ok(duplication),
            Err(error) => {
                tracing::info!(%error, "let Windows reduce a high dynamic range screen");
            }
        }
    }
    unsafe { output.cast::<IDXGIOutput1>()?.DuplicateOutput(device) }
}

struct Frame<'a>(&'a IDXGIOutputDuplication);

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        if let Err(error) = unsafe { self.0.ReleaseFrame() } {
            tracing::debug!(%error, "release a picture of the screen");
        }
    }
}

struct Mapped<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

impl Duplication {
    pub(super) fn open(screen: &Screen) -> Result<Self, DuplicationError> {
        let (adapter, output) = find(&screen.device)?;
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )
        }
        .map_err(|source| DuplicationError::Device {
            device: screen.device.clone(),
            source,
        })?;
        let device = device.expect("invariant: a created graphics device exists");
        let context = context.expect("invariant: a graphics device has a context");
        let duplication =
            duplicate(&output, &device).map_err(|source| DuplicationError::Duplicate {
                device: screen.device.clone(),
                source,
            })?;
        let rotation = match unsafe { duplication.GetDesc() }.Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Rotation::Quarter,
            DXGI_MODE_ROTATION_ROTATE180 => Rotation::Half,
            DXGI_MODE_ROTATION_ROTATE270 => Rotation::ThreeQuarters,
            _ => Rotation::Upright,
        };
        Ok(Self {
            device,
            context,
            output: duplication,
            staging: None,
            rotation,
            tones: Tones::new(screen.white),
        })
    }

    pub(super) fn first(&mut self) -> Result<Seen, DuplicationError> {
        self.wait(FIRST_WAIT)
    }

    pub(super) fn next(&mut self) -> Result<Seen, DuplicationError> {
        self.wait(0)
    }

    fn wait(&mut self, wait: u32) -> Result<Seen, DuplicationError> {
        let mut information = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        if let Err(error) = unsafe {
            self.output
                .AcquireNextFrame(wait, &raw mut information, &raw mut resource)
        } {
            return if error.code() == DXGI_ERROR_WAIT_TIMEOUT {
                Ok(Seen::Same)
            } else {
                Err(DuplicationError::Wait(error))
            };
        }
        let duplication = self.output.clone();
        let frame = Frame(&duplication);
        if information.LastPresentTime == 0 {
            return Ok(Seen::Same);
        }
        let texture: ID3D11Texture2D = resource
            .expect("invariant: an acquired picture has a texture")
            .cast()
            .map_err(DuplicationError::Copy)?;
        let mut layout = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&raw mut layout) };
        let staging = self.staging(&layout)?;
        unsafe { self.context.CopyResource(&staging, &texture) };
        drop(frame);
        self.read(&staging, &layout).map(Seen::New)
    }

    fn staging(
        &mut self,
        layout: &D3D11_TEXTURE2D_DESC,
    ) -> Result<ID3D11Texture2D, DuplicationError> {
        let wanted = D3D11_TEXTURE2D_DESC {
            Width: layout.Width,
            Height: layout.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: layout.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
            MiscFlags: 0,
        };
        if let Some((known, texture)) = &self.staging
            && *known == wanted
        {
            return Ok(texture.clone());
        }
        let mut texture = None;
        unsafe {
            self.device
                .CreateTexture2D(&raw const wanted, None, Some(&raw mut texture))
        }
        .map_err(DuplicationError::Copy)?;
        let texture = texture.expect("invariant: a created texture exists");
        self.staging = Some((wanted, texture.clone()));
        Ok(texture)
    }

    fn read(
        &self,
        staging: &ID3D11Texture2D,
        layout: &D3D11_TEXTURE2D_DESC,
    ) -> Result<Surface, DuplicationError> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
        }
        .map_err(DuplicationError::Copy)?;
        let _mapped = Mapped {
            context: &self.context,
            texture: staging,
        };
        let pitch = mapped.RowPitch as usize;
        let (width, height) = (layout.Width as usize, layout.Height as usize);
        let rows = Rows {
            bytes: unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * height) },
            pitch,
            width,
            height,
        };
        let packed = match layout.Format {
            DXGI_FORMAT_B8G8R8A8_UNORM => rows.copy(),
            DXGI_FORMAT_R16G16B16A16_FLOAT => self.tones.copy(&rows),
            DXGI_FORMAT(format) => return Err(DuplicationError::Format { format }),
        };
        let (packed, width, height) = turn(packed, width, height, self.rotation);
        let side =
            |value: usize| u32::try_from(value).expect("invariant: a texture side fits in u32");
        Ok(Surface::new(Size::new(side(width), side(height))?, packed)?)
    }
}
