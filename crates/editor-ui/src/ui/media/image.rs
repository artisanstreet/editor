use std::{cell::RefCell, collections::BTreeMap, num::NonZeroUsize, rc::Rc, sync::Arc};

use aqua::images::{ImageAssetError, ImageAssets, ImageHandle, ImageStatus};
use aqua_media::decode::{self, Detail, Still};
use artisan_api::ImageSize;
use editor_core::host::ImageSurface;
use editor_core::media::MediaData;
use editor_core::runtime::AbortHandle;

use super::{
    resource_cache::{Load, LoadTicket, ResourceLoader},
    source::{self, MediaFetcher, MediaLoadError, MediaSource, Owned, Parsed, PreviewInput},
};
use editor_core::{delivery::OwnedDelivery, media_http, runtime};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImageError {
    Load(MediaLoadError),
    Asset(ImageAssetError),
    Cancelled,
}

impl ImageError {
    #[must_use]
    pub(crate) const fn summary(&self) -> &'static str {
        match self {
            Self::Load(MediaLoadError::Invalid) => "Not a valid image path",
            Self::Load(MediaLoadError::TooLarge) => "Too large to preview",
            Self::Load(MediaLoadError::Fetch(source::MediaFailure::Missing)) => "File not found",
            Self::Load(MediaLoadError::Fetch(source::MediaFailure::ForgeUnreachable(_))) => {
                "Forge didn't answer"
            }
            Self::Load(MediaLoadError::Fetch(source::MediaFailure::ServerUnreachable(_))) => {
                "The image's server didn't answer"
            }
            Self::Load(MediaLoadError::Fetch(source::MediaFailure::Unreadable(_))) => {
                "Couldn't read the file"
            }
            Self::Asset(ImageAssetError::Decode(_)) => "Couldn't decode image",
            Self::Asset(ImageAssetError::OverBudget) => "Image exceeds decoder limits",
            Self::Asset(
                ImageAssetError::Upload(_) | ImageAssetError::Worker(_) | ImageAssetError::Spill(_),
            ) => "Couldn't display image",
            Self::Cancelled => "Image loading cancelled",
        }
    }

    #[must_use]
    pub(crate) const fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Load(MediaLoadError::Fetch(_)) | Self::Asset(_) | Self::Cancelled
        )
    }
}

#[derive(Debug)]
pub struct ImageLoader;

#[derive(Clone, Debug)]
pub struct PreviewImage {
    pub(crate) handle: ImageHandle,
    pub(crate) surface: ImageSurface,
    pub(crate) dimensions: (u32, u32),
}

impl PreviewImage {
    fn new(handle: ImageHandle, dimensions: (u32, u32)) -> Self {
        let surface = ImageSurface::for_preview(Some(&handle));
        Self {
            handle,
            surface,
            dimensions,
        }
    }
}

impl ResourceLoader for ImageLoader {
    type Source = Owned<ImageKey>;
    type Output = Result<PreviewImage, ImageError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImageKey {
    parsed: Parsed,
    size: ImageSize,
}

pub(crate) fn sized_by_forge(source: &MediaSource) -> bool {
    matches!(source.parsed(), Parsed::File { path, .. } if !path.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gif")))
}

pub(crate) fn cache_key(
    fetcher: &MediaFetcher,
    source: &MediaSource,
    part: &str,
    size: ImageSize,
) -> Owned<ImageKey> {
    let immutable = matches!(source.parsed(), Parsed::Data(_));
    Owned::new(
        fetcher.asset_owner(part, immutable),
        ImageKey {
            parsed: source.parsed().clone(),
            size: if sized_by_forge(source) {
                size
            } else {
                ImageSize::Original
            },
        },
    )
}

struct Completion {
    id: u64,
    result: Result<Delivery, ImageError>,
}

enum Delivery {
    Encoded(PreviewInput),
    Thumbnail(Still),
}

enum Phase {
    Fetching,
    Decoding(ImageHandle, MediaData),
}

async fn thumbnail(input: MediaData) -> Result<Delivery, ImageError> {
    let permit = source::media_permit().await;
    runtime::spawn_blocking(move || {
        let _permit = permit;
        let detail = Detail::covering(512.0);
        let bytes = u64::from(detail.long_side()).pow(2) * 4;
        let failed = |error: decode::MediaError| {
            ImageError::Asset(ImageAssetError::Decode(error.to_string()))
        };
        match input {
            MediaData::Bytes(source) => {
                if decode::is_svg(&source) || decode::animation::is_animated(&source) {
                    return Err(ImageError::Asset(ImageAssetError::OverBudget));
                }
                decode::decode_still(&source, detail, bytes)
            }
            #[cfg(not(target_arch = "wasm32"))]
            MediaData::File(file) => {
                let mut reader = std::io::BufReader::new(file.reopen().map_err(|error| {
                    ImageError::Load(MediaLoadError::Fetch(source::MediaFailure::Unreadable(
                        Arc::new(error),
                    )))
                })?);
                let decode::ReaderFormat::Still(format) =
                    decode::reader_format(&mut reader).map_err(failed)?
                else {
                    return Err(ImageError::Asset(ImageAssetError::OverBudget));
                };
                decode::still::decode_still_reader(reader, format, detail, bytes)
            }
        }
        .map(Delivery::Thumbnail)
        .map_err(failed)
    })
    .await
    .map_err(|error| ImageError::Asset(ImageAssetError::Worker(error.to_string())))?
}

struct Job {
    owners: Vec<Arc<[u64]>>,
    cache_id: u64,
    key: Owned<ImageKey>,
    ticket: LoadTicket<ImageLoader>,
    abort: AbortHandle,
    phase: Phase,
}

impl Job {
    fn publish(self, result: Result<PreviewImage, ImageError>) {
        self.ticket.publish(result, drop);
    }
}

struct State {
    next: u64,
    jobs: BTreeMap<u64, Job>,
    delivery: OwnedDelivery<Completion>,
}

impl Drop for State {
    fn drop(&mut self) {
        for job in self.jobs.values() {
            job.ticket.cancel();
            job.abort.abort();
        }
    }
}

#[derive(Clone)]
pub struct Images {
    state: Rc<RefCell<State>>,
}

impl std::fmt::Debug for Images {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Images").finish_non_exhaustive()
    }
}

impl Default for Images {
    fn default() -> Self {
        Self::new()
    }
}

impl Images {
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                next: 0,
                jobs: BTreeMap::new(),
                delivery: OwnedDelivery::new(
                    const {
                        NonZeroUsize::new(16)
                            .expect("invariant: the delivery capacity 16 is nonzero")
                    },
                ),
            })),
        }
    }

    pub fn bind(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        ctx.bind_mailbox(window, self.state.borrow().delivery.mailbox());
    }

    pub(crate) fn release(
        &self,
        fetcher: &MediaFetcher,
        source: &MediaSource,
        part: &str,
        size: ImageSize,
        waiter: u64,
    ) {
        let key = cache_key(fetcher, source, part, size);
        fetcher.resources().withdraw::<ImageLoader>(&key, waiter);
        self.discard_stale();
    }

    pub fn request(
        &self,
        fetcher: &MediaFetcher,
        source: &MediaSource,
        part: &str,
        size: ImageSize,
        waiter: u64,
        wake: aqua::mailbox::Wake,
    ) -> Option<Result<ImageHandle, ImageError>> {
        self.preview(fetcher, source, part, size, waiter, wake)
            .map(|result| result.map(|image| image.handle))
    }

    pub(crate) fn preview(
        &self,
        fetcher: &MediaFetcher,
        source: &MediaSource,
        part: &str,
        size: ImageSize,
        waiter: u64,
        wake: aqua::mailbox::Wake,
    ) -> Option<Result<PreviewImage, ImageError>> {
        self.discard_stale();
        let key = cache_key(fetcher, source, part, size);
        match fetcher
            .resources()
            .load::<ImageLoader>(fetcher.owner(), &key, waiter, wake)
        {
            Load::Ready(result) => Some(result),
            Load::Pending => {
                let mut state = self.state.borrow_mut();
                if let Some(job) = state
                    .jobs
                    .values_mut()
                    .find(|job| job.cache_id == fetcher.resources().id() && job.key == key)
                    && !job.owners.iter().any(|owner| owner == fetcher.owner())
                {
                    job.owners.push(Arc::clone(fetcher.owner()));
                }
                None
            }
            Load::Start(ticket) => {
                let mut state = self.state.borrow_mut();
                let id = state.next;
                state.next = state.next.wrapping_add(1);
                let sender = state.delivery.sender();
                let source = source.clone();
                let provider = fetcher.provider();
                let size = key.source.size;
                let task = runtime::runtime().spawn(async move {
                    let result =
                        source::load_preview(&source, Some(&provider), &media_http::client(), size)
                            .await
                            .map(Delivery::Encoded)
                            .map_err(ImageError::Load);
                    sender.offer(Completion { id, result }).await;
                });
                let abort = task.abort_handle();
                if ticket.attach(abort.clone()) {
                    state.jobs.insert(
                        id,
                        Job {
                            owners: vec![Arc::clone(fetcher.owner())],
                            cache_id: fetcher.resources().id(),
                            key,
                            ticket,
                            abort,
                            phase: Phase::Fetching,
                        },
                    );
                }
                None
            }
        }
    }

    pub fn drain(&self, assets: &ImageAssets) -> bool {
        let completions = self.state.borrow_mut().delivery.drain();
        let mut changed = false;
        for completion in completions {
            let Some(mut job) = self.state.borrow_mut().jobs.remove(&completion.id) else {
                continue;
            };
            if !job.ticket.current() {
                job.abort.abort();
                continue;
            }
            match completion.result {
                Ok(Delivery::Encoded(bytes)) => {
                    let encoded = bytes.data.clone();
                    match bytes.decode(assets) {
                        Ok(image) => {
                            job.phase = Phase::Decoding(image, encoded);
                            self.state.borrow_mut().jobs.insert(completion.id, job);
                        }
                        Err(ImageAssetError::OverBudget) => self.reduce(job, encoded),
                        Err(error) => job.publish(Err(ImageError::Asset(error))),
                    }
                }
                Ok(Delivery::Thumbnail(still)) => job.publish(
                    assets
                        .insert(still.image)
                        .map(|handle| PreviewImage::new(handle, still.source))
                        .map_err(ImageError::Asset),
                ),
                Err(error) => job.publish(Err(error)),
            }
            changed = true;
        }
        self.poll_assets() || changed
    }

    fn reduce(&self, mut job: Job, encoded: MediaData) {
        let mut state = self.state.borrow_mut();
        let id = state.next;
        state.next = state.next.wrapping_add(1);
        let sender = state.delivery.sender();
        let task = runtime::runtime().spawn(async move {
            let result = thumbnail(encoded).await;
            sender.offer(Completion { id, result }).await;
        });
        job.phase = Phase::Fetching;
        job.abort = task.abort_handle();
        state.jobs.insert(id, job);
    }

    pub fn poll_assets(&self) -> bool {
        self.discard_stale();
        let jobs = {
            let mut state = self.state.borrow_mut();
            let (ready, waiting): (BTreeMap<u64, Job>, BTreeMap<u64, Job>) =
                std::mem::take(&mut state.jobs)
                    .into_iter()
                    .partition(|(_, job)| match &job.phase {
                        Phase::Decoding(image, _) => {
                            !matches!(image.status(), ImageStatus::Pending)
                        }
                        Phase::Fetching => false,
                    });
            state.jobs = waiting;
            ready.into_values().collect::<Vec<_>>()
        };
        let changed = !jobs.is_empty();
        for mut job in jobs {
            let Phase::Decoding(image, encoded) =
                std::mem::replace(&mut job.phase, Phase::Fetching)
            else {
                unreachable!(
                    "invariant: only decoded image jobs can settle in cache {}",
                    job.cache_id
                );
            };
            match image.status() {
                ImageStatus::Ready { width, height } => {
                    job.publish(Ok(PreviewImage::new(image, (width, height))));
                }
                ImageStatus::Failed(ImageAssetError::OverBudget) => self.reduce(job, encoded),
                ImageStatus::Failed(error) => job.publish(Err(ImageError::Asset(error))),
                ImageStatus::Cancelled => job.publish(Err(ImageError::Cancelled)),
                ImageStatus::Pending => unreachable!(
                    "invariant: image {:?} returned to pending after decode",
                    image.id()
                ),
            }
        }
        changed
    }

    fn discard_stale(&self) {
        self.state.borrow_mut().jobs.retain(|_, job| {
            let current = job.ticket.current();
            if !current {
                job.abort.abort();
            }
            current
        });
    }

    pub fn clear(&self) {
        let mut state = self.state.borrow_mut();
        for job in std::mem::take(&mut state.jobs).into_values() {
            job.ticket.cancel();
            job.abort.abort();
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/ui/media/image.rs"]
mod tests;
