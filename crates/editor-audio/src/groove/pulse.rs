use super::{Detector, Signal};
use crate::pulse;
use futures::executor::block_on;
use pulseaudio::protocol::{self, stream::BufferAttr};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connect to the computer's audio service")]
    Connect(#[source] pulse::ConnectError),
    #[error("resolve the active speaker output")]
    Output(#[source] pulseaudio::ClientError),
    #[error("no playback monitor for sink {0}")]
    NoMonitor(u32),
    #[error("monitor playback on source {index}")]
    Stream {
        index: u32,
        #[source]
        source: pulseaudio::ClientError,
    },
}

pub(super) fn run(
    output: Arc<Signal>,
    stop: &crossbeam_channel::Receiver<()>,
) -> Result<(), Error> {
    let client = pulse::connect().map_err(Error::Connect)?;
    let sink = block_on(client.sink_info_by_name(protocol::DEFAULT_SINK.to_owned()))
        .map_err(Error::Output)?;
    let index = sink
        .monitor_source_index
        .ok_or(Error::NoMonitor(sink.index))?;
    let params = protocol::RecordStreamParams {
        source_index: Some(index),
        sample_spec: protocol::SampleSpec {
            format: protocol::SampleFormat::Float32Le,
            channels: 1,
            sample_rate: 24000,
        },
        channel_map: protocol::ChannelMap::mono(),
        buffer_attr: BufferAttr {
            fragment_size: 960,
            ..BufferAttr::default()
        },
        ..Default::default()
    };
    let mut detector = Detector::new(24000);
    let stream = block_on(client.create_record_stream(params, move |bytes: &[u8]| {
        for s in bytes.as_chunks::<4>().0 {
            if let Some(beat) = detector.sample(f32::from_le_bytes([s[0], s[1], s[2], s[3]])) {
                output.push(beat);
            }
        }
    }))
    .map_err(|source| Error::Stream { index, source })?;
    match stop.recv() {
        Ok(()) | Err(crossbeam_channel::RecvError) => drop(stream),
    }
    Ok(())
}
