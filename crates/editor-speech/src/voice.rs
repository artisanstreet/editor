use crate::{
    Language,
    input::{self, CaptureError, Input, Microphone},
};
use crossbeam_channel::{Receiver, Sender};
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    ops::Range,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};
use transcribe_cpp::{CancelToken, Model, RunOptions, Session, SessionOptions};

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
    Listening(Microphone),
    Reconnecting(Arc<CaptureError>),
    Finishing,
    Stopped,
}

impl Phase {
    #[must_use]
    pub const fn active(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Listening(_) | Self::Reconnecting(_)
        )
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Live { refresh: usize },
    PhraseByPhrase,
}

impl Default for Pace {
    fn default() -> Self {
        Self::Live { refresh: REFRESH }
    }
}

impl Pace {
    #[must_use]
    pub fn after(previous: Option<Duration>, latest: Duration) -> Self {
        let pass = previous.map_or(latest, |previous| previous.min(latest));
        if pass > SLOWEST_LIVE_PASS {
            return Self::PhraseByPhrase;
        }
        let spoken_meanwhile = usize::try_from(pass.as_millis())
            .expect("invariant: a live pass takes a few seconds at most")
            * (SECOND / 1_000);
        Self::Live {
            refresh: spoken_meanwhile.max(REFRESH),
        }
    }
}

#[derive(Clone, Default)]
pub struct Reading {
    pub phase: Phase,
    pub model: ModelState,
    pub levels: [f32; 32],
    pub pace: Pace,
    pub passes: usize,
    pub finished: Vec<Arc<str>>,
    pub current: String,
}

impl Reading {
    #[must_use]
    pub fn spoken(&self) -> String {
        self.finished
            .iter()
            .map(AsRef::as_ref)
            .chain([self.current.as_str()])
            .filter(|phrase| !phrase.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Default)]
struct State {
    reading: Reading,
    changed: bool,
    audio: Utterance,
    microphone: Microphone,
    frames: usize,
}

pub struct Segment {
    pub samples: Vec<f32>,
    pub final_part: bool,
}

#[derive(Default)]
pub struct Utterance {
    samples: VecDeque<f32>,
    origin: usize,
    ended: VecDeque<Range<usize>>,
    start: usize,
    spoken_until: Option<usize>,
    transcribed: usize,
}

const FRAME: usize = 320;
const SECOND: usize = 16_000;
const MAX_PHRASE: usize = SECOND * 12;
const CUT_WINDOW: usize = SECOND * 2;
const PAUSE: usize = SECOND * 3 / 5;
const REFRESH: usize = SECOND * 7 / 20;
const SLOWEST_LIVE_PASS: Duration = Duration::from_millis(2_500);
const PRE_ROLL: usize = SECOND / 4;
const BACKLOG: usize = SECOND * 60 * 10;

fn peak(samples: impl Iterator<Item = f32>) -> f32 {
    samples.fold(0.0_f32, |level, sample| level.max(sample.abs()))
}

impl Utterance {
    pub fn push(&mut self, samples: &[f32]) -> f32 {
        let peak = peak(samples.iter().copied());
        self.samples.extend(samples);
        let end = self.end();
        if peak > 0.016 {
            self.spoken_until = Some(end);
        }
        match self.spoken_until {
            None => self.start = self.start.max(end.saturating_sub(PRE_ROLL)),
            Some(until) if end - until >= PAUSE => self.finish_phrase(end),
            Some(_) => {
                while self.spoken_until.is_some() && self.end() - self.start >= MAX_PHRASE {
                    self.finish_phrase(self.quietest(self.start + MAX_PHRASE));
                }
            }
        }
        if self.samples.len() > BACKLOG
            && let Some(dropped) = self.ended.pop_front()
        {
            tracing::warn!(
                samples = dropped.len(),
                "Recognition fell ten minutes behind; dropping its oldest phrase"
            );
        }
        self.release();
        peak
    }

    pub fn interrupt(&mut self) {
        if self.spoken_until.is_some() {
            self.finish_phrase(self.end());
        }
    }

    pub fn take(&mut self, stopping: bool, pace: Pace) -> Option<Segment> {
        if stopping {
            self.interrupt();
        }
        if let Some(range) = self.ended.pop_front() {
            let samples = self.copy(range);
            self.release();
            return Some(Segment {
                samples,
                final_part: true,
            });
        }
        self.spoken_until?;
        let Pace::Live { refresh } = pace else {
            return None;
        };
        let end = self.end();
        if end - self.transcribed.max(self.start) < refresh {
            return None;
        }
        self.transcribed = end;
        Some(Segment {
            samples: self.copy(self.start..end),
            final_part: false,
        })
    }

    fn end(&self) -> usize {
        self.origin + self.samples.len()
    }

    fn finish_phrase(&mut self, end: usize) {
        self.ended.push_back(self.start..end);
        self.start = end;
        self.spoken_until = self.spoken_until.filter(|&until| until > end);
    }

    fn quietest(&self, end: usize) -> usize {
        (end - CUT_WINDOW..end)
            .step_by(FRAME)
            .min_by(|&left, &right| self.loudness(left).total_cmp(&self.loudness(right)))
            .expect("invariant: the window for cutting long speech holds several frames")
    }

    fn loudness(&self, frame: usize) -> f32 {
        peak(
            self.samples
                .range(frame - self.origin..frame + FRAME - self.origin)
                .copied(),
        )
    }

    fn copy(&self, range: Range<usize>) -> Vec<f32> {
        self.samples
            .range(range.start - self.origin..range.end - self.origin)
            .copied()
            .collect()
    }

    fn release(&mut self) {
        let kept = self.ended.front().map_or(self.start, |range| range.start);
        self.samples.drain(..kept - self.origin);
        self.origin = kept;
    }
}

fn threads() -> i32 {
    let cores = thread::available_parallelism().map_or_else(
        |error| {
            tracing::debug!(%error, "Processor count unavailable; using the smallest speech pool");
            1
        },
        NonZeroUsize::get,
    );
    match cores / 2 {
        0..=4 => 4,
        5..=7 => 6,
        _ => 8,
    }
}

fn transcribe(
    session: &mut Session,
    samples: &[f32],
    options: &RunOptions,
) -> Result<String, RecognitionError> {
    match session.run(samples, options) {
        Ok(result) => Ok(result.text),
        Err(transcribe_cpp::Error::InputTooShort(_)) => Ok(String::new()),
        Err(error) => match error.partial() {
            Some(partial) => {
                tracing::debug!(%error, "Keeping the words recognized before decoding stopped");
                Ok(partial.text.clone())
            }
            None => Err(RecognitionError::Decode(error)),
        },
    }
}

struct Shared {
    state: Mutex<State>,
    samples: Condvar,
    wake: Wake,
    cancel: CancelToken,
}

#[derive(Clone)]
pub struct Feed(Arc<Shared>);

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

    pub(crate) fn heard(&self) -> usize {
        self.lock().frames
    }

    pub(crate) fn listen_to(&self, microphone: Microphone) {
        self.lock().microphone = microphone;
    }

    pub(crate) fn reconnecting(&self, error: CaptureError) {
        let mut state = self.lock();
        if self.0.cancel.is_cancelled() || !state.reading.phase.active() {
            return;
        }
        state.audio.interrupt();
        state.reading.phase = Phase::Reconnecting(Arc::new(error));
        state.reading.levels = <[f32; 32]>::default();
        state.changed = true;
        drop(state);
        self.0.samples.notify_one();
        (self.0.wake)();
    }

    pub fn push(&self, samples: &[f32]) {
        let mut state = self.lock();
        if self.0.cancel.is_cancelled() || !state.reading.phase.active() {
            return;
        }
        state.reading.phase = Phase::Listening(state.microphone);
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
            if matches!(state.reading.phase, Phase::Stopped) {
                break;
            }
            let finishing = matches!(state.reading.phase, Phase::Finishing);
            let pace = state.reading.pace;
            if let Some(segment) = state.audio.take(finishing, pace) {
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
                n_threads: threads(),
                ..SessionOptions::default()
            })
            .map_err(RecognitionError::Open)?;
        session.set_cancel_token(&self.0.cancel);
        let options = RunOptions {
            language: language.map(|language| language.code().to_owned()),
            ..RunOptions::default()
        };
        self.update(|reading| reading.model = ModelState::Ready);
        let mut previous = None;
        while let Some(segment) = self.next_segment() {
            let started = Instant::now();
            let text = transcribe(&mut session, &segment.samples, &options)?;
            let latest = started.elapsed();
            let pace = Pace::after(previous.replace(latest), latest);
            self.update(|reading| {
                let text = text.trim();
                reading.pace = pace;
                reading.passes += 1;
                if segment.final_part {
                    reading.finished.push(text.into());
                    reading.current.clear();
                } else if !text.is_empty() {
                    text.clone_into(&mut reading.current);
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
        Self::capture(input, wake, input::record)
    }

    pub fn capture(
        input: Input,
        wake: Wake,
        record: impl FnMut(&Input, &Receiver<()>, &Feed) -> Result<(), CaptureError> + Send + 'static,
    ) -> Result<Self, StartError> {
        let (test, stop) = Self::new(wake);
        let feed = test.feed.clone();
        thread::Builder::new()
            .name("speech-input".into())
            .spawn(move || input::supervise(&input, &stop, &feed, record))
            .map_err(StartError::Capture)?;
        Ok(test)
    }

    pub fn recognize(&self, path: PathBuf, language: Option<Language>) -> Result<(), StartError> {
        self.start_recognition(|feed| {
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
        })
    }

    fn start_recognition(
        &self,
        spawn: impl FnOnce(Feed) -> std::io::Result<thread::JoinHandle<()>>,
    ) -> Result<(), StartError> {
        let mut state = self.feed.lock();
        if !matches!(state.reading.model, ModelState::Missing) || !state.reading.phase.active() {
            return Ok(());
        }
        spawn(self.feed.clone()).map_err(StartError::Recognition)?;
        state.reading.model = ModelState::Loading;
        state.changed = true;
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

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feed")
            .field("heard", &self.heard())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "../tests/voice/start.rs"]
mod tests;
