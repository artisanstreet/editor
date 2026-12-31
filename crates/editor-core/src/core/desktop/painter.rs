use super::{
    canvas::{Canvas, CanvasError, Placed, Strokes},
    decoder::{DecodeError, Decoder},
    feed::{Film, News, ProtocolError, Publisher},
};
use crate::core::runtime::{runtime, spawn_blocking};
use artisan_api::desktop::shared::{
    Codecs, Content, DisplayId, Envelope, Extent, Picture, VideoCodec,
};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;

const FAILURES_BEFORE_TILES: u8 = 3;
const PICTURES_AHEAD: usize = 1;

#[derive(Debug, thiserror::Error)]
enum PaintError {
    #[error("draw the remote picture")]
    Canvas(#[from] CanvasError),
    #[error("decode the remote video")]
    Video(#[from] DecodeError),
    #[error("the computer sent {0:?} video, which was not offered")]
    Codec(VideoCodec),
    #[error("read the remote picture")]
    Protocol(#[from] ProtocolError),
}

#[derive(Debug)]
struct Health {
    video: bool,
    failures: u8,
    broken: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Painter {
    pictures: mpsc::Sender<Work>,
    health: Arc<Mutex<Health>>,
}

pub(super) struct Easel<'a>(mpsc::Permit<'a, Work>);

impl Easel<'_> {
    pub(super) fn show(self, picture: Envelope<Picture>) {
        self.0.send(Work::Picture(picture));
    }
}

enum Work {
    Picture(Envelope<Picture>),
    Strokes(DisplayId, Strokes<'static>),
}

enum Outcome {
    Shown,
    MissingKeyFrame,
    AwaitingKeyFrame,
}

enum Video {
    Unstarted,
    Requested,
    Running(Decoder),
}

struct Studio {
    canvas: Canvas,
    video: Video,
    publisher: Publisher,
}

pub(super) async fn start(publisher: Publisher) -> Painter {
    let (pictures, mut waiting) = mpsc::channel(PICTURES_AHEAD);
    let health = Arc::new(Mutex::new(Health {
        video: Decoder::available().await,
        failures: 0,
        broken: false,
    }));
    let painter = Painter {
        pictures,
        health: Arc::clone(&health),
    };
    let mut studio = Studio {
        canvas: Canvas::new(),
        video: Video::Unstarted,
        publisher,
    };
    drop(runtime().spawn(async move {
        while let Some(work) = waiting.recv().await {
            let result = studio.work(work).await;
            let mut health = health.lock().unwrap_or_else(PoisonError::into_inner);
            match result {
                Ok(Outcome::Shown) => health.failures = 0,
                Ok(Outcome::MissingKeyFrame) => health.broken = true,
                Ok(Outcome::AwaitingKeyFrame) => {}
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "show a remote picture");
                    studio.video = Video::Requested;
                    health.broken = true;
                    health.failures = health.failures.saturating_add(1);
                    if health.failures >= FAILURES_BEFORE_TILES {
                        health.video = false;
                    }
                }
            }
        }
    }));
    painter
}

impl Painter {
    pub(super) fn codecs(&self) -> Codecs {
        let health = self.health.lock().unwrap_or_else(PoisonError::into_inner);
        Codecs::video(
            health
                .video
                .then_some(VideoCodec::H264)
                .into_iter()
                .collect(),
        )
    }

    pub(super) fn repaint_needed(&self) -> bool {
        std::mem::take(
            &mut self
                .health
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .broken,
        )
    }

    pub(super) async fn show(&self, picture: Envelope<Picture>) {
        self.work(Work::Picture(picture)).await;
    }

    pub(super) async fn reserve(&self) -> Easel<'_> {
        Easel(self.pictures.reserve().await.unwrap_or_else(|_closed| {
            unreachable!("invariant: the painter outlives the session that feeds it")
        }))
    }

    pub(super) async fn show_strokes(&self, display: DisplayId, strokes: Strokes<'static>) {
        self.work(Work::Strokes(display, strokes)).await;
    }

    async fn work(&self, work: Work) {
        self.pictures.send(work).await.unwrap_or_else(|_closed| {
            unreachable!("invariant: the painter outlives the session that feeds it")
        });
    }
}

impl Studio {
    async fn work(&mut self, work: Work) -> Result<Outcome, PaintError> {
        match work {
            Work::Picture(picture) => self.paint(picture).await,
            Work::Strokes(display, strokes) => {
                let extent = strokes.extent;
                self.draw(display, extent, move |canvas| {
                    canvas.paint(strokes).map_err(PaintError::from)
                })
                .await
            }
        }
    }

    async fn paint(&mut self, picture: Envelope<Picture>) -> Result<Outcome, PaintError> {
        match &picture.message.content {
            Content::Tiles { .. } => {
                if matches!(self.video, Video::Requested) {
                    self.video = Video::Unstarted;
                }
                self.tiles(picture).await
            }
            Content::KeyFrame { codec, bytes } => {
                self.video = Video::Running(Decoder::start(picture.message.extent)?);
                self.film(&picture, *codec, picture.bytes(*bytes)).await
            }
            Content::DeltaFrame { codec, bytes, .. } => {
                self.film(&picture, *codec, picture.bytes(*bytes)).await
            }
        }
    }

    async fn tiles(&mut self, picture: Envelope<Picture>) -> Result<Outcome, PaintError> {
        let (display, extent) = (picture.message.display, picture.message.extent);
        self.draw(display, extent, move |canvas| {
            canvas.paint(strokes(&picture)?).map_err(PaintError::from)
        })
        .await
    }

    async fn draw(
        &mut self,
        display: DisplayId,
        extent: Extent,
        paint: impl FnOnce(&mut Canvas) -> Result<Vec<Placed>, PaintError> + Send + 'static,
    ) -> Result<Outcome, PaintError> {
        let mut canvas = std::mem::replace(&mut self.canvas, Canvas::new());
        let (canvas, painted) = spawn_blocking(move || {
            let painted = paint(&mut canvas);
            (canvas, painted)
        })
        .await
        .expect("invariant: drawing remote tiles does not panic");
        self.canvas = canvas;
        let patches = painted?;
        if !patches.is_empty() {
            self.publisher.publish(News::Painted {
                display,
                extent,
                patches: patches.into_iter().collect(),
            });
        }
        Ok(Outcome::Shown)
    }

    async fn film(
        &mut self,
        picture: &Envelope<Picture>,
        codec: VideoCodec,
        bytes: Result<&[u8], artisan_api::desktop::shared::MissingBlob>,
    ) -> Result<Outcome, PaintError> {
        if codec != VideoCodec::H264 {
            return Err(PaintError::Codec(codec));
        }
        let bytes = bytes.map_err(ProtocolError::from)?;
        let extent = picture.message.extent;
        let decoder = match &mut self.video {
            Video::Running(decoder) => decoder,
            Video::Requested => return Ok(Outcome::AwaitingKeyFrame),
            Video::Unstarted => {
                self.video = Video::Requested;
                return Ok(Outcome::MissingKeyFrame);
            }
        };
        let Some(rgba) = decoder.decode(bytes).await? else {
            return Ok(Outcome::Shown);
        };
        self.canvas.film(extent, &rgba)?;
        self.publisher.publish(News::Filmed(Film {
            display: picture.message.display,
            extent,
            rgba,
        }));
        Ok(Outcome::Shown)
    }
}

fn strokes(picture: &Envelope<Picture>) -> Result<Strokes<'_>, PaintError> {
    let Content::Tiles { copies, tiles } = &picture.message.content else {
        unreachable!("invariant: only tiles are drawn as strokes")
    };
    Ok(Strokes {
        extent: picture.message.extent,
        copies: copies.clone(),
        tiles: tiles
            .iter()
            .map(|tile| Ok((tile.x, tile.y, picture.bytes(tile.bytes)?.into())))
            .collect::<Result<_, artisan_api::desktop::shared::MissingBlob>>()
            .map_err(ProtocolError::from)?,
    })
}

#[cfg(test)]
#[path = "../../../tests/core/desktop/painter.rs"]
mod tests;
