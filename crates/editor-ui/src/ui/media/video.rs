use super::source::{MediaFetcher, MediaLoadError, MediaProvider, MediaSource, load_image_bytes};
use crate::ui::kit::{Button, ButtonSize, ButtonTone, Space, Spaced, TextRole};
use crate::ui::markdown::presenter::MediaServices;
use crate::ui::theme::ArtisanTheme;
use aqua::images::{ImageAssets, ImageHandle};
use aqua_ui::element::{Container, Element, Media};
use editor_core::delivery::{DeliverySender, OwnedDelivery};
use editor_core::runtime::{AbortOnDropHandle, runtime};
use std::cell::RefCell;
use std::io::{Seek, Write};
use std::num::NonZeroUsize;
use std::process::Stdio;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

const WIDTH: u32 = 768;
const HEIGHT: u32 = 432;
const FPS: u32 = 24;

#[derive(Debug, thiserror::Error)]
enum PlaybackError {
    #[error("load the video")]
    Load(#[from] MediaLoadError),
    #[error("prepare the video input")]
    Input(#[source] std::io::Error),
    #[error("prepare the video input task")]
    Task(#[from] tokio::task::JoinError),
    #[error("start FFmpeg")]
    Start(#[source] std::io::Error),
    #[error("read video frames")]
    Read(#[source] std::io::Error),
    #[error("wait for FFmpeg")]
    Wait(#[source] std::io::Error),
    #[error("FFmpeg returned {0}")]
    Decode(std::process::ExitStatus),
}

enum Update {
    Frame(Vec<u8>),
    Finished(Result<(), PlaybackError>),
}

fn input(bytes: &[u8]) -> std::io::Result<std::fs::File> {
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

async fn play(
    source: MediaSource,
    provider: MediaProvider,
    frames: DeliverySender<Update>,
    mut paused: watch::Receiver<bool>,
    audio: editor_audio::Player,
) -> Result<(), PlaybackError> {
    let scope = provider.scope().to_owned();
    let fetcher = MediaFetcher::new(scope, move |request| provider.fetch(request));
    let video = load_image_bytes(
        &source,
        Some(&fetcher),
        &editor_core::media_http::client(),
        artisan_api::ImageSize::Original,
    )
    .await?;
    let data = Arc::clone(&video.bytes);
    let file = tokio::task::spawn_blocking(move || input(&data))
        .await?
        .map_err(PlaybackError::Input)?;
    let mut command = tokio::process::Command::new("ffmpeg");
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut decoder = command
        .args(["-nostdin", "-loglevel", "error", "-protocol_whitelist", "fd,pipe", "-format_whitelist", "mov,matroska,avi,ogg", "-threads", "2", "-i", "fd:", "-an", "-vf"])
        .arg(format!("fps={FPS},scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease,pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"))
        .args(["-threads","1","-pix_fmt","rgba","-f","rawvideo","pipe:1"])
        .stdin(Stdio::from(file)).stdout(Stdio::piped()).stderr(Stdio::null())
        .kill_on_drop(true).spawn().map_err(PlaybackError::Start)?;
    let mut output = decoder
        .stdout
        .take()
        .expect("invariant: the video decoder has piped output");
    let mut soundtrack = Some(video.bytes);
    drop(video.permit);
    let mut clock = tokio::time::interval(Duration::from_secs(1) / FPS);
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let mut frame = vec![0; (WIDTH * HEIGHT * 4) as usize];
        if output
            .read(&mut frame[..1])
            .await
            .map_err(PlaybackError::Read)?
            == 0
        {
            break;
        }
        output
            .read_exact(&mut frame[1..])
            .await
            .map_err(PlaybackError::Read)?;
        if paused.wait_for(|paused| !paused).await.is_err() {
            return Ok(());
        }
        if let Some(bytes) = soundtrack.take() {
            audio.play_bytes(std::path::Path::new("video"), bytes);
            clock.reset_immediately();
        }
        clock.tick().await;
        if frames.send(Update::Frame(frame)).await.is_err() {
            return Ok(());
        }
    }
    let status = decoder.wait().await.map_err(PlaybackError::Wait)?;
    if status.success() {
        Ok(())
    } else {
        Err(PlaybackError::Decode(status))
    }
}

enum Playback {
    Starting,
    Playing(ImageHandle),
    Paused(ImageHandle),
    Ended,
    Failed(&'static str),
}

struct Session {
    key: String,
    source: MediaSource,
    assets: ImageAssets,
    audio: editor_audio::Player,
    frames: OwnedDelivery<Update>,
    paused: watch::Sender<bool>,
    playback: Playback,
    worker: AbortOnDropHandle<()>,
}

impl Session {
    fn start(key: String, source: MediaSource, media: &MediaServices) -> Self {
        let frames = OwnedDelivery::new(NonZeroUsize::MIN);
        frames.mailbox().set_waker(Arc::clone(&media.wake));
        let (paused, control) = watch::channel(false);
        let audio = editor_audio::Player::new();
        let sender = frames.sender();
        let playback = play(
            source.clone(),
            media.fetcher.provider(),
            frames.sender(),
            control,
            audio.clone(),
        );
        let worker = AbortOnDropHandle::new(runtime().spawn(async move {
            sender.offer(Update::Finished(playback.await)).await;
        }));
        Self {
            key,
            source,
            assets: media.image_assets.clone(),
            audio,
            frames,
            paused,
            playback: Playback::Starting,
            worker,
        }
    }

    fn toggle(&mut self) -> bool {
        match &self.playback {
            Playback::Playing(frame) => {
                self.paused.send_replace(true);
                self.audio.pause();
                self.playback = Playback::Paused(frame.clone());
                true
            }
            Playback::Paused(frame) => {
                self.paused.send_replace(false);
                self.audio.resume();
                self.playback = Playback::Playing(frame.clone());
                true
            }
            Playback::Starting | Playback::Ended | Playback::Failed(_) => false,
        }
    }

    fn drain(&mut self) -> bool {
        if matches!(self.playback, Playback::Paused(_)) {
            return false;
        }
        let updates = self.frames.drain();
        let changed = !updates.is_empty();
        for update in updates {
            self.playback = match update {
                Update::Frame(data) => {
                    let frame = aqua_media::decode::DecodedImage::from_rgba(WIDTH, HEIGHT, data)
                        .expect("invariant: read a complete RGBA frame");
                    match self.assets.insert(frame) {
                        Ok(image) => Playback::Playing(image),
                        Err(error) => {
                            tracing::warn!(%error,"display video frame");
                            self.worker.abort();
                            self.audio.pause();
                            Playback::Failed("Not enough space to display this video")
                        }
                    }
                }
                Update::Finished(result) => {
                    self.audio.pause();
                    match result {
                        Ok(()) => Playback::Ended,
                        Err(error) => {
                            tracing::warn!(error = %diagnostics::chain(&error),"play video");
                            if matches!(error, PlaybackError::Start(_)) {
                                Playback::Failed("Inline playback needs FFmpeg on this device")
                            } else {
                                Playback::Failed("Couldn’t play this video")
                            }
                        }
                    }
                }
            };
        }
        changed
    }
}

#[derive(Clone, Default)]
pub(crate) struct Videos(Rc<RefCell<Option<Session>>>);

impl Videos {
    pub(crate) fn release(&self, prefix: &str) {
        self.0
            .borrow_mut()
            .take_if(|session| session.key.starts_with(prefix));
    }

    pub(crate) fn drain(&self) -> bool {
        self.0.borrow_mut().as_mut().is_some_and(Session::drain)
    }

    pub(crate) fn view(
        &self,
        key: String,
        source: MediaSource,
        name: &str,
        theme: &ArtisanTheme,
        media: &MediaServices,
        invalidate: &Rc<dyn Fn()>,
    ) -> Element {
        let current = self.0.borrow();
        let active = current
            .as_ref()
            .filter(|session| session.key == key && session.source.raw() == source.raw());
        let mut column = Container::column().spaced(Space::S4);
        let action = match active.map(|session| &session.playback) {
            Some(playback @ (Playback::Playing(image) | Playback::Paused(image))) => {
                let width = media.width.min(768.0);
                column = column.child(
                    Media::new(image.clone())
                        .width(width)
                        .height(width * 9.0 / 16.0)
                        .build(),
                );
                if matches!(playback, Playback::Playing(_)) {
                    "Pause"
                } else {
                    "Resume"
                }
            }
            Some(Playback::Failed(message)) => {
                column = column.child(TextRole::Label.text(theme, *message).build());
                "Retry"
            }
            Some(Playback::Ended) => "Replay",
            Some(Playback::Starting) => "Cancel",
            None if media.fetcher.waits_for_consent(&source) => "Load and play remote video",
            None => "Play video",
        };
        let player = self.clone();
        let invalidate = Rc::clone(invalidate);
        let media = media.clone();
        let label = if name.is_empty() {
            action.to_owned()
        } else {
            format!("{action} · {name}")
        };
        column
            .child(
                Button::text(key.clone(), *theme, ButtonTone::Neutral, label)
                    .size(ButtonSize::Sm)
                    .on_activate(move |_| {
                        let mut current = player.0.borrow_mut();
                        if let Some(active) = current
                            .as_mut()
                            .filter(|s| s.key == key && s.source.raw() == source.raw())
                            && (active.toggle() || matches!(active.playback, Playback::Starting))
                        {
                            if matches!(active.playback, Playback::Starting) {
                                current.take();
                            }
                        } else {
                            *current = Some(Session::start(key.clone(), source.clone(), &media));
                        }
                        drop(current);
                        invalidate();
                    })
                    .build(),
            )
            .build()
    }
}
