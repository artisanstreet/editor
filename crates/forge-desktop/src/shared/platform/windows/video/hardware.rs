use super::{Shape, foundation::Foundation, yuv::Planes};
use std::{
    mem::ManuallyDrop,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::MediaFoundation::{
            CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
            CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
            CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
            IMFAttributes, IMFMediaBuffer, IMFMediaEventGenerator, IMFMediaType, IMFSample,
            IMFTransform, METransformHaveOutput, METransformNeedInput, MF_E_NO_EVENTS_AVAILABLE,
            MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_EVENT_TYPE, MF_LOW_LATENCY,
            MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
            MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE,
            MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
            MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
            MF_TRANSFORM_ASYNC_UNLOCK, MFMediaType_Video, MFNominalRange_16_235,
            MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
            MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
            MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High,
        },
        System::Variant::VARIANT,
    },
    core::{Error as OsError, GUID, Interface as _},
};

const FRAME_RATE: u32 = 60;
const FRAME_TIME: i64 = 10_000_000 / 60;
const WAIT: Duration = Duration::from_millis(750);
const STEP: Duration = Duration::from_micros(500);
const NEVER: u32 = 1 << 20;
const SEQUENCE: u8 = 7;

#[derive(Debug, thiserror::Error)]
pub(super) enum HardwareError {
    #[error("start Media Foundation")]
    Foundation(#[source] OsError),
    #[error("no graphics card on this computer encodes H.264")]
    Missing,
    #[error("open the H.264 encoder of the graphics card")]
    Open(#[source] OsError),
    #[error("configure the H.264 encoder of the graphics card")]
    Configure(#[source] OsError),
    #[error("encode a picture")]
    Encode(#[source] OsError),
    #[error("the graphics card did not finish a picture in time")]
    Late,
}

impl HardwareError {
    pub(super) const fn lasting(&self) -> bool {
        match self {
            Self::Foundation(_) | Self::Missing => true,
            Self::Open(_) | Self::Configure(_) | Self::Encode(_) | Self::Late => false,
        }
    }
}

struct Activation(IMFActivate);

impl Drop for Activation {
    fn drop(&mut self) {
        if let Err(error) = unsafe { self.0.ShutdownObject() } {
            tracing::debug!(%error, "close the video encoder");
        }
    }
}

pub(super) struct Encoder {
    foundation: Foundation,
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    codec: ICodecAPI,
    header: Vec<u8>,
    wanted: u32,
    ready: u32,
    frame: i64,
    _activation: Activation,
}

#[expect(
    clippy::non_send_fields_in_send_ty,
    reason = "Media Foundation objects belong to the multithreaded apartment"
)]
unsafe impl Send for Encoder {}

impl std::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encoder").finish_non_exhaustive()
    }
}

const fn pair(high: u32, low: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

fn describe(kind: &IMFMediaType, format: &GUID, shape: Shape) -> Result<(), OsError> {
    unsafe {
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, format)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(shape.width, shape.height))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(FRAME_RATE, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        for (key, value) in [
            (MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0),
            (MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
            (MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
            (MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
            (MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
        ] {
            kind.SetUINT32(&raw const key, value.cast_unsigned())?;
        }
    }
    Ok(())
}

fn prefer(codec: &ICodecAPI, setting: &GUID, value: impl Into<VARIANT>) {
    let value = value.into();
    if let Err(error) = unsafe { codec.SetValue(setting, &raw const value) } {
        tracing::debug!(%error, ?setting, "the video encoder keeps its own setting");
    }
}

fn open(
    foundation: Foundation,
    activation: Activation,
    shape: Shape,
) -> Result<Encoder, HardwareError> {
    let transform: IMFTransform =
        unsafe { activation.0.ActivateObject() }.map_err(HardwareError::Open)?;
    let attributes: IMFAttributes =
        unsafe { transform.GetAttributes() }.map_err(HardwareError::Open)?;
    unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.map_err(HardwareError::Open)?;
    if let Err(error) = unsafe { attributes.SetUINT32(&MF_LOW_LATENCY, 1) } {
        tracing::debug!(%error, "the video encoder has no low latency attribute");
    }
    let codec: ICodecAPI = transform.cast().map_err(HardwareError::Open)?;
    prefer(
        &codec,
        &CODECAPI_AVEncCommonRateControlMode,
        eAVEncCommonRateControlMode_CBR.0.cast_unsigned(),
    );
    prefer(&codec, &CODECAPI_AVEncCommonMeanBitRate, shape.rate);
    prefer(&codec, &CODECAPI_AVLowLatencyMode, true);
    prefer(&codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0_u32);
    prefer(&codec, &CODECAPI_AVEncMPVGOPSize, NEVER);
    let configure = || -> Result<IMFMediaEventGenerator, OsError> {
        let output = foundation.media_type()?;
        describe(&output, &MFVideoFormat_H264, shape)?;
        let input = foundation.media_type()?;
        describe(&input, &MFVideoFormat_NV12, shape)?;
        unsafe {
            output.SetUINT32(&MF_MT_AVG_BITRATE, shape.rate)?;
            output.SetUINT32(
                &MF_MT_MPEG2_PROFILE,
                eAVEncH264VProfile_High.0.cast_unsigned(),
            )?;
            transform.SetOutputType(0, &output, 0)?;
            transform.SetInputType(0, &input, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        transform.cast()
    };
    let events = configure().map_err(HardwareError::Configure)?;
    Ok(Encoder {
        foundation,
        transform,
        events,
        codec,
        header: Vec::new(),
        wanted: 0,
        ready: 0,
        frame: 0,
        _activation: activation,
    })
}

fn has_sequence(stream: &[u8]) -> bool {
    stream
        .windows(4)
        .any(|bytes| matches!(bytes, [0, 0, 1, kind] if kind & 0x1f == SEQUENCE))
}

fn read(buffer: &IMFMediaBuffer) -> Result<Vec<u8>, OsError> {
    let mut bytes = std::ptr::null_mut();
    let mut length = 0;
    unsafe { buffer.Lock(&raw mut bytes, None, Some(&raw mut length)) }?;
    let copied = unsafe { std::slice::from_raw_parts(bytes, length as usize) }.to_vec();
    unsafe { buffer.Unlock() }?;
    Ok(copied)
}

impl Encoder {
    pub(super) fn open(shape: Shape) -> Result<Self, HardwareError> {
        let foundation = Foundation::get().map_err(HardwareError::Foundation)?;
        let mut failure = HardwareError::Missing;
        for encoder in foundation.encoders().map_err(HardwareError::Foundation)? {
            match open(foundation, Activation(encoder), shape) {
                Ok(encoder) => {
                    tracing::info!(?shape, "encode video on the graphics card");
                    return Ok(encoder);
                }
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }

    fn listen(&mut self) -> Result<bool, OsError> {
        let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(event) => event,
            Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(false),
            Err(error) => return Err(error),
        };
        unsafe { event.GetStatus() }?.ok()?;
        let kind = MF_EVENT_TYPE(unsafe { event.GetType() }?.cast_signed());
        if kind == METransformNeedInput {
            self.wanted += 1;
        } else if kind == METransformHaveOutput {
            self.ready += 1;
        }
        Ok(true)
    }

    fn until(&mut self, done: impl Fn(&Self) -> bool) -> Result<(), HardwareError> {
        let deadline = Instant::now() + WAIT;
        while !done(self) {
            if !self.listen().map_err(HardwareError::Encode)? {
                if Instant::now() >= deadline {
                    return Err(HardwareError::Late);
                }
                std::thread::sleep(STEP);
            }
        }
        Ok(())
    }

    fn sample(&self, planes: &Planes) -> Result<IMFSample, OsError> {
        let luma = planes.luma.len();
        let bytes = luma + planes.blue.len() * 2;
        let length = u32::try_from(bytes).expect("invariant: a picture fits in u32");
        let buffer = self.foundation.buffer(length)?;
        let mut start = std::ptr::null_mut();
        unsafe { buffer.Lock(&raw mut start, None, None) }?;
        let picture = unsafe { std::slice::from_raw_parts_mut(start, bytes) };
        let (bright, color) = picture.split_at_mut(luma);
        bright.copy_from_slice(&planes.luma);
        for ((pair, blue), red) in color
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(&planes.blue)
            .zip(&planes.red)
        {
            *pair = [*blue, *red];
        }
        unsafe { buffer.Unlock() }?;
        unsafe { buffer.SetCurrentLength(length) }?;
        let sample = self.foundation.sample()?;
        unsafe {
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.frame * FRAME_TIME)?;
            sample.SetSampleDuration(FRAME_TIME)?;
        }
        Ok(sample)
    }

    fn output(&self) -> Result<Option<Vec<u8>>, OsError> {
        let stream = unsafe { self.transform.GetOutputStreamInfo(0) }?;
        let provided = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0
            | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
            .cast_unsigned();
        let sample = if stream.dwFlags & provided == 0 {
            let sample = self.foundation.sample()?;
            unsafe { sample.AddBuffer(&self.foundation.buffer(stream.cbSize)?) }?;
            Some(sample)
        } else {
            None
        };
        let mut output = [MFT_OUTPUT_DATA_BUFFER {
            pSample: ManuallyDrop::new(sample),
            ..MFT_OUTPUT_DATA_BUFFER::default()
        }];
        let mut status = 0;
        let processed = unsafe {
            self.transform
                .ProcessOutput(0, &mut output, &raw mut status)
        };
        let [mut output] = output;
        let sample = unsafe { ManuallyDrop::take(&mut output.pSample) };
        drop(unsafe { ManuallyDrop::take(&mut output.pEvents) });
        match processed {
            Ok(()) => {}
            Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                let changed = unsafe { self.transform.GetOutputAvailableType(0, 0) }?;
                unsafe { self.transform.SetOutputType(0, &changed, 0) }?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        read(&unsafe { sample.ConvertToContiguousBuffer() }?).map(Some)
    }

    fn sequence(&mut self) -> Result<(), OsError> {
        let kind = unsafe { self.transform.GetOutputCurrentType(0) }?;
        let length = unsafe { kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) }?;
        self.header = vec![0; length as usize];
        unsafe { kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut self.header, None) }
    }

    pub(super) fn encode(&mut self, planes: &Planes, key: bool) -> Result<Vec<u8>, HardwareError> {
        self.until(|encoder| encoder.wanted > 0)?;
        if key {
            let value = VARIANT::from(1_u32);
            unsafe {
                self.codec
                    .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &raw const value)
            }
            .map_err(HardwareError::Encode)?;
        }
        let sample = self.sample(planes).map_err(HardwareError::Encode)?;
        unsafe { self.transform.ProcessInput(0, &sample, 0) }.map_err(HardwareError::Encode)?;
        self.wanted -= 1;
        self.frame += 1;
        let deadline = Instant::now() + WAIT;
        let mut stream = loop {
            self.until(|encoder| encoder.ready > 0)?;
            self.ready -= 1;
            match self.output().map_err(HardwareError::Encode)? {
                Some(stream) if !stream.is_empty() => break stream,
                Some(_) | None if Instant::now() >= deadline => return Err(HardwareError::Late),
                Some(_) | None => {}
            }
        };
        if key && !has_sequence(&stream) {
            if self.header.is_empty() {
                self.sequence().map_err(HardwareError::Encode)?;
            }
            stream.splice(0..0, self.header.iter().copied());
        }
        Ok(stream)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if let Err(error) = unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
        } {
            tracing::debug!(%error, "end the video stream");
        }
    }
}
