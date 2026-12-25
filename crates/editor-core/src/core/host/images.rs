use super::{HostChange, HostCompletion, HostData, HostMessage, project_icons::ICON_EDGE};
use crate::core::runtime::AbortOnDropHandle;
use aqua::images::{
    DecodedImage, ImageAssets, ImageHandle, ImageStatus, MediaError, WeakImageHandle,
};
use artisan_api::{BlobHash, Edge, ImageSize};
use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, VecDeque},
    rc::{Rc, Weak},
    sync::{Arc, Weak as ArcWeak},
};

mod surface;
pub use surface::ImageSurface;

const PARALLEL_COPIES: usize = 4;

#[derive(Debug, Clone)]
pub enum BlobImage {
    Loading,
    Ready(Arc<ImageHandle>),
    Failed(Arc<str>),
}

enum Retained {
    Ready(WeakImageHandle),
    Failed(ArcWeak<str>),
}
impl Retained {
    fn upgrade(&self) -> Option<BlobImage> {
        match self {
            Self::Ready(image) => image
                .upgrade()
                .map(|image| BlobImage::Ready(Arc::new(image))),
            Self::Failed(error) => error.upgrade().map(BlobImage::Failed),
        }
    }
    fn alive(&self) -> bool {
        self.upgrade().is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BlobRequest {
    hash: BlobHash,
    size: ImageSize,
}

type Shown = (BlobHash, Edge);

enum Demand {
    View,
    Direct,
}

#[derive(Clone, Debug, Default)]
pub struct BlobView(Rc<RefCell<Option<BlobImage>>>);

impl BlobView {
    pub fn current(&self) -> Option<BlobImage> {
        self.0.borrow().clone()
    }
}

struct Thumbnail {
    source: Arc<[u8]>,
    light: OnceCell<Option<Arc<ImageHandle>>>,
    dark: OnceCell<Option<Arc<ImageHandle>>>,
}

#[derive(Default)]
struct ImageValues {
    kept: HashMap<Shown, BlobImage>,
    retained: HashMap<Shown, Retained>,
    views: HashMap<Shown, Weak<RefCell<Option<BlobImage>>>>,
    original: Option<(BlobHash, BlobImage)>,
}

#[derive(Debug, Clone)]
pub struct BlobImages {
    values: Weak<RefCell<ImageValues>>,
}
impl BlobImages {
    pub fn observe(&self, hash: &BlobHash, edge: Edge) -> BlobView {
        let Some(values) = self.values.upgrade() else {
            return BlobView::default();
        };
        let mut values = values.borrow_mut();
        let shown = (hash.clone(), edge);
        if let Some(view) = values.views.get(&shown).and_then(Weak::upgrade) {
            return BlobView(view);
        }
        let view = Rc::new(RefCell::new(values.lookup(&shown)));
        values.views.insert(shown, Rc::downgrade(&view));
        BlobView(view)
    }

    pub fn lookup(&self, hash: &BlobHash, edge: Edge) -> Option<BlobImage> {
        self.values
            .upgrade()?
            .borrow()
            .lookup(&(hash.clone(), edge))
    }
    pub fn take_original(&self, hash: &BlobHash) -> Option<BlobImage> {
        let values = self.values.upgrade()?;
        let mut values = values.borrow_mut();
        match &values.original {
            Some((shown, BlobImage::Loading)) if shown == hash => Some(BlobImage::Loading),
            Some((shown, BlobImage::Ready(_) | BlobImage::Failed(_))) if shown == hash => {
                values.original.take().map(|(_, image)| image)
            }
            Some(_) | None => None,
        }
    }
    pub fn release_original(&self, hash: &BlobHash) {
        if let Some(values) = self.values.upgrade() {
            let mut values = values.borrow_mut();
            if values
                .original
                .as_ref()
                .is_some_and(|(shown, _)| shown == hash)
            {
                values.original = None;
            }
        }
    }
}
impl ImageValues {
    fn prune(&mut self) {
        self.retained.retain(|_, result| result.alive());
        self.views.retain(|_, view| view.strong_count() > 0);
    }

    fn publish(&mut self, shown: Shown, image: BlobImage) {
        if let Some(view) = self.views.get(&shown).and_then(Weak::upgrade) {
            view.replace(Some(image.clone()));
        }
        self.kept.insert(shown, image);
    }

    fn lookup(&self, shown: &Shown) -> Option<BlobImage> {
        self.kept
            .get(shown)
            .cloned()
            .or_else(|| self.retained.get(shown).and_then(Retained::upgrade))
    }
}

#[derive(Default)]
pub(super) struct ImageCache {
    values: Rc<RefCell<ImageValues>>,
    thumbnails: HashMap<BlobHash, Thumbnail>,
    loads: HashMap<BlobRequest, (u64, AbortOnDropHandle<()>)>,
    decoding: HashMap<BlobRequest, (u64, AbortOnDropHandle<()>)>,
    waiting: VecDeque<(Shown, Demand)>,
    order: VecDeque<Shown>,
    generation: u64,
    assets: Option<ImageAssets>,
}

impl HostData {
    pub(super) fn painted_thumbnail(
        &self,
        hash: &BlobHash,
        dark: bool,
        paint: impl FnOnce(&[u8]) -> Result<DecodedImage, MediaError>,
    ) -> Option<Arc<ImageHandle>> {
        let assets = self.images.assets.as_ref()?;
        let thumbnail = self.images.thumbnails.get(hash)?;
        let variant = if dark {
            &thumbnail.dark
        } else {
            &thumbnail.light
        };
        variant.get_or_init(|| {
            let image = match paint(&thumbnail.source) {
                Ok(image) => image,
                Err(error) => {
                    tracing::debug!(host = %self.id, image = %hash, %error, "couldn't paint a project icon");
                    return None;
                }
            };
            match assets.insert(image) {
                Ok(handle) => Some(Arc::new(handle)),
                Err(error) => {
                    tracing::debug!(host = %self.id, image = %hash, %error, "couldn't register a project icon");
                    None
                }
            }
        }).clone()
    }

    pub(crate) fn set_image_assets(&mut self, assets: ImageAssets) {
        self.images.assets = Some(assets);
    }
    pub fn image(&self, hash: &BlobHash, edge: Edge) -> Option<BlobImage> {
        self.images.values.borrow().lookup(&(hash.clone(), edge))
    }
    pub fn blob_images(&self) -> BlobImages {
        BlobImages {
            values: Rc::downgrade(&self.images.values),
        }
    }
    pub fn load_image(&mut self, hash: BlobHash, edge: Edge, retry: bool) {
        let shown = (hash, edge);
        let mut values = self.images.values.borrow_mut();
        values.prune();
        if retry && matches!(values.lookup(&shown), Some(BlobImage::Failed(_))) {
            values.retained.remove(&shown);
            values.kept.remove(&shown);
            self.images.order.retain(|old| old != &shown);
        }
        if matches!(values.kept.get(&shown), Some(BlobImage::Ready(_))) {
            self.images.order.retain(|old| old != &shown);
            self.images.order.push_back(shown);
            return;
        }
        if values.kept.contains_key(&shown)
            || values
                .retained
                .get(&shown)
                .and_then(Retained::upgrade)
                .is_some()
        {
            return;
        }
        let demand = if values.views.contains_key(&shown) {
            Demand::View
        } else {
            Demand::Direct
        };
        values.publish(shown.clone(), BlobImage::Loading);
        drop(values);
        self.images.waiting.push_back((shown, demand));
        self.start_copies();
    }

    fn start_copies(&mut self) {
        while self.images.loads.len() + self.images.decoding.len() < PARALLEL_COPIES {
            let Some((shown, demand)) = self.images.waiting.pop_front() else {
                break;
            };
            if matches!(demand, Demand::View) {
                let mut values = self.images.values.borrow_mut();
                if values.views.get(&shown).and_then(Weak::upgrade).is_none() {
                    values.kept.remove(&shown);
                    continue;
                }
            }
            let (hash, edge) = shown;
            self.fetch_image(BlobRequest {
                hash,
                size: ImageSize::Fit(edge),
            });
        }
    }
    pub fn load_original(&mut self, hash: BlobHash) {
        let originals = |request: &BlobRequest, _: &mut (u64, AbortOnDropHandle<()>)| {
            request.size != ImageSize::Original
        };
        self.images.loads.retain(originals);
        self.images.decoding.retain(originals);
        self.images.values.borrow_mut().original = Some((hash.clone(), BlobImage::Loading));
        self.fetch_image(BlobRequest {
            hash,
            size: ImageSize::Original,
        });
    }
    fn fetch_image(&mut self, request: BlobRequest) {
        self.images.generation = self.images.generation.wrapping_add(1);
        let generation = self.images.generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let key = request.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.blob(&key.hash, key.size).await;
            sender
                .offer(HostCompletion::Image(key, generation, result))
                .await;
        });
        self.images
            .loads
            .insert(request, (generation, AbortOnDropHandle::new(task)));
    }
    pub(super) fn finish_image_download(
        &mut self,
        request: BlobRequest,
        generation: u64,
        result: Result<Vec<u8>, crate::core::client::CallError>,
    ) -> bool {
        if self
            .images
            .loads
            .get(&request)
            .is_none_or(|(current, _)| *current != generation)
        {
            return false;
        }
        self.images.loads.remove(&request);
        match (result, self.images.assets.as_ref()) {
            (Ok(bytes), Some(_)) if bytes.len() > artisan_api::TUNNEL_BODY_MAX_BYTES => {
                self.finish_image(
                    request,
                    Err("Image exceeds the connection's transfer limit".into()),
                );
                true
            }
            (Ok(bytes), Some(assets)) => {
                let bytes = Arc::<[u8]>::from(bytes);
                if request.size == ImageSize::Fit(Edge::SMALLEST) && bytes.len() <= 128 * 1024 {
                    self.images.thumbnails.insert(
                        request.hash.clone(),
                        Thumbnail {
                            source: Arc::clone(&bytes),
                            light: OnceCell::new(),
                            dark: OnceCell::new(),
                        },
                    );
                }
                match assets.decode_preview(bytes) {
                    Ok(handle) => {
                        let assets = assets.clone();
                        self.watch_decode(request, generation, &assets, handle);
                        false
                    }
                    Err(error) => {
                        tracing::debug!(host = %self.id, image = %request.hash, %error, "couldn't start decoding an image");
                        self.finish_image(request, Err(::diagnostics::chain(&error)));
                        true
                    }
                }
            }
            (Ok(_), None) => {
                self.finish_image(request, Err("This Editor can't decode images.".into()));
                true
            }
            (Err(error), _) => {
                self.finish_image(request, Err(::diagnostics::chain(&error)));
                true
            }
        }
    }
    fn watch_decode(
        &mut self,
        request: BlobRequest,
        generation: u64,
        assets: &ImageAssets,
        handle: ImageHandle,
    ) {
        let notify = Arc::new(tokio::sync::Notify::new());
        let signal = Arc::clone(&notify);
        let subscription = assets.subscribe(Arc::new(move || signal.notify_one()));
        let sender = self.delivery.sender().map(HostMessage::completion);
        let key = request.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let _subscription = subscription;
            let result = loop {
                match handle.status() {
                    ImageStatus::Pending => notify.notified().await,
                    ImageStatus::Ready { .. } => break Ok(Arc::new(handle)),
                    ImageStatus::Failed(error) => {
                        tracing::debug!(image = %key.hash, %error, "couldn't decode an image");
                        break Err(::diagnostics::chain(&error));
                    }
                    ImageStatus::Cancelled => break Err("Image loading cancelled".into()),
                }
            };
            sender
                .offer(HostCompletion::DecodedImage(key, generation, result))
                .await;
        });
        self.images
            .decoding
            .insert(request, (generation, AbortOnDropHandle::new(task)));
    }
    pub(super) fn finish_decoded_image(
        &mut self,
        request: BlobRequest,
        generation: u64,
        result: Result<Arc<ImageHandle>, String>,
    ) -> bool {
        if self
            .images
            .decoding
            .get(&request)
            .is_none_or(|(current, _)| *current != generation)
        {
            return false;
        }
        self.images.decoding.remove(&request);
        self.finish_image(request, result);
        true
    }
    fn finish_image(&mut self, request: BlobRequest, result: Result<Arc<ImageHandle>, String>) {
        self.start_copies();
        let image = match result {
            Ok(image) => BlobImage::Ready(image),
            Err(error) => BlobImage::Failed(error.into()),
        };
        let mut values = self.images.values.borrow_mut();
        let edge = match request.size {
            ImageSize::Fit(edge) => edge,
            ImageSize::Original => {
                match &values.original {
                    Some((wanted, BlobImage::Loading)) if *wanted == request.hash => {
                        values.original = Some((request.hash, image));
                    }
                    Some(_) | None => tracing::debug!(
                        host = %self.id,
                        image = %request.hash,
                        "the viewer closed before its original image arrived"
                    ),
                }
                return;
            }
        };
        let shown = (request.hash, edge);
        if edge == ICON_EDGE && self.project_icons.shows(&shown.0) {
            self.pending_events.changed(HostChange::Icons);
        }
        if edge == Edge::SMALLEST && matches!(image, BlobImage::Failed(_)) {
            self.images.thumbnails.remove(&shown.0);
        }
        values.retained.remove(&shown);
        values.publish(shown.clone(), image);
        self.images.order.push_back(shown);
        while self.images.order.len() > 1
            && (self.images.order.len() > 16
                || values
                    .kept
                    .values()
                    .filter_map(|image| match image {
                        BlobImage::Ready(image) => image.decoded_bytes(),
                        BlobImage::Loading | BlobImage::Failed(_) => None,
                    })
                    .sum::<u64>()
                    > 4 * 1024 * 1024)
        {
            let Some(oldest) = self.images.order.pop_front() else {
                break;
            };
            if oldest.1 == Edge::SMALLEST {
                self.images.thumbnails.remove(&oldest.0);
            }
            match values.kept.remove(&oldest) {
                Some(BlobImage::Ready(image)) => {
                    values
                        .retained
                        .insert(oldest, Retained::Ready(image.downgrade()));
                }
                Some(BlobImage::Failed(error)) => {
                    values
                        .retained
                        .insert(oldest, Retained::Failed(Arc::downgrade(&error)));
                }
                Some(BlobImage::Loading) | None => {}
            }
        }
        values.prune();
    }
}
