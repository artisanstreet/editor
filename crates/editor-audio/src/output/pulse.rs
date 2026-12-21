use std::ffi::CString;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use futures::executor::block_on;
use pulseaudio::AsPlaybackSource as _;
use pulseaudio::protocol::stream::BufferAttr;
use pulseaudio::protocol::{
    self, ChannelMap, ChannelVolume, PlaybackStreamParams, Prop, SampleFormat, SampleSpec,
};

use super::{Command, Format, control};
use crate::pulse::{ConnectError, connect};
use crate::state::Shared;

#[derive(Debug, thiserror::Error)]
pub(super) enum RunError {
    #[error("No audio output")]
    Connect(#[from] ConnectError),
    #[error("No audio output: {channels} channels")]
    Channels {
        channels: usize,
        #[source]
        source: std::num::TryFromIntError,
    },
    #[error("No audio output: PulseAudio refused the stream")]
    Stream(#[source] pulseaudio::ClientError),
    #[error("Audio output stopped")]
    Stopped(#[source] pulseaudio::ClientError),
}

const SAMPLE_BYTES: usize = 4;

const BUFFER_DIVISOR: u32 = 10;

pub(super) fn run(
    shared: &Arc<Shared>,
    generation: u64,
    format: &Format,
    commands: &Receiver<Command>,
) -> Result<(), RunError> {
    let client = connect()?;
    let channels = u8::try_from(format.channels).map_err(|source| RunError::Channels {
        channels: format.channels,
        source,
    })?;
    let frame_bytes = format.channels * SAMPLE_BYTES;
    let target = format.rate.saturating_mul(u32::from(channels) * 4) / BUFFER_DIVISOR;
    let mut params = PlaybackStreamParams {
        sample_spec: SampleSpec {
            format: SampleFormat::Float32Le,
            channels,
            sample_rate: format.rate,
        },
        channel_map: if channels == 1 {
            ChannelMap::mono()
        } else {
            ChannelMap::stereo()
        },
        cvolume: Some(ChannelVolume::norm(channels)),
        sink_name: Some(protocol::DEFAULT_SINK.to_owned()),
        buffer_attr: BufferAttr {
            max_length: u32::MAX,
            target_length: target,
            pre_buffering: u32::MAX,
            minimum_request_length: target / 4,
            fragment_size: u32::MAX,
        },
        ..PlaybackStreamParams::default()
    };
    if let Some(title) = format.title.as_deref().map(|title| {
        CString::new(title.replace('\0', "")).expect("invariant: NULs were removed from the title")
    }) {
        params.props.set(Prop::MediaName, title);
    }

    let source = {
        let shared = Arc::clone(shared);
        let channels = format.channels;
        let mut scratch = Vec::new();
        let mut phase = 0.0;
        move |bytes: &mut [u8]| {
            let whole = bytes.len() / frame_bytes * frame_bytes;
            if whole == 0 {
                bytes.fill(0);
                return bytes.len();
            }
            scratch.resize(whole / SAMPLE_BYTES, 0.0);
            shared
                .lock()
                .fill(generation, &mut scratch, channels, 1.0, &mut phase);
            for (chunk, sample) in bytes
                .as_chunks_mut::<SAMPLE_BYTES>()
                .0
                .iter_mut()
                .zip(&scratch)
            {
                chunk.copy_from_slice(&sample.to_le_bytes());
            }
            whole
        }
    };
    let stream = block_on(client.create_playback_stream(params, source.as_playback_source()))
        .map_err(RunError::Stream)?;

    let stopped = RunError::Stopped;
    let result = control(
        shared,
        generation,
        commands,
        true,
        |running| {
            if running {
                block_on(stream.uncork()).map_err(stopped)
            } else {
                block_on(stream.cork()).map_err(stopped)
            }
        },
        || block_on(stream.flush()).map_err(stopped),
    );
    drop(client);
    drop(stream);
    result
}
