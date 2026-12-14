use crate::decode::{SeekAudioError, StreamDecoder};
use crate::output::Output;
use crate::state::Shared;
use crossbeam_channel::{Receiver, Sender, bounded, select};
use std::sync::Arc;
use std::time::Duration;

pub(crate) enum PcmEvent {
    Data { epoch: u64, samples: Vec<f32> },
    End { epoch: u64 },
}
pub(crate) struct StreamState {
    pub(crate) pcm: Receiver<PcmEvent>,
    pub(crate) signal: Sender<()>,
    pub(crate) epoch: u64,
    pub(crate) seek: Option<Duration>,
    pub(crate) duration: Option<Duration>,
    pub(crate) start: usize,
    pub(crate) ended: bool,
}
impl StreamState {
    pub(crate) const fn new(
        pcm: Receiver<PcmEvent>,
        signal: Sender<()>,
        duration: Option<Duration>,
    ) -> Self {
        Self {
            pcm,
            signal,
            epoch: 0,
            seek: None,
            duration,
            start: 0,
            ended: false,
        }
    }
}
#[derive(Debug, thiserror::Error)]
pub(crate) enum StartStreamError {
    #[error("Audio contains no samples")]
    Empty,
}

const QUEUE_CHUNKS: usize = 8;

pub(crate) fn play(
    shared: &Arc<Shared>,
    generation: u64,
    mut decoder: StreamDecoder,
    position: Duration,
) {
    let position = crate::play_offset(position, decoder.duration);
    if !position.is_zero()
        && let Err(error) = decoder.seek(position)
    {
        shared.lock().fail(generation, &error);
        return;
    }
    let first = match decoder.chunk() {
        Ok(samples) if !samples.is_empty() => decoder.audio(samples),
        Ok(_) => {
            shared.lock().fail(generation, &StartStreamError::Empty);
            return;
        }
        Err(error) => {
            shared.lock().fail(generation, &error);
            return;
        }
    };
    let (pcm, received) = bounded(QUEUE_CHUNKS);
    let (signal, commands) = bounded(1);
    let mut state = StreamState::new(received, signal, decoder.duration);
    state.start = first.absolute_frame_at(position);
    {
        let mut inner = shared.lock();
        let Some(format) = inner.stream_ready(generation, first, state) else {
            return;
        };
        match Output::open(Arc::clone(shared), generation, format) {
            Ok(output) => inner.attach(output),
            Err(error) => {
                inner.fail(generation, &error);
                return;
            }
        }
        drop(inner);
    }
    produce(shared, generation, &mut decoder, &pcm, &commands);
}

fn produce(
    shared: &Shared,
    generation: u64,
    decoder: &mut StreamDecoder,
    pcm: &Sender<PcmEvent>,
    commands: &Receiver<()>,
) {
    let mut epoch = 0;
    let mut ended = false;
    loop {
        if ended {
            if commands.recv().is_err() {
                return;
            }
            match apply_seek(shared, generation, decoder) {
                Ok(Some(next)) => {
                    epoch = next;
                    ended = false;
                }
                Ok(None) => continue,
                Err(error) => {
                    shared.lock().fail(generation, &error);
                    return;
                }
            }
        }
        if commands.try_recv().is_ok() {
            match apply_seek(shared, generation, decoder) {
                Ok(Some(next)) => epoch = next,
                Ok(None) => {}
                Err(error) => {
                    shared.lock().fail(generation, &error);
                    return;
                }
            }
        }
        if !shared.lock().is_current(generation) {
            return;
        }
        let samples = match decoder.chunk() {
            Ok(samples) => samples,
            Err(error) => {
                shared.lock().fail(generation, &error);
                return;
            }
        };
        let eof = samples.is_empty();
        let event = if eof {
            PcmEvent::End { epoch }
        } else {
            PcmEvent::Data { epoch, samples }
        };
        select! {
            send(pcm, event) -> result => { if result.is_err() { return; } ended = eof; }
            recv(commands) -> command => {
                if command.is_err() { return; }
                match apply_seek(shared, generation, decoder) {
                    Ok(Some(next)) => { epoch = next; ended = false; }
                    Ok(None) => {}
                    Err(error) => { shared.lock().fail(generation, &error); return; }
                }
            }
        }
    }
}
fn apply_seek(
    shared: &Shared,
    generation: u64,
    decoder: &mut StreamDecoder,
) -> Result<Option<u64>, SeekAudioError> {
    let Some((epoch, position)) = shared.lock().take_seek(generation) else {
        return Ok(None);
    };
    decoder.seek(position)?;
    Ok(Some(epoch))
}
