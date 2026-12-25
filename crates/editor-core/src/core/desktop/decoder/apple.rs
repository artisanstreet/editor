#![expect(
    unsafe_code,
    reason = "VideoToolbox decodes the video through its C interface"
)]

use super::{
    annex_b::{AccessUnit, Parameters},
    worker::{Machine, Worker},
};
use artisan_api::desktop::shared::Extent;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_32BGRA,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
    VTDecompressionSession,
};
use std::{ffi::c_void, ptr::NonNull};

#[derive(Debug, thiserror::Error)]
pub(in crate::core::desktop) enum DecodeError {
    #[error("{step} for the remote video (status {status})")]
    Apple { step: &'static str, status: i32 },
    #[error("the remote video started without its parameters")]
    Parameters,
    #[error("the decoded video frame is smaller than the remote screen")]
    Short,
    #[error("start the video decoder thread")]
    Thread(#[source] std::io::Error),
    #[error("the video decoder stopped")]
    Stopped,
}

const fn done(step: &'static str, status: i32) -> Result<(), DecodeError> {
    if status == 0 {
        Ok(())
    } else {
        Err(DecodeError::Apple { step, status })
    }
}

fn created<T: objc2_core_foundation::Type>(
    step: &'static str,
    status: i32,
    created: *const T,
) -> Result<CFRetained<T>, DecodeError> {
    done(step, status)?;
    let created = NonNull::new(created.cast_mut()).ok_or(DecodeError::Apple { step, status })?;
    Ok(unsafe { CFRetained::from_raw(created) })
}

pub(super) struct Decoder(Worker);

pub(super) fn available() -> impl Future<Output = bool> {
    std::future::ready(true)
}

impl Decoder {
    pub(super) fn start(extent: Extent) -> Result<Self, DecodeError> {
        Worker::start(move || {
            Ok(Toolbox {
                extent,
                session: None,
            })
        })
        .map(Self)
    }

    pub(super) async fn decode(&self, access_unit: &[u8]) -> Result<Option<Vec<u8>>, DecodeError> {
        self.0.decode(access_unit).await
    }
}

struct Session {
    parameters: Parameters,
    format: CFRetained<CMFormatDescription>,
    handle: CFRetained<VTDecompressionSession>,
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { self.handle.invalidate() };
    }
}

struct Toolbox {
    extent: Extent,
    session: Option<Session>,
}

type Slot = Option<Result<CFRetained<CVImageBuffer>, i32>>;

unsafe extern "C-unwind" fn decoded(
    _session: *mut c_void,
    slot: *mut c_void,
    status: i32,
    _info: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _presentation: CMTime,
    _duration: CMTime,
) {
    let slot = unsafe { &mut *slot.cast::<Slot>() };
    *slot = Some(match NonNull::new(image) {
        Some(image) if status == 0 => Ok(unsafe { CFRetained::retain(image) }),
        Some(_) | None => Err(status),
    });
}

impl Session {
    fn open(parameters: Parameters) -> Result<Self, DecodeError> {
        let mut pointers = [&parameters.sequence, &parameters.picture]
            .map(|set| NonNull::from(set.as_slice()).cast::<u8>());
        let mut sizes = [parameters.sequence.len(), parameters.picture.len()];
        let mut format = std::ptr::null();
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                pointers.len(),
                NonNull::from(&mut pointers).cast(),
                NonNull::from(&mut sizes).cast(),
                4,
                NonNull::from(&mut format),
            )
        };
        let format = created("describe the format", status, format)?;
        let wanted = i32::try_from(kCVPixelFormatType_32BGRA)
            .expect("invariant: the pixel format code fits 32 signed bits");
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[unsafe { kCVPixelBufferPixelFormatTypeKey }],
            &[&CFNumber::new_i32(wanted)],
        );
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(decoded),
            decompressionOutputRefCon: std::ptr::null_mut(),
        };
        let mut session = std::ptr::null_mut();
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(attributes.as_opaque()),
                &raw const callback,
                NonNull::from(&mut session),
            )
        };
        let session = created("open the decoder", status, session.cast_const())?;
        Ok(Self {
            parameters,
            format,
            handle: session,
        })
    }

    fn sample(&self, bytes: &[u8]) -> Result<CFRetained<CMSampleBuffer>, DecodeError> {
        let mut block = std::ptr::null_mut();
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                std::ptr::null_mut(),
                bytes.len(),
                None,
                std::ptr::null(),
                0,
                bytes.len(),
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        let block = created("hold a frame", status, block.cast_const())?;
        let status = unsafe {
            CMBlockBuffer::replace_data_bytes(NonNull::from(bytes).cast(), &block, 0, bytes.len())
        };
        done("copy a frame", status)?;
        let size = bytes.len();
        let mut sample = std::ptr::null_mut();
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                0,
                std::ptr::null(),
                1,
                &raw const size,
                NonNull::from(&mut sample),
            )
        };
        created("prepare a frame", status, sample.cast_const())
    }

    fn decode(&self, bytes: &[u8]) -> Result<CFRetained<CVImageBuffer>, DecodeError> {
        let sample = self.sample(bytes)?;
        let mut slot: Slot = None;
        let status = unsafe {
            self.handle.decode_frame(
                &sample,
                VTDecodeFrameFlags(0),
                (&raw mut slot).cast(),
                std::ptr::null_mut(),
            )
        };
        done("decode a frame", status)?;
        done("finish a frame", unsafe {
            self.handle.wait_for_asynchronous_frames()
        })?;
        match slot {
            Some(Ok(image)) => Ok(image),
            Some(Err(status)) => Err(DecodeError::Apple {
                step: "decode a frame",
                status,
            }),
            None => Err(DecodeError::Stopped),
        }
    }
}

impl Machine for Toolbox {
    fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Vec<u8>>, DecodeError> {
        let units = AccessUnit::split(access_unit);
        if let Some(parameters) = units.parameters()
            && self
                .session
                .as_ref()
                .is_none_or(|session| session.parameters != parameters)
        {
            self.session = Some(Session::open(parameters)?);
        }
        let session = self.session.as_ref().ok_or(DecodeError::Parameters)?;
        let sample = units.length_prefixed();
        if sample.is_empty() {
            return Ok(None);
        }
        let image = session.decode(&sample)?;
        read(&image, self.extent).map(Some)
    }
}

fn read(image: &CVImageBuffer, extent: Extent) -> Result<Vec<u8>, DecodeError> {
    let (width, height) = (extent.width as usize, extent.height as usize);
    if CVPixelBufferGetWidth(image) < width || CVPixelBufferGetHeight(image) < height {
        return Err(DecodeError::Short);
    }
    let flags = CVPixelBufferLockFlags::ReadOnly;
    done("read a frame", unsafe {
        CVPixelBufferLockBaseAddress(image, flags)
    })?;
    let stride = CVPixelBufferGetBytesPerRow(image);
    let start = CVPixelBufferGetBaseAddress(image).cast::<u8>().cast_const();
    let mut rgba = Vec::with_capacity(width * height * 4);
    if !start.is_null() {
        for row in 0..height {
            let row = unsafe { std::slice::from_raw_parts(start.add(row * stride), width * 4) };
            rgba.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|[blue, green, red, _]| [*red, *green, *blue, 255]),
            );
        }
    }
    done("release a frame", unsafe {
        CVPixelBufferUnlockBaseAddress(image, flags)
    })?;
    if rgba.is_empty() {
        return Err(DecodeError::Short);
    }
    Ok(rgba)
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/platform.rs"]
mod tests;
