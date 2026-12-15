use std::cell::{RefCell, RefMut};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use js_sys::{Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AudioBuffer, AudioBufferSourceNode, AudioContext};

use super::{PlaybackState, Snapshot};

#[derive(Debug, thiserror::Error)]
enum AudioError {
    #[error("open browser audio: {message}")]
    Context { message: String },
    #[error("decode this audio in the browser: {message}")]
    Decode { message: String },
    #[error("the browser could not start playback: {message}")]
    Playback { message: String },
}

fn message(error: &JsValue) -> String {
    match js_sys::Reflect::get(error, &JsValue::from_str("message")) {
        Ok(value) => value.as_string(),
        Err(_) => None,
    }
    .or_else(|| error.as_string())
    .unwrap_or_else(|| String::from("the browser supplied no details"))
}

#[derive(Clone, Default)]
pub struct Player {
    inner: Rc<RefCell<Inner>>,
}

impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player")
            .field("snapshot", &self.snapshot())
            .finish()
    }
}

struct Gain(f32);

impl Default for Gain {
    fn default() -> Self {
        Self(1.0)
    }
}

#[derive(Default)]
struct Inner {
    sequence: u64,
    gain: Gain,
    context: Option<AudioContext>,
    phase: Phase,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Loading(PathBuf),
    Failed {
        track: PathBuf,
        error: AudioError,
    },
    Ready(Track),
}

struct Track {
    path: PathBuf,
    buffer: AudioBuffer,
    playback: Playback,
}

enum Playback {
    Paused(Duration),
    Playing(Playing),
    Ended,
}

struct Playing {
    node: AudioBufferSourceNode,
    gain: web_sys::GainNode,
    started: f64,
    offset: Duration,
}

impl Drop for Playing {
    fn drop(&mut self) {
        let source: &web_sys::AudioScheduledSourceNode = self.node.as_ref();
        if let Err(error) = source.stop() {
            web_sys::console::debug_1(&error);
        }
        if let Err(error) = self.node.disconnect() {
            web_sys::console::debug_1(&error);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.phase = Phase::Idle;
        if let Some(context) = &self.context {
            match context.close() {
                Ok(closing) => {
                    drop(artisan_runtime::spawn(async move {
                        if let Err(error) = JsFuture::from(closing).await {
                            web_sys::console::debug_1(&error);
                        }
                    }));
                }
                Err(error) => web_sys::console::debug_1(&error),
            }
        }
    }
}

fn position(started: &Playing, context: &AudioContext, duration: Duration) -> Duration {
    let elapsed = (context.current_time() - started.started).clamp(0.0, duration.as_secs_f64());
    (started.offset + Duration::from_secs_f64(elapsed)).min(duration)
}

fn duration(buffer: &AudioBuffer) -> Duration {
    Duration::from_secs_f64(buffer.duration().max(0.0))
}

fn start(
    context: &AudioContext,
    buffer: &AudioBuffer,
    offset: Duration,
    level: f32,
) -> Result<Playback, AudioError> {
    if offset >= duration(buffer) {
        return Ok(Playback::Ended);
    }
    let failure = |error| AudioError::Playback {
        message: message(&error),
    };
    let node = context.create_buffer_source().map_err(failure)?;
    node.set_buffer(Some(buffer));
    let gain = context.create_gain().map_err(failure)?;
    gain.gain().set_value(level);
    node.connect_with_audio_node(&gain).map_err(failure)?;
    gain.connect_with_audio_node(context.destination().as_ref())
        .map_err(failure)?;
    node.start_with_when_and_grain_offset(0.0, offset.as_secs_f64())
        .map_err(failure)?;
    Ok(Playback::Playing(Playing {
        node,
        gain,
        started: context.current_time(),
        offset,
    }))
}

impl Inner {
    fn context(&mut self) -> Result<AudioContext, AudioError> {
        if let Some(context) = &self.context {
            return Ok(context.clone());
        }
        let context = AudioContext::new().map_err(|error| AudioError::Context {
            message: message(&error),
        })?;
        self.context = Some(context.clone());
        Ok(context)
    }

    fn failed(&mut self, error: AudioError) {
        let track = match std::mem::take(&mut self.phase) {
            Phase::Loading(track) | Phase::Failed { track, .. } => track,
            Phase::Ready(track) => track.path,
            Phase::Idle => unreachable!("invariant: playback errors have an active track"),
        };
        self.phase = Phase::Failed { track, error };
    }

    fn snapshot(&mut self) -> Snapshot {
        match &mut self.phase {
            Phase::Idle => Snapshot {
                track: None,
                state: PlaybackState::Idle,
                position: Duration::ZERO,
                duration: None,
            },
            Phase::Loading(path) => Snapshot {
                track: Some(path.clone()),
                state: PlaybackState::Loading,
                position: Duration::ZERO,
                duration: None,
            },
            Phase::Failed { track, error } => Snapshot {
                track: Some(track.clone()),
                state: PlaybackState::Failed(error.to_string()),
                position: Duration::ZERO,
                duration: None,
            },
            Phase::Ready(track) => {
                let duration = duration(&track.buffer);
                let (at, state) = match &track.playback {
                    Playback::Paused(at) => (*at, PlaybackState::Paused),
                    Playback::Playing(started) => {
                        let context = self
                            .context
                            .as_ref()
                            .expect("invariant: playback owns an audio context");
                        let at = position(started, context, duration);
                        if at >= duration {
                            track.playback = Playback::Ended;
                            (duration, PlaybackState::Ended)
                        } else {
                            (at, PlaybackState::Playing)
                        }
                    }
                    Playback::Ended => (duration, PlaybackState::Ended),
                };
                Snapshot {
                    track: Some(track.path.clone()),
                    state,
                    position: at,
                    duration: Some(duration),
                }
            }
        }
    }
}

async fn decoded(
    open: Promise,
    context: &AudioContext,
    bytes: &[u8],
) -> Result<AudioBuffer, AudioError> {
    JsFuture::from(open)
        .await
        .map_err(|error| AudioError::Playback {
            message: message(&error),
        })?;
    let failure = |error| AudioError::Decode {
        message: message(&error),
    };
    let bytes = Uint8Array::from(bytes);
    let decoded = context
        .decode_audio_data(&bytes.buffer())
        .map_err(failure)?;
    JsFuture::from(decoded)
        .await
        .map_err(failure)?
        .dyn_into::<AudioBuffer>()
        .map_err(failure)
}

impl Player {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_volume(&self, percent: u8) {
        let mut state = self.inner.borrow_mut();
        let level = f32::from(percent.min(100)) / 100.0;
        state.gain = Gain(level);
        if let Phase::Ready(track) = &state.phase
            && let Playback::Playing(playing) = &track.playback
        {
            playing.gain.gain().set_value(level);
        }
    }

    pub fn play_bytes_at(&self, track: &Path, bytes: Arc<[u8]>, position: Duration) {
        let mut state = self.inner.borrow_mut();
        state.sequence = state.sequence.wrapping_add(1);
        let sequence = state.sequence;
        state.phase = Phase::Loading(track.to_owned());
        let context = match state.context() {
            Ok(context) => context,
            Err(error) => {
                state.failed(error);
                return;
            }
        };
        let open = match context.resume() {
            Ok(open) => open,
            Err(error) => {
                state.failed(AudioError::Playback {
                    message: message(&error),
                });
                return;
            }
        };
        let path = track.to_owned();
        let player = Rc::downgrade(&self.inner);
        drop(artisan_runtime::spawn(async move {
            let decoded = decoded(open, &context, &bytes).await;
            let Some(player) = player.upgrade() else {
                return;
            };
            let mut state = player.borrow_mut();
            if sequence != state.sequence {
                return;
            }
            match decoded.and_then(|buffer| {
                let position = crate::play_offset(position, Some(duration(&buffer)));
                start(&context, &buffer, position, state.gain.0).map(|playback| Track {
                    path,
                    buffer,
                    playback,
                })
            }) {
                Ok(track) => state.phase = Phase::Ready(track),
                Err(error) => state.failed(error),
            }
        }));
    }

    pub fn pause(&self) {
        let mut state = self.inner.borrow_mut();
        let inner = &mut *state;
        match &mut inner.phase {
            Phase::Loading(_) => {
                inner.sequence = inner.sequence.wrapping_add(1);
                inner.phase = Phase::Idle;
            }
            Phase::Ready(track) => {
                if let Playback::Playing(started) = &track.playback {
                    let context = inner
                        .context
                        .as_ref()
                        .expect("invariant: playback owns an audio context");
                    track.playback =
                        Playback::Paused(position(started, context, duration(&track.buffer)));
                }
            }
            Phase::Idle | Phase::Failed { .. } => {}
        }
    }

    pub fn resume(&self) {
        let state = self.inner.borrow_mut();
        let at = match &state.phase {
            Phase::Ready(track) => match track.playback {
                Playback::Paused(position) => position,
                Playback::Ended => Duration::ZERO,
                Playback::Playing(_) => return,
            },
            Phase::Idle | Phase::Loading(_) | Phase::Failed { .. } => return,
        };
        restart(state, at);
    }

    pub fn seek(&self, position: Duration) {
        let mut state = self.inner.borrow_mut();
        if let Phase::Ready(track) = &mut state.phase {
            if position >= duration(&track.buffer) {
                track.playback = Playback::Ended;
            } else if matches!(track.playback, Playback::Playing(_)) {
                restart(state, position);
            } else {
                track.playback = Playback::Paused(position);
            }
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.inner.borrow_mut().snapshot()
    }
}

fn restart(mut state: RefMut<'_, Inner>, at: Duration) {
    let inner = &mut *state;
    if let Phase::Ready(track) = &mut inner.phase {
        let context = inner
            .context
            .as_ref()
            .expect("invariant: playback owns an audio context");
        match start(context, &track.buffer, at, inner.gain.0) {
            Ok(playback) => track.playback = playback,
            Err(error) => inner.failed(error),
        }
    }
}
