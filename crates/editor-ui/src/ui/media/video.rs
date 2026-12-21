mod decoder;
mod view;

use super::demand::{PreviewDemand, Visibility};
use super::source::{MediaFetcher, MediaProvider, MediaSource, load_image_bytes};
use super::speaker::SpeakerState;
use super::timeline::{Drag, Seek};
use super::volume::Output;
use crate::ui::markdown::presenter::MediaServices;
use crate::ui::theme::ArtisanTheme;
use aqua::images::{DecodedImage, ImageAssets, VideoSurface};
use aqua_ui::element::Element;
use decoder::{Clip, Mode};
use editor_audio::PlaybackState;
use editor_core::runtime::{AbortOnDropHandle, runtime};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::Path,
    rc::{Rc, Weak},
    sync::{Arc, Mutex},
    time::Duration,
};

struct DecodedFrame {
    clip: Arc<Clip>,
    data: Arc<[u8]>,
    position: Duration,
    mode: Mode,
}

#[derive(Default)]
enum Pending {
    #[default]
    Empty,
    Frame(DecodedFrame),
    Ended(Option<DecodedFrame>),
    Failed(decoder::Error),
}

struct Frames {
    pending: Mutex<Pending>,
    wake: aqua::mailbox::Wake,
}

impl Frames {
    fn publish(&self, update: impl FnOnce(Pending) -> Pending) {
        let notify = {
            let mut pending = self
                .pending
                .lock()
                .expect("invariant: video queue is intact");
            let notify = matches!(*pending, Pending::Empty);
            *pending = update(std::mem::take(&mut *pending));
            notify
        };
        if notify {
            (self.wake)();
        }
    }

    fn show(&self, frame: DecodedFrame) {
        self.publish(|_| Pending::Frame(frame));
    }

    fn finish(&self) {
        self.publish(|pending| match pending {
            Pending::Empty => Pending::Ended(None),
            Pending::Frame(last) => Pending::Ended(Some(last)),
            Pending::Ended(_) | Pending::Failed(_) => {
                unreachable!("invariant: a video job can finish only once")
            }
        });
    }

    fn take(&self) -> Pending {
        std::mem::take(
            &mut *self
                .pending
                .lock()
                .expect("invariant: video queue is intact"),
        )
    }
}

struct Job {
    updates: Arc<Frames>,
    _worker: AbortOnDropHandle<()>,
}

impl Job {
    fn new<F: Future<Output = Result<(), decoder::Error>> + Send + 'static>(
        wake: &aqua::mailbox::Wake,
        start: impl FnOnce(Arc<Frames>) -> F,
    ) -> Self {
        let updates = Arc::new(Frames {
            pending: Mutex::default(),
            wake: Arc::clone(wake),
        });
        let sender = Arc::clone(&updates);
        let work = start(Arc::clone(&updates));
        let worker = runtime().spawn(async move {
            if let Err(error) = work.await {
                sender.publish(|_| Pending::Failed(error));
            }
        });
        Self {
            updates,
            _worker: AbortOnDropHandle::new(worker),
        }
    }
}

#[derive(Clone, Copy)]
struct Poster {
    aspect: f32,
    position: Duration,
}

impl Default for Poster {
    fn default() -> Self {
        Self {
            aspect: 16.0 / 9.0,
            position: Duration::ZERO,
        }
    }
}

enum Playback {
    Dormant(Poster),
    Consent,
    Loading(Job, Poster),
    Ready(Frame),
    Failed(&'static str),
}

struct Frame {
    clip: Arc<Clip>,
    surface: VideoSurface,
    position: Duration,
    transport: Transport,
}

struct Preview {
    target: Duration,
    job: Job,
}

enum Transport {
    Poster,
    Playing(Job),
    Seeking(Job),
    Scrubbing {
        drag: Drag,
        preview: Option<Preview>,
    },
    Paused,
    Ended,
}

impl Frame {
    fn drag(&self) -> Option<Drag> {
        match self.transport {
            Transport::Scrubbing { drag, .. } => Some(drag),
            Transport::Playing(_)
            | Transport::Paused
            | Transport::Poster
            | Transport::Seeking(_)
            | Transport::Ended => None,
        }
    }

    fn settle_preview(&mut self, target: Duration) -> bool {
        let Transport::Scrubbing { drag, preview } = &mut self.transport else {
            return false;
        };
        let next = match preview.take() {
            Some(pending) if pending.target == target => Transport::Seeking(pending.job),
            None if drag.position == target => Transport::Paused,
            Some(_) | None => return false,
        };
        self.position = target;
        self.transport = next;
        true
    }

    fn position(&self) -> Duration {
        self.drag().map_or(self.position, |drag| drag.position)
    }

    fn playing(&self) -> bool {
        matches!(self.transport, Transport::Playing(_))
            || self.drag().is_some_and(|drag| drag.resume)
    }
}

type Decode = fn(&Arc<Clip>, &aqua::mailbox::Wake, Duration, Mode) -> Job;

fn decode(clip: &Arc<Clip>, wake: &aqua::mailbox::Wake, position: Duration, mode: Mode) -> Job {
    Job::new(wake, |sender| {
        decoder::decode(Arc::clone(clip), position, mode, sender)
    })
}

struct Session {
    demand: PreviewDemand,
    expanded: usize,
    source: MediaSource,
    fetcher: MediaFetcher,
    assets: ImageAssets,
    wake: aqua::mailbox::Wake,
    audio: editor_audio::Player,
    decode: Decode,
    speaker: SpeakerState,
    playback: Playback,
}

impl Session {
    fn update_demand(&mut self) -> bool {
        let wanted = self.demand.poll() == Visibility::Visible || self.expanded > 0;
        match (&self.playback, wanted) {
            (Playback::Dormant(poster), true) => self.load(*poster),
            (Playback::Loading(_, poster), false) => self.playback = Playback::Dormant(*poster),
            (Playback::Ready(frame), false) => {
                let position = match frame.transport {
                    Transport::Playing(_) | Transport::Seeking(_) | Transport::Scrubbing { .. } => {
                        return false;
                    }
                    Transport::Paused | Transport::Poster => frame.position,
                    Transport::Ended => Duration::ZERO,
                };
                self.speaker.close();
                self.playback = Playback::Dormant(Poster {
                    aspect: frame.clip.aspect(),
                    position,
                });
            }
            (Playback::Consent | Playback::Failed(_), _)
            | (Playback::Dormant(_), false)
            | (Playback::Ready(_) | Playback::Loading(..), true) => return false,
        }
        true
    }

    fn load(&mut self, poster: Poster) {
        self.playback = Playback::Loading(
            Job::new(&self.wake, |sender| {
                decoder::prepare(
                    self.source.clone(),
                    self.fetcher.provider(),
                    poster.position,
                    sender,
                )
            }),
            poster,
        );
    }

    fn drag(&self) -> Option<Drag> {
        match &self.playback {
            Playback::Ready(frame) => frame.drag(),
            Playback::Dormant(_)
            | Playback::Consent
            | Playback::Loading(..)
            | Playback::Failed(_) => None,
        }
    }

    fn scrub(&mut self, seek: Seek) {
        let Playback::Ready(frame) = &mut self.playback else {
            return;
        };
        match seek {
            Seek::Preview(drag) => {
                if let Transport::Scrubbing {
                    drag: current,
                    preview: Some(_),
                } = &mut frame.transport
                {
                    *current = drag;
                    return;
                }
                self.audio.pause();
                let preview = (drag.position != frame.position()
                    || matches!(frame.transport, Transport::Seeking(_)))
                .then(|| Preview {
                    target: drag.position,
                    job: (self.decode)(&frame.clip, &self.wake, drag.position, Mode::Seek),
                });
                frame.transport = Transport::Scrubbing { drag, preview };
            }
            Seek::Commit(target) => {
                let play = frame.playing() && Some(target) != frame.clip.duration;
                if !play && frame.settle_preview(target) {
                    return;
                }
                self.seek(target, play);
            }
            Seek::Cancel => {
                if let Some(drag) = frame.drag() {
                    let origin = frame.position;
                    self.seek(origin, drag.resume);
                }
            }
        }
    }

    fn seek(&mut self, position: Duration, play: bool) {
        let Playback::Ready(frame) = &mut self.playback else {
            return;
        };
        self.audio.pause();
        let mode = if play { Mode::Play } else { Mode::Seek };
        let job = (self.decode)(&frame.clip, &self.wake, position, mode);
        frame.position = position;
        frame.transport = if play {
            Transport::Playing(job)
        } else {
            Transport::Seeking(job)
        };
    }

    fn toggle(&mut self) {
        match &mut self.playback {
            Playback::Consent => {
                self.fetcher.allow_remote();
                self.load(Poster::default());
            }
            Playback::Failed(_) => self.load(Poster::default()),
            Playback::Dormant(_) | Playback::Loading(..) => {}
            Playback::Ready(frame) => match frame.transport {
                Transport::Playing(_) => {
                    self.audio.pause();
                    frame.transport = Transport::Paused;
                }
                Transport::Scrubbing { ref mut drag, .. } => {
                    drag.resume = !drag.resume;
                }
                Transport::Paused
                | Transport::Poster
                | Transport::Seeking(_)
                | Transport::Ended => {
                    let start = if matches!(frame.transport, Transport::Ended)
                        || frame.clip.duration == Some(frame.position)
                    {
                        Duration::ZERO
                    } else {
                        frame.position
                    };
                    self.seek(start, true);
                }
            },
        }
    }

    fn playing_audio(&self) -> Option<(&Path, Duration)> {
        let Playback::Ready(frame) = &self.playback else {
            return None;
        };
        if !matches!(frame.transport, Transport::Playing(_)) {
            return None;
        }
        let path = frame.clip.audio.as_ref()?.path_at(frame.position)?;
        Some((path, frame.position))
    }

    fn sync_audio(&self) {
        let Some((path, position)) = self.playing_audio() else {
            self.audio.pause();
            return;
        };
        self.audio.set_volume(Output::Video.current().percent());
        let snapshot = self.audio.snapshot();

        match snapshot.state {
            PlaybackState::Idle => self.audio.play_at(path, position),
            PlaybackState::Playing
                if snapshot.position.abs_diff(position) > Duration::from_millis(180) =>
            {
                self.audio.seek(position);
            }
            PlaybackState::Paused | PlaybackState::Ended => {
                if snapshot.duration.is_none_or(|end| position < end) {
                    self.audio.seek(position);
                    self.audio.resume();
                }
            }
            PlaybackState::Playing | PlaybackState::Loading | PlaybackState::Failed(_) => {}
        }
    }

    fn display(
        &mut self,
        DecodedFrame {
            clip,
            data,
            position,
            mode,
        }: DecodedFrame,
    ) {
        let decoded =
            DecodedImage::from_shared_rgba(u32::from(clip.width), u32::from(clip.height), data)
                .expect("invariant: decoder delivered a full RGBA frame");
        match mode {
            Mode::Poster => {
                self.playback = match self.assets.video_surface(decoded) {
                    Ok(surface) => Playback::Ready(Frame {
                        clip,
                        surface,
                        position,
                        transport: if position.is_zero() {
                            Transport::Poster
                        } else {
                            Transport::Paused
                        },
                    }),
                    Err(error) => {
                        tracing::warn!(%error, "display video poster");
                        Playback::Failed("Image cache full")
                    }
                };
            }
            Mode::Play | Mode::Seek => {
                let Playback::Ready(frame) = &mut self.playback else {
                    unreachable!("invariant: playing a video requires its poster")
                };
                if let Err(error) = frame.surface.replace(decoded) {
                    tracing::warn!(error = %diagnostics::chain(&error), "display video frame");
                    self.playback = Playback::Failed("Couldn’t display this video");
                    return;
                }
                if let Transport::Scrubbing { drag, preview } = &mut frame.transport {
                    *preview = (position != drag.position).then(|| Preview {
                        target: drag.position,
                        job: (self.decode)(&frame.clip, &self.wake, drag.position, Mode::Seek),
                    });
                } else {
                    frame.position = position;
                    if matches!(frame.transport, Transport::Seeking(_)) {
                        frame.transport = Transport::Paused;
                    }
                }
            }
        }
    }

    fn drain(&mut self) -> bool {
        let job = match &mut self.playback {
            Playback::Loading(job, _)
            | Playback::Ready(Frame {
                transport:
                    Transport::Playing(job)
                    | Transport::Seeking(job)
                    | Transport::Scrubbing {
                        preview: Some(Preview { job, .. }),
                        ..
                    },
                ..
            }) => job,
            Playback::Dormant(_) | Playback::Ready(_) | Playback::Consent | Playback::Failed(_) => {
                return false;
            }
        };
        match job.updates.take() {
            Pending::Empty => return false,
            Pending::Frame(frame) => self.display(frame),
            Pending::Ended(last) => {
                if let Some(last) = last {
                    self.display(last);
                }
                self.speaker.close();
                if let Playback::Ready(frame) = &mut self.playback {
                    frame.transport = Transport::Ended;
                }
            }
            Pending::Failed(error) => {
                tracing::warn!(error=%diagnostics::chain(&error),"play video");
                self.playback = Playback::Failed(match error {
                    decoder::Error::Start(_) | decoder::Error::Probe(_) => {
                        "Video requires FFmpeg and FFprobe"
                    }
                    decoder::Error::Load(_) => "Couldn’t load this video",
                    decoder::Error::Tools(_)
                    | decoder::Error::Input(_)
                    | decoder::Error::Task(_)
                    | decoder::Error::Seconds(_)
                    | decoder::Error::Duration(_)
                    | decoder::Error::Invalid
                    | decoder::Error::Timestamp(_)
                    | decoder::Error::Unpaired
                    | decoder::Error::Read(_)
                    | decoder::Error::Wait(_)
                    | decoder::Error::Metadata(_)
                    | decoder::Error::Decode(_) => "Couldn’t decode this video",
                });
            }
        }
        self.sync_audio();
        true
    }
}

#[derive(Clone)]
pub(crate) struct Video {
    key: String,
    name: String,
    session: Rc<RefCell<Session>>,
    active: Rc<RefCell<Weak<RefCell<Session>>>>,
    invalidate: Rc<dyn Fn()>,
}

impl Video {
    pub(super) fn expand(self) -> Self {
        self.session.borrow_mut().expanded += 1;
        self
    }

    pub(super) fn collapse(&self) {
        let mut session = self.session.borrow_mut();
        session.expanded -= 1;
        (session.wake)();
    }

    fn toggle(&self) {
        if let Some(previous) = self.active.borrow().upgrade()
            && !Rc::ptr_eq(&previous, &self.session)
            && matches!(
                &previous.borrow().playback,
                Playback::Ready(frame) if frame.playing()
            )
        {
            previous.borrow_mut().toggle();
        }
        self.active.replace(Rc::downgrade(&self.session));
        self.session.borrow_mut().toggle();
        (self.invalidate)();
    }

    pub(super) fn aspect(&self) -> f32 {
        match &self.session.borrow().playback {
            Playback::Ready(frame) => frame.clip.aspect(),
            Playback::Dormant(poster) | Playback::Loading(_, poster) => poster.aspect,
            Playback::Consent | Playback::Failed(_) => 16.0 / 9.0,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Videos {
    sessions: Rc<RefCell<BTreeMap<String, Rc<RefCell<Session>>>>>,
    active: Rc<RefCell<Weak<RefCell<Session>>>>,
}

impl Videos {
    pub(crate) fn release(&self, prefix: &str) {
        self.sessions
            .borrow_mut()
            .retain(|key, _| !key.starts_with(prefix));
    }

    pub(crate) fn drain(&self) -> bool {
        let mut changed = false;
        for session in self.sessions.borrow().values() {
            let mut session = session.borrow_mut();
            changed |= session.update_demand();
            changed |= session.drain();
        }
        changed
    }

    pub(crate) fn view(
        &self,
        key: String,
        link: (MediaSource, String),
        theme: &ArtisanTheme,
        media: &MediaServices,
        invalidate: &Rc<dyn Fn()>,
    ) -> Element {
        let (source, name) = link;
        let mut sessions = self.sessions.borrow_mut();
        if sessions
            .get(&key)
            .is_some_and(|s| s.borrow().source.raw() != source.raw())
        {
            sessions.remove(&key);
        }
        let session = sessions.entry(key.clone()).or_insert_with(|| {
            let mut session = Session {
                demand: PreviewDemand::default(),
                expanded: 0,
                source,
                fetcher: media.fetcher.clone(),
                assets: media.image_assets.clone(),
                wake: Arc::clone(&media.wake),
                audio: editor_audio::Player::new(),
                decode,
                speaker: SpeakerState::default(),
                playback: Playback::Consent,
            };
            if !session.fetcher.waits_for_consent(&session.source) {
                session.playback = Playback::Dormant(Poster::default());
            }
            Rc::new(RefCell::new(session))
        });
        let video = Video {
            key,
            name,
            session: Rc::clone(session),
            active: Rc::clone(&self.active),
            invalidate: Rc::clone(invalidate),
        };
        video.inline(theme, media)
    }
}

#[cfg(test)]
#[path = "../../../tests/ui/media/video.rs"]
mod tests;
