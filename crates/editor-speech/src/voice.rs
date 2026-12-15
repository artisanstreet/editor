use crate::{
    Language,
    input::{self, Input},
};
use crossbeam_channel::{Receiver, Sender};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
};
use transcribe_cpp::{CancelToken, Model, RunOptions, SessionOptions};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("Couldn’t start microphone capture.")]
    Capture(#[source] std::io::Error),
    #[error("Couldn’t start recognition.")]
    Recognition(#[source] std::io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum RecognitionError {
    #[error("Couldn’t load the selected speech model at {}.", path.display())]
    Load {
        path: PathBuf,
        #[source]
        source: transcribe_cpp::Error,
    },
    #[error("Couldn’t start this speech model.")]
    Open(#[source] transcribe_cpp::Error),
    #[error("Couldn’t transcribe this audio. Check the model and language.")]
    Decode(#[source] transcribe_cpp::Error),
}

#[derive(Clone, Debug, Default)]
pub enum Phase {
    #[default]
    Starting,
    Listening,
    Finishing,
    Stopped,
    Failed(Arc<input::CaptureError>),
}

impl Phase {
    #[must_use]
    pub const fn active(&self) -> bool {
        matches!(self, Self::Starting | Self::Listening)
    }
}

#[derive(Clone, Debug, Default)]
pub enum ModelState {
    #[default]
    Missing,
    Loading,
    Ready,
    Failed(Arc<RecognitionError>),
}

#[derive(Clone, Default)]
pub struct Reading {
    pub phase: Phase,
    pub model: ModelState,
    pub levels: [f32; 32],
    pub committed: String,
    pub tentative: String,
}

#[derive(Default)]
struct State {
    reading: Reading,
    changed: bool,
    audio: Utterance,
    frames: usize,
}

pub struct Segment {
    pub samples: Vec<f32>,
    pub final_part: bool,
}

#[derive(Default)]
pub struct Utterance {
    samples: VecDeque<f32>,
    spoken_until: Option<usize>,
    processed: usize,
}

const FRAME: usize = 320;
const SECOND: usize = 16_000;
const MAX_AUDIO: usize = SECOND * 12;
const PRE_ROLL: usize = SECOND / 4;

impl Utterance {
    pub fn push(&mut self, samples: &[f32]) -> f32 {
        let peak = samples
            .iter()
            .fold(0.0_f32, |level, sample| level.max(sample.abs()));
        self.samples.extend(samples);
        if peak > 0.016 {
            self.spoken_until = Some(self.samples.len());
        }
        let limit = if self.spoken_until.is_some() {
            MAX_AUDIO
        } else {
            PRE_ROLL
        };
        if self.samples.len() > limit {
            let excess = self.samples.len() - limit;
            self.samples.drain(..excess);
            self.processed = self.processed.saturating_sub(excess);
            self.spoken_until = self.spoken_until.and_then(|end| end.checked_sub(excess));
        }
        peak
    }

    pub fn take(&mut self, stopping: bool) -> Option<Segment> {
        let end = self.spoken_until?;
        let length = self.samples.len();
        let final_part = stopping || length - end >= SECOND * 3 / 5 || length >= MAX_AUDIO;
        if !final_part && length - self.processed < SECOND * 4 / 5 {
            return None;
        }
        let samples = if final_part {
            self.processed = 0;
            self.spoken_until = None;
            self.samples.drain(..).collect()
        } else {
            self.processed = length;
            self.samples.iter().copied().collect()
        };
        Some(Segment {
            samples,
            final_part,
        })
    }
}

struct Shared {
    state: Mutex<State>,
    samples: Condvar,
    wake: Wake,
    cancel: CancelToken,
}

#[derive(Clone)]
pub(crate) struct Feed(Arc<Shared>);

impl Feed {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .state
            .lock()
            .expect("invariant: the microphone state remains usable")
    }

    pub(crate) fn active(&self) -> bool {
        !self.0.cancel.is_cancelled() && self.lock().reading.phase.active()
    }

    fn update(&self, change: impl FnOnce(&mut Reading)) {
        let mut state = self.lock();
        change(&mut state.reading);
        state.changed = true;
        drop(state);
        self.0.samples.notify_one();
        (self.0.wake)();
    }

    pub(crate) fn push(&self, samples: &[f32]) {
        let mut state = self.lock();
        if self.0.cancel.is_cancelled() || !state.reading.phase.active() {
            return;
        }
        state.reading.phase = Phase::Listening;
        let peak = state.audio.push(samples);
        state.frames += 1;
        if state.frames.is_multiple_of(2) {
            state.reading.levels.rotate_left(1);
            state.reading.levels[31] = peak.sqrt().min(1.0);
            state.changed = true;
            drop(state);
            self.0.samples.notify_one();
            (self.0.wake)();
        }
    }

    fn next_segment(&self) -> Option<Segment> {
        let mut state = self.lock();
        while !self.0.cancel.is_cancelled() {
            if matches!(state.reading.phase, Phase::Stopped | Phase::Failed(_)) {
                break;
            }
            let finishing = matches!(state.reading.phase, Phase::Finishing);
            if let Some(segment) = state.audio.take(finishing) {
                return Some(segment);
            }
            if finishing {
                break;
            }
            state = self
                .0
                .samples
                .wait(state)
                .expect("invariant: the microphone worker owns a valid wait handle");
        }
        None
    }

    fn recognize(&self, path: PathBuf, language: Option<Language>) -> Result<(), RecognitionError> {
        let model = Model::load(&path).map_err(|source| RecognitionError::Load { path, source })?;
        let mut session = model
            .session_with(&SessionOptions {
                n_threads: 4,
                ..SessionOptions::default()
            })
            .map_err(RecognitionError::Open)?;
        session.set_cancel_token(&self.0.cancel);
        let options = RunOptions {
            language: language.map(|language| language.code().to_owned()),
            ..RunOptions::default()
        };
        self.update(|reading| reading.model = ModelState::Ready);
        while let Some(segment) = self.next_segment() {
            let result = session
                .run(&segment.samples, &options)
                .map_err(RecognitionError::Decode)?;
            self.update(|reading| {
                let text = result.text.trim();
                if segment.final_part {
                    if !text.is_empty() {
                        if !reading.committed.is_empty() {
                            reading.committed.push(' ');
                        }
                        reading.committed.push_str(text);
                    }
                    reading.tentative.clear();
                } else {
                    text.clone_into(&mut reading.tentative);
                }
            });
        }
        Ok(())
    }
}

pub struct Test {
    feed: Feed,
    stop: Option<Sender<()>>,
}

impl Test {
    fn new(wake: Wake) -> (Self, Receiver<()>) {
        let feed = Feed(Arc::new(Shared {
            state: Mutex::default(),
            samples: Condvar::new(),
            wake,
            cancel: CancelToken::new(),
        }));
        let (stop, receiver) = crossbeam_channel::bounded(1);
        (
            Self {
                feed,
                stop: Some(stop),
            },
            receiver,
        )
    }

    pub fn start(input: Input, wake: Wake) -> Result<Self, StartError> {
        let (test, stop) = Self::new(wake);
        let feed = test.feed.clone();
        thread::Builder::new()
            .name("speech-input".into())
            .spawn(move || {
                if let Err(error) = input::record(&input, &stop, &feed) {
                    feed.update(|reading| reading.phase = Phase::Failed(Arc::new(error)));
                }
            })
            .map_err(StartError::Capture)?;
        Ok(test)
    }

    pub fn recognize(&self, path: PathBuf, language: Option<Language>) -> Result<(), StartError> {
        {
            let mut state = self.feed.lock();
            if !matches!(state.reading.model, ModelState::Missing) || !state.reading.phase.active()
            {
                return Ok(());
            }
            state.reading.model = ModelState::Loading;
            state.changed = true;
        }
        let feed = self.feed.clone();
        thread::Builder::new()
            .name("speech-recognition".into())
            .spawn(move || {
                let result = feed.recognize(path, language);
                if !feed.0.cancel.is_cancelled() {
                    feed.update(|reading| {
                        if let Err(error) = result {
                            reading.model = ModelState::Failed(Arc::new(error));
                        }
                        if matches!(reading.phase, Phase::Finishing) {
                            reading.phase = Phase::Stopped;
                        }
                    });
                }
            })
            .map_err(StartError::Recognition)?;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.stop = None;
        self.feed.update(|reading| {
            if reading.phase.active() {
                reading.phase = match reading.model {
                    ModelState::Missing | ModelState::Failed(_) => Phase::Stopped,
                    ModelState::Ready | ModelState::Loading => Phase::Finishing,
                };
            }
        });
    }

    pub fn changed(&self) -> Option<Reading> {
        let mut state = self.feed.lock();
        std::mem::take(&mut state.changed).then(|| state.reading.clone())
    }

    #[must_use]
    pub fn replay(wake: Wake) -> Self {
        Self::new(wake).0
    }

    pub fn feed_recording(&self, samples: &[f32]) {
        for frame in samples.chunks(FRAME) {
            self.feed.push(frame);
        }
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.feed.0.cancel.cancel();
        self.stop = None;
        let mut state = self.feed.lock();
        state.audio = Utterance::default();
        state.reading = Reading::default();
        self.feed.0.samples.notify_one();
    }
}

impl std::fmt::Debug for Reading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reading")
            .field("phase", &self.phase)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segment")
            .field("final_part", &self.final_part)
            .field("samples", &self.samples.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Utterance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Utterance")
            .field("samples", &self.samples.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Test {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Test")
            .field("recording", &self.stop.is_some())
            .finish_non_exhaustive()
    }
}
