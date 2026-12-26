#![expect(
    unsafe_code,
    reason = "Media Foundation decodes the video through its COM interfaces"
)]

use super::{
    worker::{Machine, Worker},
    yuv::{Planes, to_rgba},
};
use artisan_api::desktop::shared::Extent;
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Media::MediaFoundation::{
            CLSID_MSH264DecoderMFT, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform,
            MF_E_NO_MORE_TYPES, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
            MF_LOW_LATENCY, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
            MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_VERSION, MFCreateMediaType, MFCreateMemoryBuffer,
            MFCreateSample, MFMediaType_Video, MFSTARTUP_LITE, MFShutdown, MFStartup,
            MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264,
            MFVideoFormat_NV12, MFVideoInterlace_Progressive,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
    },
    core::Error,
};

const FRAME_TICKS: i64 = 10_000_000 / 60;

#[derive(Debug, thiserror::Error)]
pub(in crate::core::desktop) enum DecodeError {
    #[error("{step} for the remote video")]
    Windows {
        step: &'static str,
        #[source]
        source: Error,
    },
    #[error("the decoded video frame is smaller than the remote screen")]
    Short,
    #[error("the video decoder offers no NV12 output")]
    Format,
    #[error("start the video decoder thread")]
    Thread(#[source] std::io::Error),
    #[error("the video decoder stopped")]
    Stopped,
}

fn at(step: &'static str) -> impl Fn(Error) -> DecodeError {
    move |source| DecodeError::Windows { step, source }
}

struct Platform;

impl Platform {
    fn enter() -> Result<Self, DecodeError> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(at("start COM"))?;
        if let Err(source) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) } {
            unsafe { CoUninitialize() };
            return Err(at("start Media Foundation")(source));
        }
        Ok(Self)
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        if let Err(error) = unsafe { MFShutdown() } {
            tracing::debug!(%error, "stop Media Foundation");
        }
        unsafe { CoUninitialize() };
    }
}

#[derive(Clone, Copy)]
struct Shape {
    stride: usize,
    rows: usize,
}

struct DecodeSession {
    transform: IMFTransform,
    extent: Extent,
    shape: Shape,
    time: i64,
    _platform: Platform,
}

pub(super) struct Decoder(Worker);

pub(super) async fn available() -> bool {
    let probe = crate::core::runtime::spawn_blocking(|| {
        let _platform = Platform::enter()?;
        create().map(drop)
    })
    .await
    .expect("invariant: looking for a video decoder does not panic");
    match probe {
        Ok(()) => true,
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "find a decoder for remote desktop video");
            false
        }
    }
}

fn create() -> Result<IMFTransform, DecodeError> {
    unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) }
        .map_err(at("create the H.264 decoder"))
}

impl Decoder {
    pub(super) fn start(extent: Extent) -> Result<Self, DecodeError> {
        Worker::start(move || DecodeSession::open(extent)).map(Self)
    }

    pub(super) async fn decode(&self, access_unit: &[u8]) -> Result<Option<Vec<u8>>, DecodeError> {
        self.0.decode(access_unit).await
    }
}

fn input_type(extent: Extent) -> Result<IMFMediaType, Error> {
    let size = u64::from(extent.width.next_multiple_of(2)) << 32
        | u64::from(extent.height.next_multiple_of(2));
    let progressive = u32::try_from(MFVideoInterlace_Progressive.0)
        .expect("invariant: the progressive interlace mode is positive");
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, progressive)?;
        Ok(kind)
    }
}

fn choose_output(transform: &IMFTransform) -> Result<Shape, DecodeError> {
    let failed = at("choose the decoded picture format");
    for index in 0.. {
        let kind = match unsafe { transform.GetOutputAvailableType(0, index) } {
            Ok(kind) => kind,
            Err(error) if error.code() == MF_E_NO_MORE_TYPES => return Err(DecodeError::Format),
            Err(error) => return Err(failed(error)),
        };
        if unsafe { kind.GetGUID(&MF_MT_SUBTYPE) }.map_err(&failed)? != MFVideoFormat_NV12 {
            continue;
        }
        unsafe { transform.SetOutputType(0, &kind, 0) }.map_err(&failed)?;
        let size = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE) }.map_err(&failed)?;
        let width = usize::try_from(size >> 32).expect("invariant: a frame width fits usize");
        let rows =
            usize::try_from(size & 0xffff_ffff).expect("invariant: a frame height fits usize");
        let stride = match unsafe { kind.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
            Ok(stride) => stride as usize,
            Err(error) => {
                tracing::debug!(%error, "the decoder reports no stride, so rows are packed");
                width
            }
        };
        return Ok(Shape { stride, rows });
    }
    Err(DecodeError::Format)
}

impl DecodeSession {
    fn open(extent: Extent) -> Result<Self, DecodeError> {
        let platform = Platform::enter()?;
        let transform = create()?;
        let failed = at("prepare the H.264 decoder");
        unsafe {
            transform
                .GetAttributes()
                .and_then(|attributes| attributes.SetUINT32(&MF_LOW_LATENCY, 1))
                .map_err(&failed)?;
            let input = input_type(extent).map_err(&failed)?;
            transform.SetInputType(0, &input, 0).map_err(&failed)?;
        }
        let shape = choose_output(&transform)?;
        for message in [
            MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        ] {
            unsafe { transform.ProcessMessage(message, 0) }.map_err(&failed)?;
        }
        Ok(Self {
            transform,
            extent,
            shape,
            time: 0,
            _platform: platform,
        })
    }

    fn sample(&mut self, access_unit: &[u8]) -> Result<IMFSample, Error> {
        let length = u32::try_from(access_unit.len())
            .expect("invariant: a remote video frame is under 64 MB");
        unsafe {
            let buffer = MFCreateMemoryBuffer(length)?;
            let mut start = std::ptr::null_mut();
            buffer.Lock(&raw mut start, None, None)?;
            std::ptr::copy_nonoverlapping(access_unit.as_ptr(), start, access_unit.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.time)?;
            sample.SetSampleDuration(FRAME_TICKS)?;
            self.time += FRAME_TICKS;
            Ok(sample)
        }
    }

    fn receive(&mut self) -> Result<Option<IMFSample>, DecodeError> {
        let failed = at("decode a frame");
        loop {
            let info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(&failed)?;
            let provides = u32::try_from(MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0)
                .expect("invariant: the output stream flag is positive");
            let sample = if info.dwFlags & provides == 0 {
                let empty = || unsafe {
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                    Ok(sample)
                };
                Some(empty().map_err(&failed)?)
            } else {
                None
            };
            let mut outputs = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(sample),
                ..Default::default()
            }];
            let mut status = 0;
            let result = unsafe {
                self.transform
                    .ProcessOutput(0, &mut outputs, &raw mut status)
            };
            let [output] = outputs;
            let sample = ManuallyDrop::into_inner(output.pSample);
            drop(ManuallyDrop::into_inner(output.pEvents));
            match result {
                Ok(()) => return Ok(sample),
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.shape = choose_output(&self.transform)?;
                }
                Err(error) => return Err(failed(error)),
            }
        }
    }

    fn picture(&self, buffer: &IMFMediaBuffer) -> Result<Vec<u8>, DecodeError> {
        let failed = at("read a decoded frame");
        let mut start = std::ptr::null_mut();
        let mut length = 0;
        unsafe { buffer.Lock(&raw mut start, None, Some(&raw mut length)) }.map_err(&failed)?;
        let bytes = unsafe { std::slice::from_raw_parts(start, length as usize) };
        let rgba = Planes::interleaved(bytes, self.shape.stride, self.shape.rows)
            .and_then(|planes| to_rgba(&planes, self.extent));
        unsafe { buffer.Unlock() }.map_err(&failed)?;
        rgba.ok_or(DecodeError::Short)
    }
}

impl Machine for DecodeSession {
    fn decode(&mut self, access_unit: &[u8]) -> Result<Option<Vec<u8>>, DecodeError> {
        let failed = at("send video to the decoder");
        let sample = self.sample(access_unit).map_err(&failed)?;
        unsafe { self.transform.ProcessInput(0, &sample, 0) }.map_err(&failed)?;
        let mut latest = None;
        while let Some(sample) = self.receive()? {
            latest = Some(sample);
        }
        let Some(sample) = latest else {
            return Ok(None);
        };
        let buffer =
            unsafe { sample.ConvertToContiguousBuffer() }.map_err(at("read a decoded frame"))?;
        self.picture(&buffer).map(Some)
    }
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/platform.rs"]
mod tests;
