use super::{Device, DeviceId, Input, Interruption, Resampler, until_interrupted};
use crate::voice::Feed;
use crossbeam_channel::Receiver;
use futures::executor::block_on;
use pulseaudio::{
    Client, ClientError,
    protocol::{ChannelMap, RecordStreamParams, SampleFormat, SampleSpec, stream::BufferAttr},
};
use std::{convert::Infallible, ffi::CString, num::NonZeroU32};

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("Can’t reach the system audio service.")]
    Connect(#[source] ClientError),
    #[error("Couldn’t list microphones.")]
    Sources(#[source] ClientError),
}

pub fn devices() -> Result<Vec<Device>, ListError> {
    let client = Client::from_env(c"Artisan Editor").map_err(ListError::Connect)?;
    let sources = block_on(client.list_sources()).map_err(ListError::Sources)?;
    Ok(sources
        .into_iter()
        .filter(|source| source.monitor_of_sink_index.is_none())
        .map(|source| Device {
            id: DeviceId(source.name.to_string_lossy().into_owned()),
            name: source
                .description
                .as_ref()
                .unwrap_or(&source.name)
                .to_string_lossy()
                .into_owned(),
        })
        .collect())
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("Can’t reach the system audio service.")]
    Connect(#[source] ClientError),
    #[error("The saved microphone is unavailable.")]
    InvalidId(#[source] std::ffi::NulError),
    #[error("Couldn’t open the microphone. Check your microphone permissions.")]
    Open(#[source] ClientError),
    #[error("Couldn’t stop the microphone.")]
    Stop(#[source] ClientError),
    #[error("The microphone isn’t sending any sound.")]
    Silent,
}

pub(crate) fn record(input: &Input, stop: &Receiver<()>, feed: &Feed) -> Result<(), CaptureError> {
    let client = Client::from_env(c"Artisan Editor").map_err(CaptureError::Connect)?;
    let source_name = match input {
        Input::System => None,
        Input::Device(id) => Some(CString::new(id.0.as_bytes()).map_err(CaptureError::InvalidId)?),
    };
    let params = RecordStreamParams {
        sample_spec: SampleSpec {
            format: SampleFormat::Float32Le,
            channels: 1,
            sample_rate: 16_000,
        },
        channel_map: ChannelMap::mono(),
        source_name,
        buffer_attr: BufferAttr {
            fragment_size: 1280,
            ..BufferAttr::default()
        },
        ..RecordStreamParams::default()
    };
    if !feed.active() {
        return Ok(());
    }
    let sink = feed.clone();
    let mut resampler =
        Resampler::new(NonZeroU32::new(16_000).expect("invariant: speech sample rate is positive"));
    let callback = move |bytes: &[u8]| {
        for &bytes in bytes.as_chunks::<4>().0 {
            let value = f32::from_le_bytes(bytes);
            resampler.push(value, |samples| sink.push(samples));
        }
    };
    let stream =
        block_on(client.create_record_stream(params, callback)).map_err(CaptureError::Open)?;
    match until_interrupted(stop, &crossbeam_channel::never::<Infallible>(), feed) {
        Interruption::Stopped => block_on(stream.delete()).map_err(CaptureError::Stop),
        Interruption::Silent => Err(CaptureError::Silent),
        Interruption::Lost(never) => match never {},
    }
}
