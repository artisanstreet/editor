mod decoder;
mod speaker;
mod view;
mod volume;
use volume::Volume;

use super::source::{MediaFetcher, MediaProvider, MediaSource, load_image_bytes};
use crate::ui::markdown::presenter::MediaServices;
use crate::ui::theme::ArtisanTheme;
use aqua::images::{ImageAssets, ImageHandle};
use aqua_ui::element::Element;
use decoder::{Clip, Mode};
use editor_audio::PlaybackState;
use editor_core::delivery::{DeliverySender, OwnedDelivery};
use editor_core::runtime::{AbortOnDropHandle, runtime};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    num::NonZeroUsize,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

enum Update {
    Frame {
        clip: Arc<Clip>,
        data: Vec<u8>,
        position: Duration,
        mode: Mode,
    },
    Ended,
    Failed(decoder::Error),
}

struct Job {
    updates: OwnedDelivery<Update>,
    _worker: AbortOnDropHandle<()>,
}

impl Job {
    fn new<F: Future<Output = Result<(), decoder::Error>> + Send + 'static>(
        wake: &aqua::mailbox::Wake,
        start: impl FnOnce(DeliverySender<Update>) -> F,
    ) -> Self {
        let updates = OwnedDelivery::new(NonZeroUsize::MIN);
        updates.mailbox().set_waker(Arc::clone(wake));
        let sender = updates.sender();
        let work = start(updates.sender());
        let worker = runtime().spawn(async move {
            if let Err(error) = work.await {
                sender.offer(Update::Failed(error)).await;
            }
        });
        Self {
            updates,
            _worker: AbortOnDropHandle::new(worker),
        }
    }
}

enum Playback {
    Consent,
    Loading(Job),
    Ready(Frame),
    Failed(&'static str),
}

struct Frame {
    clip: Arc<Clip>,
    image: ImageHandle,
    position: Duration,
    transport: Transport,
}

enum Transport {
    Poster,
    Playing(Job),
    Seeking(Job),
    Paused,
    Ended,
}

struct Session {
    source: MediaSource,
    fetcher: MediaFetcher,
    assets: ImageAssets,
    wake: aqua::mailbox::Wake,
    audio: editor_audio::Player,
    volume_drag: Option<Volume>,
    volume_anchor: Option<String>,
    playback: Playback,
}

impl Session {
    fn load(&mut self) {
        self.playback = Playback::Loading(Job::new(&self.wake, |sender| {
            decoder::prepare(self.source.clone(), self.fetcher.provider(), sender)
        }));
    }

    fn seek(&mut self, position: Duration, play: bool) {
        let Playback::Ready(frame) = &mut self.playback else {
            return;
        };
        self.audio.pause();
        let mode = if play { Mode::Play } else { Mode::Seek };
        let job = Job::new(&self.wake, |sender| {
            decoder::decode(Arc::clone(&frame.clip), position, mode, sender)
        });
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
                self.load();
            }
            Playback::Failed(_) => self.load(),
            Playback::Loading(_) => {}
            Playback::Ready(frame) => match frame.transport {
                Transport::Playing(_) => {
                    self.audio.pause();
                    frame.transport = Transport::Paused;
                }
                Transport::Paused
                | Transport::Poster
                | Transport::Seeking(_)
                | Transport::Ended => {
                    let start = if matches!(frame.transport, Transport::Ended) {
                        Duration::ZERO
                    } else {
                        frame.position
                    };
                    self.seek(start, true);
                }
            },
        }
    }

    fn sync_audio(&self) {
        let Playback::Ready(frame) = &self.playback else {
            return;
        };
        if !matches!(frame.transport, Transport::Playing(_)) {
            self.audio.pause();
            return;
        }
        self.audio.set_volume(Volume::current().percent());
        let snapshot = self.audio.snapshot();

        match snapshot.state {
            PlaybackState::Idle => self.audio.play(frame.clip.file.path()),
            PlaybackState::Playing
                if snapshot.position.abs_diff(frame.position) > Duration::from_millis(180) =>
            {
                self.audio.seek(frame.position);
            }
            PlaybackState::Paused | PlaybackState::Ended => {
                self.audio.seek(frame.position);
                self.audio.resume();
            }
            PlaybackState::Playing | PlaybackState::Loading | PlaybackState::Failed(_) => {}
        }
    }

    fn drain(&mut self) -> bool {
        let job = match &mut self.playback {
            Playback::Loading(job)
            | Playback::Ready(Frame {
                transport: Transport::Playing(job) | Transport::Seeking(job),
                ..
            }) => job,
            Playback::Ready(_) | Playback::Consent | Playback::Failed(_) => return false,
        };
        let updates = job.updates.drain();
        let changed = !updates.is_empty();
        for update in updates {
            match update {
                Update::Frame {
                    clip,
                    data,
                    position,
                    mode,
                } => {
                    let decoded = aqua_media::decode::DecodedImage::from_rgba(
                        u32::from(clip.width),
                        u32::from(clip.height),
                        data,
                    )
                    .expect("invariant: decoder delivered a full RGBA frame");
                    match self.assets.insert_video_frame(decoded) {
                        Ok(image) => match mode {
                            Mode::Poster => {
                                self.playback = Playback::Ready(Frame {
                                    clip,
                                    image,
                                    position,
                                    transport: Transport::Poster,
                                });
                            }
                            Mode::Play | Mode::Seek => {
                                let Playback::Ready(frame) = &mut self.playback else {
                                    unreachable!("playing a video requires its poster")
                                };
                                frame.image = image;
                                frame.position = position;
                                if mode == Mode::Seek {
                                    frame.transport = Transport::Paused;
                                }
                            }
                        },
                        Err(error) => {
                            tracing::warn!(%error, "display video frame");
                            self.playback = Playback::Failed("Image cache full");
                        }
                    }
                }
                Update::Ended => {
                    self.volume_anchor = None;
                    let Playback::Ready(frame) = &mut self.playback else {
                        unreachable!("only an active video can finish")
                    };
                    frame.transport = Transport::Ended;
                }
                Update::Failed(error) => {
                    tracing::warn!(error=%diagnostics::chain(&error),"play video");
                    self.playback = Playback::Failed(match error {
                        decoder::Error::Start(_) | decoder::Error::Probe(_) => {
                            "Video requires FFmpeg and FFprobe"
                        }
                        decoder::Error::Load(_) => "Couldn’t load this video",
                        decoder::Error::Input(_)
                        | decoder::Error::Task(_)
                        | decoder::Error::Seconds(_)
                        | decoder::Error::Duration(_)
                        | decoder::Error::Invalid
                        | decoder::Error::Read(_)
                        | decoder::Error::Wait(_)
                        | decoder::Error::Metadata(_)
                        | decoder::Error::Decode(_) => "Couldn’t decode this video",
                    });
                }
            }
            self.sync_audio();
        }
        changed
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
    fn toggle(&self) {
        if let Some(previous) = self.active.borrow().upgrade()
            && !Rc::ptr_eq(&previous, &self.session)
            && matches!(
                previous.borrow().playback,
                Playback::Ready(Frame {
                    transport: Transport::Playing(_),
                    ..
                })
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
            Playback::Consent | Playback::Loading(_) | Playback::Failed(_) => 16.0 / 9.0,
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
            changed |= session.borrow_mut().drain();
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
                source,
                fetcher: media.fetcher.clone(),
                assets: media.image_assets.clone(),
                wake: Arc::clone(&media.wake),
                audio: editor_audio::Player::new(),
                volume_drag: None,
                volume_anchor: None,
                playback: Playback::Consent,
            };
            if !session.fetcher.waits_for_consent(&session.source) {
                session.load();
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
