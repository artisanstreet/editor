use crate::shared::platform::{Image, Video};
use artisan_api::desktop::shared::{CaptureFailure, VideoCodec};
use block2::RcBlock;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_DataRateLimits, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxFrameDelayCount, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_High_AutoLevel,
};
use std::{
    ptr::NonNull,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

const START: [u8; 4] = [0, 0, 0, 1];
const FRAMES_PER_SECOND: i32 = 60;
const CLOCK: i32 = 1_000_000;
const MEGABIT: u64 = 1_000_000;
const UNLIMITED_MOST: u64 = 80 * MEGABIT;

#[derive(Debug, thiserror::Error)]
enum VideoError {
    #[error("{step} (code {code})")]
    Step { step: &'static str, code: i32 },
    #[error("the video encoder returned nothing for a picture")]
    Nothing,
    #[error("the video encoder returned a damaged picture")]
    Damaged,
}

type Encoded = Arc<Mutex<Option<Result<Vec<u8>, VideoError>>>>;

struct Encoding {
    session: CFRetained<VTCompressionSession>,
    size: (u32, u32),
    rate: u64,
    started: Instant,
    last: i64,
}

#[expect(
    clippy::non_send_fields_in_send_ty,
    reason = "compression sessions may be used from any thread"
)]
unsafe impl Send for Encoding {}

impl Drop for Encoding {
    fn drop(&mut self) {
        unsafe { self.session.invalidate() };
    }
}

#[derive(Default)]
pub struct MacVideo(Option<Encoding>);

impl std::fmt::Debug for MacVideo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacVideo").finish_non_exhaustive()
    }
}

const fn check(step: &'static str, code: i32) -> Result<(), VideoError> {
    if code == 0 {
        Ok(())
    } else {
        Err(VideoError::Step { step, code })
    }
}

pub(super) fn bits_per_second(size: (u32, u32), mbps: Option<u32>) -> u64 {
    let comfortable =
        (u64::from(size.0) * u64::from(size.1) * 6).clamp(2 * MEGABIT, UNLIMITED_MOST);
    mbps.map_or(comfortable, |mbps| {
        (u64::from(mbps) * MEGABIT * 9 / 10).max(MEGABIT / 4)
    })
}

pub(super) fn annex_b(parameters: &[Vec<u8>], lengthened: &[u8], prefix: usize) -> Option<Vec<u8>> {
    let mut stream = Vec::with_capacity(lengthened.len() + 64);
    for parameter in parameters {
        stream.extend_from_slice(&START);
        stream.extend_from_slice(parameter);
    }
    let mut rest = lengthened;
    while !rest.is_empty() {
        let (length, after) = rest.split_at_checked(prefix)?;
        let length = length
            .iter()
            .fold(0_usize, |length, byte| length << 8 | usize::from(*byte));
        let (unit, after) = after.split_at_checked(length)?;
        stream.extend_from_slice(&START);
        stream.extend_from_slice(unit);
        rest = after;
    }
    Some(stream)
}

fn number(value: u64) -> CFRetained<CFNumber> {
    CFNumber::new_i64(i64::try_from(value).expect("invariant: video settings are small"))
}

impl Encoding {
    fn open(size: (u32, u32), rate: u64) -> Result<Self, VideoError> {
        let points = |length: u32| {
            i32::try_from(length).expect("invariant: a captured side fits the viewer's texture")
        };
        let format = CFNumber::new_i64(i64::from(kCVPixelFormatType_32BGRA));
        let surface = CFDictionary::<CFType, CFType>::empty();
        let source = CFDictionary::<CFString, CFType>::from_slices(
            &[unsafe { kCVPixelBufferPixelFormatTypeKey }, unsafe {
                kCVPixelBufferIOSurfacePropertiesKey
            }],
            &[&format, &surface],
        );
        let mut session: *mut VTCompressionSession = std::ptr::null_mut();
        let code = unsafe {
            VTCompressionSession::create(
                None,
                points(size.0),
                points(size.1),
                kCMVideoCodecType_H264,
                None,
                Some(source.as_opaque()),
                None,
                None,
                std::ptr::null_mut(),
                NonNull::from(&mut session),
            )
        };
        check("start the video encoder", code)?;
        let session = NonNull::new(session).ok_or(VideoError::Nothing)?;
        let mut encoding = Self {
            session: unsafe { CFRetained::from_raw(session) },
            size,
            rate: 0,
            started: Instant::now(),
            last: -1,
        };
        for (key, value) in unsafe {
            [
                (
                    kVTCompressionPropertyKey_RealTime,
                    CFBoolean::new(true).as_ref(),
                ),
                (
                    kVTCompressionPropertyKey_AllowFrameReordering,
                    CFBoolean::new(false).as_ref(),
                ),
                (
                    kVTCompressionPropertyKey_ProfileLevel,
                    kVTProfileLevel_H264_High_AutoLevel.as_ref(),
                ),
            ]
        } {
            encoding.set("set up the video encoder", key, value)?;
        }
        encoding.set(
            "send whole pictures only when asked",
            unsafe { kVTCompressionPropertyKey_MaxKeyFrameInterval },
            &CFNumber::new_i32(i32::MAX),
        )?;
        encoding.set(
            "set the video frame rate",
            unsafe { kVTCompressionPropertyKey_ExpectedFrameRate },
            &CFNumber::new_i32(FRAMES_PER_SECOND),
        )?;
        if let Err(error) = encoding.set(
            "keep the video encoder immediate",
            unsafe { kVTCompressionPropertyKey_MaxFrameDelayCount },
            &CFNumber::new_i32(0),
        ) {
            tracing::debug!(error = %diagnostics::chain(&error), "the video encoder chooses its own delay");
        }
        encoding.limit(rate)?;
        check("prepare the video encoder", unsafe {
            encoding.session.prepare_to_encode_frames()
        })?;
        Ok(encoding)
    }

    fn set(&self, step: &'static str, key: &CFString, value: &CFType) -> Result<(), VideoError> {
        check(step, unsafe {
            VTSessionSetProperty(&self.session, key, Some(value))
        })
    }

    fn limit(&mut self, rate: u64) -> Result<(), VideoError> {
        if self.rate == rate {
            return Ok(());
        }
        self.set(
            "set the video bandwidth",
            unsafe { kVTCompressionPropertyKey_AverageBitRate },
            &number(rate),
        )?;
        let (bytes, second) = (number(rate / 8), CFNumber::new_i32(1));
        let limits = CFArray::from_objects(&[&*bytes, &*second]);
        self.set(
            "cap the video bandwidth",
            unsafe { kVTCompressionPropertyKey_DataRateLimits },
            limits.as_ref(),
        )?;
        self.rate = rate;
        Ok(())
    }

    fn picture(&self, image: &Image) -> Result<CFRetained<CVPixelBuffer>, VideoError> {
        let pool = unsafe { self.session.pixel_buffer_pool() }.ok_or(VideoError::Nothing)?;
        let mut picture: *mut CVPixelBuffer = std::ptr::null_mut();
        let code = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut picture))
        };
        check("take a video picture", code)?;
        let picture = NonNull::new(picture).ok_or(VideoError::Nothing)?;
        let picture = unsafe { CFRetained::from_raw(picture) };
        let writing = CVPixelBufferLockFlags(0);
        check("open a video picture", unsafe {
            CVPixelBufferLockBaseAddress(&picture, writing)
        })?;
        let stride = CVPixelBufferGetBytesPerRow(&picture);
        let line = self.size.0 as usize * 4;
        let start = CVPixelBufferGetBaseAddress(&picture).cast::<u8>();
        for (row, pixels) in image.0.bytes().chunks_exact(line).enumerate() {
            unsafe {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), start.add(row * stride), line);
            }
        }
        check("close a video picture", unsafe {
            CVPixelBufferUnlockBaseAddress(&picture, writing)
        })?;
        Ok(picture)
    }

    fn encode(&mut self, image: &Image, key: bool) -> Result<Vec<u8>, VideoError> {
        let picture = self.picture(image)?;
        let now = i64::try_from(self.started.elapsed().as_micros())
            .expect("invariant: a desktop session is shorter than i64 microseconds")
            .max(self.last + 1);
        self.last = now;
        let force = CFDictionary::<CFString, CFType>::from_slices(
            &[unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }],
            &[CFBoolean::new(key).as_ref()],
        );
        let encoded = Encoded::default();
        let sink = Arc::clone(&encoded);
        let handler = RcBlock::new(
            move |code: i32, _flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
                let outcome = check("encode a video picture", code).and_then(|()| {
                    unsafe { sample.as_ref() }
                        .ok_or(VideoError::Nothing)
                        .and_then(|sample| stream(sample, key))
                });
                *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
            },
        );
        let code = unsafe {
            self.session.encode_frame_with_output_handler(
                &picture,
                CMTime::new(now, CLOCK),
                kCMTimeInvalid,
                Some(force.as_opaque()),
                std::ptr::null_mut(),
                RcBlock::as_ptr(&handler),
            )
        };
        check("give the encoder a picture", code)?;
        check("finish a video picture", unsafe {
            self.session.complete_frames(kCMTimeInvalid)
        })?;
        encoded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or(VideoError::Nothing)?
    }
}

fn parameter(
    format: &CMFormatDescription,
    index: usize,
) -> Result<(Vec<u8>, usize, usize), VideoError> {
    let mut bytes: *const u8 = std::ptr::null();
    let (mut size, mut count, mut prefix) = (0, 0, 0);
    let code = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            format,
            index,
            &raw mut bytes,
            &raw mut size,
            &raw mut count,
            &raw mut prefix,
        )
    };
    check("read the video parameters", code)?;
    let copied = unsafe { std::slice::from_raw_parts(bytes, size) }.to_vec();
    let prefix = usize::try_from(prefix).map_err(|error| {
        tracing::warn!(%error, "read the video length prefix");
        VideoError::Damaged
    })?;
    Ok((copied, count, prefix))
}

fn stream(sample: &CMSampleBuffer, key: bool) -> Result<Vec<u8>, VideoError> {
    let format = unsafe { sample.format_description() }.ok_or(VideoError::Damaged)?;
    let (first, count, prefix) = parameter(&format, 0)?;
    let mut parameters = Vec::new();
    if key {
        parameters.push(first);
        for index in 1..count {
            parameters.push(parameter(&format, index)?.0);
        }
    }
    let data = unsafe { sample.data_buffer() }.ok_or(VideoError::Nothing)?;
    let mut bytes = vec![0_u8; unsafe { data.data_length() }];
    let target = NonNull::new(bytes.as_mut_ptr())
        .expect("invariant: a vector has an address")
        .cast();
    check("copy a video picture", unsafe {
        data.copy_data_bytes(0, bytes.len(), target)
    })?;
    annex_b(&parameters, &bytes, prefix).ok_or(VideoError::Damaged)
}

impl Video for MacVideo {
    fn codecs(&self) -> &[VideoCodec] {
        &[VideoCodec::H264]
    }

    fn encode(
        &mut self,
        codec: VideoCodec,
        image: &Image,
        key: bool,
        mbps: Option<u32>,
    ) -> Result<Vec<u8>, CaptureFailure> {
        match codec {
            VideoCodec::H264 => {}
            VideoCodec::Hevc | VideoCodec::Av1 => {
                unreachable!("invariant: the Mac encoder only offers H.264, not {codec:?}")
            }
        }
        let size = image.0.size().dimensions();
        let rate = bits_per_second(size, mbps);
        let mut encode = || {
            let resized = self.0.as_ref().is_none_or(|encoding| encoding.size != size);
            if resized {
                self.0 = Some(Encoding::open(size, rate)?);
            }
            let encoding = self
                .0
                .as_mut()
                .expect("invariant: the video encoder was just opened");
            encoding.limit(rate)?;
            encoding.encode(image, key || resized)
        };
        objc2::rc::autoreleasepool(|_| encode()).map_err(|error| {
            tracing::warn!(error = %diagnostics::chain(&error), "encode the desktop as video");
            self.0 = None;
            CaptureFailure::Failed
        })
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/video.rs"]
mod tests;
