use crate::core::ForgeClient;
use artisan_api::desktop::Input;
use artisan_api::desktop::{Failure, Frame, Poll, Quality, Reply, Request};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{Notify, mpsc};

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error(transparent)]
    Host(#[from] Failure),
    #[error("Desktop connection failed")]
    Connection(#[from] crate::core::client::CallError),
    #[error("Invalid desktop frame")]
    Invalid,
    #[error("Cannot decode desktop tile")]
    Image(#[from] image::ImageError),
}

pub(super) struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Pixels {
    fn apply(&mut self, frame: Frame) -> Result<bool, Error> {
        if frame.width == 0
            || frame.height == 0
            || u64::from(frame.width) * u64::from(frame.height) > 33_554_432
            || frame.tiles.len() + frame.copies.len() > 2048
        {
            return Err(Error::Invalid);
        }
        if frame.tiles.is_empty() && frame.copies.is_empty() {
            return Ok(false);
        }
        if (self.width, self.height) != (frame.width, frame.height) {
            if !frame.copies.is_empty() {
                return Err(Error::Invalid);
            }
            self.width = frame.width;
            self.height = frame.height;
            self.data = vec![0; (frame.width * frame.height * 4) as usize];
        }
        if !frame.copies.is_empty() {
            let previous = self.data.clone();
            for copy in frame.copies {
                if !(1..=256).contains(&copy.width)
                    || !(1..=256).contains(&copy.height)
                    || copy.x >= self.width
                    || copy.width > self.width - copy.x
                    || copy.source.max(copy.y) >= self.height
                    || copy.height > self.height - copy.source.max(copy.y)
                {
                    return Err(Error::Invalid);
                }
                for row in 0..copy.height {
                    let line = |y| (((y + row) * self.width + copy.x) * 4) as usize;
                    let start = line(copy.source);
                    let dest = line(copy.y);
                    let bytes = copy.width as usize * 4;
                    self.data[dest..dest + bytes].copy_from_slice(&previous[start..start + bytes]);
                }
            }
        }
        for tile in frame.tiles {
            let bytes = tile.decode().map_err(|source| {
                tracing::warn!(%source,"invalid tile encoding");
                Error::Invalid
            })?;
            let format = image::guess_format(&bytes)?;
            let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
            reader.set_format(format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(256);
            limits.max_image_height = Some(256);
            limits.max_alloc = Some(4 * 1024 * 1024);
            reader.limits(limits);
            let image = reader.decode()?.into_rgba8();
            if tile.x >= self.width
                || tile.y >= self.height
                || image.width() > self.width - tile.x
                || image.height() > self.height - tile.y
            {
                return Err(Error::Invalid);
            }
            let row = image.width() as usize * 4;
            for (y, src) in image.as_raw().chunks_exact(row).enumerate() {
                let start = ((tile.y as usize + y) * self.width as usize + tile.x as usize) * 4;
                self.data[start..start + row].copy_from_slice(src);
            }
        }
        Ok(true)
    }
}

pub(super) struct Patch {
    pub origin: (u32, u32),
    pub pixels: Pixels,
}

impl Pixels {
    fn patches(&mut self, frame: Frame) -> Result<Vec<Patch>, Error> {
        let mut edge = 512_u32;
        if frame.width > 8192 || frame.height > 8192 {
            return Err(Error::Invalid);
        }
        while frame.width.div_ceil(edge) * frame.height.div_ceil(edge) > 32 {
            edge *= 2;
        }
        let mut changed = std::collections::BTreeSet::new();
        for (x, y) in frame
            .tiles
            .iter()
            .map(|tile| (tile.x, tile.y))
            .chain(frame.copies.iter().map(|copy| (copy.x, copy.y)))
        {
            if x % 256 != 0 || y % 256 != 0 {
                return Err(Error::Invalid);
            }
            changed.insert((x / edge * edge, y / edge * edge));
        }
        if !self.apply(frame)? {
            return Ok(Vec::new());
        }
        Ok(changed
            .into_iter()
            .map(|(x, y)| {
                let width = edge.min(self.width - x);
                let height = edge.min(self.height - y);
                let mut data = Vec::with_capacity((width * height * 4) as usize);
                for row in y..y + height {
                    let start = ((row * self.width + x) * 4) as usize;
                    data.extend_from_slice(&self.data[start..start + width as usize * 4]);
                }
                Patch {
                    origin: (x, y),
                    pixels: Pixels {
                        width,
                        height,
                        data,
                    },
                }
            })
            .collect())
    }
}

pub(super) enum Delivery {
    Image {
        width: u32,
        height: u32,
        patches: Vec<Patch>,
    },
    Clipboard(String),
}

pub(super) type Updates = mpsc::Receiver<Result<Delivery, Error>>;

#[derive(Clone)]
pub(super) struct Queue {
    pending: Arc<Mutex<Poll>>,
    changed: Arc<Notify>,
}

#[derive(Debug, thiserror::Error)]
#[error("the desktop input queue is full")]
pub(super) struct Full;

impl Queue {
    pub(super) fn new(initial: Poll) -> Self {
        Self {
            pending: Arc::new(Mutex::new(initial)),
            changed: Arc::new(Notify::new()),
        }
    }

    pub(super) fn push(&self, next: Poll) -> Result<(), Full> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.mbps = next.mbps;
        pending.quality = next.quality;
        pending.keyboard = next.keyboard;
        for event in next.events {
            if matches!(event, Input::Move { .. })
                && matches!(pending.events.last(), Some(Input::Move { .. }))
            {
                pending.events.pop();
            }
            if matches!(event, Input::Reset) {
                pending.events.clear();
            }
            if pending.events.len() >= 256 {
                return Err(Full);
            }
            pending.events.push(event);
        }
        self.changed.notify_one();
        Ok(())
    }

    fn take(&self, capture: bool) -> Poll {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        Poll {
            capture,
            mbps: pending.mbps,
            quality: pending.quality,
            keyboard: pending.keyboard,
            events: std::mem::take(&mut pending.events),
        }
    }
}

pub(super) fn start(client: ForgeClient, initial: Poll) -> (Queue, Updates) {
    let send = Queue::new(initial);
    let input = send.clone();
    let (frames, receive) = mpsc::channel(1);
    editor_core::runtime::runtime().spawn(async move {
        let result = run(&client, &input, &frames).await;
        if let Err(error) = result
            && frames.send(Err(error)).await.is_err()
        {
            tracing::debug!("desktop viewer closed before error delivery");
        }
    });
    (send, receive)
}

async fn run(
    client: &ForgeClient,
    input: &Queue,
    frames: &mpsc::Sender<Result<Delivery, Error>>,
) -> Result<(), Error> {
    let session = match client.desktop(&Request::Open).await? {
        Reply::Opened(id) => id,
        Reply::Failed(error) => return Err(error.into()),
        Reply::Closed | Reply::Frame(_) => return Err(Error::Invalid),
    };
    let mut pixels = Pixels {
        width: 0,
        height: 0,
        data: Vec::new(),
    };
    let result = async {
        let mut deadline = tokio::time::Instant::now();
        for sequence in 0..u64::MAX {
            if frames.is_closed() {
                break;
            }
            tokio::select! {
                ()=frames.closed()=>break,
                ()=input.changed.notified()=>{},
                ()=tokio::time::sleep_until(deadline)=>{},
            }
            let start = tokio::time::Instant::now();
            let mut poll = input.take(start >= deadline);
            let export = poll
                .events
                .iter()
                .any(|event| matches!(event, Input::ReadClipboard));
            let request = Request::Update {
                session: session.clone(),
                sequence,
                poll: Poll {
                    capture: poll.capture,
                    mbps: poll.mbps,
                    quality: poll.quality,
                    keyboard: poll.keyboard,
                    events: std::mem::take(&mut poll.events),
                },
            };
            let mut bytes = 0_u64;
            match client.desktop(&request).await? {
                Reply::Failed(error) => return Err(Error::Host(error)),
                Reply::Frame(mut frame) => {
                    if let Some(text) = frame.clipboard.take()
                        && export
                        && frames.send(Ok(Delivery::Clipboard(text))).await.is_err()
                    {
                        break;
                    }
                    for tile in &frame.tiles {
                        bytes += tile.pixels.len() as u64;
                    }
                    let patches = pixels.patches(frame)?;
                    if !patches.is_empty()
                        && frames
                            .send(Ok(Delivery::Image {
                                width: pixels.width,
                                height: pixels.height,
                                patches,
                            }))
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                Reply::Opened(_) | Reply::Closed => return Err(Error::Invalid),
            }
            let hz = match poll.quality {
                Quality::Clarity => 60,
                Quality::Balanced => 90,
                Quality::Competitive => 240,
                Quality::Native => 120,
            };
            let pace = poll
                .mbps
                .map_or(0, |rate| bytes * 8 / u64::from(rate.max(1)));
            if poll.capture {
                deadline = start
                    + std::time::Duration::from_micros(pace.max(1_000_000 / hz).min(5_000_000));
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = client.desktop(&Request::Close { session }).await {
        tracing::warn!(%error,"close desktop session");
    }
    result
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/session.rs"]
mod tests;
