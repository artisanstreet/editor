use super::{Detector, Signal};
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no output-only audio device available")]
    NoOutput,
    #[error("inspect playback format")]
    Format(#[source] cpal::Error),
    #[error("unsupported playback format {0:?}")]
    Unsupported(cpal::SampleFormat),
    #[error("open system audio loopback")]
    Open(#[source] cpal::Error),
    #[error("start system audio loopback")]
    Start(#[source] cpal::Error),
    #[error("system playback changed")]
    Changed(#[source] cpal::Error),
}
pub(super) fn run(
    output: Arc<Signal>,
    stop: &crossbeam_channel::Receiver<()>,
) -> Result<(), Error> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or(Error::NoOutput)?;
    if device.supports_input() {
        return Err(Error::NoOutput);
    }
    let default = device.default_output_config().map_err(Error::Format)?;
    let config = default.config();
    let mut detector = Detector::new(config.sample_rate);
    let channels = usize::from(config.channels);
    let (errors, failure) = crossbeam_channel::unbounded();
    let stopped = move |error| {
        if let Err(crossbeam_channel::SendError(_closed)) = errors.send(error) {
            drop(_closed)
        }
    };
    macro_rules! stream {
        ($ty:ty) => {
            device.build_input_stream::<$ty, _, _>(
                config,
                move |data, _| {
                    for frame in data.chunks_exact(channels) {
                        let mono = frame
                            .iter()
                            .map(|&v| cpal::Sample::to_sample::<f32>(v))
                            .sum::<f32>()
                            / channels as f32;
                        if let Some(beat) = detector.sample(mono) {
                            output.push(beat)
                        }
                    }
                },
                stopped,
                None,
            )
        };
    }
    let stream = match default.sample_format() {
        cpal::SampleFormat::F32 => stream!(f32),
        cpal::SampleFormat::I16 => stream!(i16),
        cpal::SampleFormat::I32 => stream!(i32),
        cpal::SampleFormat::F64 => stream!(f64),
        format => return Err(Error::Unsupported(format)),
    }
    .map_err(Error::Open)?;
    stream.play().map_err(Error::Start)?;
    crossbeam_channel::select! {
        recv(stop)->_stop=>Ok(()),
        recv(failure)->err=>Err(Error::Changed(err.expect("invariant: active audio stream owns the error channel"))),
    }
}
