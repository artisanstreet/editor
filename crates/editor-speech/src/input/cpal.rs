use super::{Device, DeviceId, Input, Interruption, Resampler, until_interrupted};
use crate::voice::Feed;
use ::cpal::{
    ErrorKind, FromSample, Sample as _, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _},
};
use crossbeam_channel::Receiver;
use std::{num::NonZeroU32, time::Duration};

const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("Couldn’t list microphones")]
    Enumerate(#[source] ::cpal::Error),
    #[error("Couldn’t identify a microphone")]
    Identify(#[source] ::cpal::Error),
    #[error("Couldn’t read the microphone name")]
    Describe(#[source] ::cpal::Error),
}

pub fn devices() -> Result<Vec<Device>, ListError> {
    ::cpal::default_host()
        .input_devices()
        .map_err(ListError::Enumerate)?
        .map(|device| {
            let id = DeviceId(device.id().map_err(ListError::Identify)?.to_string());
            let name = device
                .description()
                .map_err(ListError::Describe)?
                .name()
                .to_owned();
            Ok(Device { id, name })
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[cfg(target_os = "ios")]
    #[error("Couldn’t use the microphone. Check that Artisan may use it in Settings.")]
    Session(#[source] editor_audio::session::SessionError),
    #[error("No microphone is connected.")]
    NoDevice,
    #[error("The saved microphone is unavailable.")]
    InvalidId(#[source] ::cpal::Error),
    #[error("Couldn’t read the microphone format.")]
    Format(#[source] ::cpal::Error),
    #[error("This microphone format is unsupported ({format:?}).")]
    Unsupported { format: SampleFormat },
    #[error("Couldn’t open the microphone. Check your microphone permissions.")]
    Open(#[source] ::cpal::Error),
    #[error("Couldn’t start the microphone. Check your microphone permissions.")]
    Start(#[source] ::cpal::Error),
    #[error("The microphone stopped responding.")]
    Lost(#[source] ::cpal::Error),
    #[error("The microphone isn’t sending any sound.")]
    Silent,
}

#[must_use]
pub fn ends_recording(error: &::cpal::Error) -> bool {
    !matches!(
        error.kind(),
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
    )
}

#[cfg(windows)]
const fn buffered(config: StreamConfig) -> StreamConfig {
    StreamConfig {
        buffer_size: ::cpal::BufferSize::Fixed(config.sample_rate / 2),
        ..config
    }
}

#[cfg(not(windows))]
const fn buffered(config: StreamConfig) -> StreamConfig {
    config
}

pub(crate) fn record(input: &Input, stop: &Receiver<()>, feed: &Feed) -> Result<(), CaptureError> {
    #[cfg(target_os = "ios")]
    editor_audio::session::record().map_err(CaptureError::Session)?;
    let host = ::cpal::default_host();
    let device = match input {
        Input::System => host.default_input_device(),
        Input::Device(id) => host.device_by_id(&id.0.parse().map_err(CaptureError::InvalidId)?),
    }
    .ok_or(CaptureError::NoDevice)?;
    let format = device
        .default_input_config()
        .map_err(CaptureError::Format)?;
    let config = buffered(format.config());
    let (disconnect, disconnected) = crossbeam_channel::bounded(1);
    macro_rules! capture {
        ($sample:ty) => {
            stream::<$sample>(&device, config, feed.clone(), disconnect)?
        };
    }
    let stream = match format.sample_format() {
        SampleFormat::I8 => capture!(i8),
        SampleFormat::I16 => capture!(i16),
        SampleFormat::I24 => capture!(::cpal::I24),
        SampleFormat::I32 => capture!(i32),
        SampleFormat::I64 => capture!(i64),
        SampleFormat::U8 => capture!(u8),
        SampleFormat::U16 => capture!(u16),
        SampleFormat::U24 => capture!(::cpal::U24),
        SampleFormat::U32 => capture!(u32),
        SampleFormat::U64 => capture!(u64),
        SampleFormat::F32 => capture!(f32),
        SampleFormat::F64 => capture!(f64),
        format @ (SampleFormat::DsdU8 | SampleFormat::DsdU16 | SampleFormat::DsdU32 | _) => {
            return Err(CaptureError::Unsupported { format });
        }
    };
    if !feed.active() {
        return Ok(());
    }
    stream.play().map_err(CaptureError::Start)?;
    match until_interrupted(stop, &disconnected, feed) {
        Interruption::Stopped => Ok(()),
        Interruption::Lost(error) => Err(CaptureError::Lost(error)),
        Interruption::Silent => Err(CaptureError::Silent),
    }
}

fn stream<T: SizedSample>(
    device: &::cpal::Device,
    config: StreamConfig,
    feed: Feed,
    error: crossbeam_channel::Sender<::cpal::Error>,
) -> Result<Stream, CaptureError>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let count = f32::from(config.channels);
    let mut resampler = Resampler::new(
        NonZeroU32::new(config.sample_rate)
            .expect("invariant: microphone sample rates are positive"),
    );
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data, _| {
                for frame in data.chunks_exact(channels) {
                    let mono = frame.iter().copied().map(f32::from_sample).sum::<f32>() / count;
                    resampler.push(mono, |samples| feed.push(samples));
                }
            },
            move |source| {
                if !ends_recording(&source) {
                    tracing::debug!(%source, "microphone kept recording after a glitch");
                } else if error.try_send(source).is_err() {
                    tracing::debug!("microphone disconnect already reported or recording ended");
                }
            },
            Some(OPEN_TIMEOUT),
        )
        .map_err(CaptureError::Open)
}
