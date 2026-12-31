use super::shelf::{KeepImageError, ReadKeptImageError, Shelf};
use artisan_api::{BlobHash, MAX_MESSAGE_IMAGES};
use web_time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Encoding,
    Uploading(BlobHash),
    Ready(BlobHash),
    Failed(String),
}
impl State {
    pub(crate) const fn hash(&self) -> Option<&BlobHash> {
        match self {
            Self::Uploading(hash) | Self::Ready(hash) => Some(hash),
            Self::Encoding | Self::Failed(_) => None,
        }
    }
    pub(crate) fn failure(&self) -> Option<&str> {
        match self {
            Self::Failed(reason) => Some(reason),
            Self::Encoding | Self::Uploading(_) | Self::Ready(_) => None,
        }
    }
}

use aqua::images::{ImageAssets, ImageHandle, ImageStatus};
use editor_core::{ForgeClient, delivery::Delivery, runtime::runtime};
use std::{
    hash::{Hash, Hasher},
    num::NonZeroUsize,
    path::PathBuf,
    sync::Arc,
};

#[derive(Debug)]
pub enum Source {
    Bytes(Vec<u8>),
    Path(PathBuf),
    Clipboard(aqua_ui::input::PasteImage),
}

#[derive(Debug, thiserror::Error)]
pub enum ReadImageError {
    #[error("{} is not a regular image file", path.display())]
    NotRegular { path: PathBuf },
    #[error("convert {}", path.display())]
    Convert {
        path: PathBuf,
        #[source]
        source: super::encode::EncodeError,
    },
    #[error("the pasted {width}×{height} image is too large to encode")]
    ClipboardExtent {
        width: usize,
        height: usize,
        #[source]
        source: std::num::TryFromIntError,
    },
    #[error("encode the pasted image")]
    Clipboard(#[source] image::ImageError),
    #[error("read {}", path.display())]
    File {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Source {
    fn read(&self) -> Result<Vec<u8>, ReadImageError> {
        use image::ImageEncoder as _;
        use std::io::Read as _;
        let bytes = match self {
            Self::Bytes(bytes) => bytes.clone(),
            Self::Clipboard(image) => {
                if let Some(bytes) = image.encoded() {
                    return Ok(bytes.to_vec());
                }
                let extent = |source| ReadImageError::ClipboardExtent {
                    width: image.width(),
                    height: image.height(),
                    source,
                };
                let mut bytes = Vec::new();
                image::codecs::png::PngEncoder::new(&mut bytes)
                    .write_image(
                        image.rgba(),
                        u32::try_from(image.width()).map_err(extent)?,
                        u32::try_from(image.height()).map_err(extent)?,
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(ReadImageError::Clipboard)?;
                bytes
            }
            Self::Path(path) => {
                let failed = |source| ReadImageError::File {
                    path: path.clone(),
                    source,
                };
                if !path.metadata().map_err(failed)?.is_file() {
                    return Err(ReadImageError::NotRegular { path: path.clone() });
                }
                let file = std::fs::File::open(path).map_err(failed)?;
                let size = file.metadata().map_err(failed)?.len();
                let mut reader = std::io::BufReader::new(file);
                if size > artisan_api::TUNNEL_BODY_MAX_BYTES as u64
                    && let Some(webp) =
                        super::encode::large_file(&mut reader).map_err(|source| {
                            ReadImageError::Convert {
                                path: path.clone(),
                                source,
                            }
                        })?
                {
                    return Ok(webp);
                }
                let mut bytes = Vec::new();
                reader.take(size).read_to_end(&mut bytes).map_err(failed)?;
                if bytes.len() as u64 != size {
                    return Err(failed(std::io::ErrorKind::UnexpectedEof.into()));
                }
                bytes
            }
        };
        Ok(bytes)
    }
}

#[derive(Debug)]
pub struct Attachment {
    pub key: u64,
    pub(crate) name: String,
    pub(crate) state: State,
    pub preview: Option<ImageHandle>,
    pending_preview: Option<ImageHandle>,
    pub(crate) preview_error: Option<String>,
    pub(crate) revealed: Option<Instant>,
    pub(crate) shown: bool,
    added: Instant,
    source: Option<(u64, usize)>,
    origin: Option<Arc<Source>>,
    task: Option<editor_core::runtime::AbortHandle>,
    in_text: bool,
}

#[derive(Clone, Debug)]
pub struct PendingUpload {
    pub(crate) positions: Vec<super::image_marks::Position>,
    origin: Arc<Source>,
    name: String,
}

impl PendingUpload {
    pub(crate) const KEPT_NAME: &str = "Pasted image";

    pub(crate) fn kept(bytes: Vec<u8>) -> Self {
        Self {
            positions: Vec::new(),
            origin: Arc::new(Source::Bytes(bytes)),
            name: Self::KEPT_NAME.to_owned(),
        }
    }

    pub(crate) fn held(source: Source, name: String) -> Self {
        Self {
            positions: Vec::new(),
            origin: Arc::new(source),
            name,
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn read(&self) -> Result<Vec<u8>, ReadImageError> {
        self.origin.read()
    }
}

static NEXT_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn next_key() -> u64 {
    NEXT_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

const WAIT_BEFORE_SHIMMER: std::time::Duration = std::time::Duration::from_secs(1);

impl Attachment {
    pub(crate) fn mark(&self) -> char {
        super::image_marks::mark(self.key)
    }

    pub(crate) const fn preparing(&self) -> bool {
        matches!(self.state, State::Encoding | State::Uploading(_))
    }

    pub(crate) fn waiting(&self, now: Instant) -> bool {
        self.preparing() && now.saturating_duration_since(self.added) >= WAIT_BEFORE_SHIMMER
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum LoadAttachmentError {
    #[error("the image read task stopped")]
    Task(#[source] editor_core::runtime::JoinError),
    #[error(transparent)]
    Read(ReadImageError),
}

#[derive(Debug, thiserror::Error)]
enum ConvertAttachmentError {
    #[error("the image conversion task stopped")]
    Task(#[source] editor_core::runtime::JoinError),
    #[error(transparent)]
    Encode(super::encode::EncodeError),
    #[error("keep the image on this device")]
    Keep(#[source] KeepImageError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum LoadPreviewError {
    #[error("the task reading the kept image stopped")]
    Task(#[source] editor_core::runtime::JoinError),
    #[error("read the kept image")]
    Read(#[source] ReadKeptImageError),
    #[error("load the image from Forge")]
    Load(#[source] editor_core::client::CallError),
}

#[derive(Debug, thiserror::Error)]
enum QuickPreviewError {
    #[error("decode the quick preview pixels")]
    Decode(#[source] aqua::images::MediaError),
    #[error("insert the quick preview image")]
    Insert(#[source] aqua::images::ImageAssetError),
}

struct SourceImage {
    bytes: Vec<u8>,
    placeholder: Option<image::RgbaImage>,
    permit: tokio::sync::OwnedSemaphorePermit,
}

impl SourceImage {
    fn read(
        key: u64,
        source: &Source,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<Self, ReadImageError> {
        let bytes = source.read()?;
        let placeholder = match super::encode::placeholder(&bytes) {
            Ok(placeholder) => Some(placeholder),
            Err(error) => {
                tracing::debug!(
                    key,
                    error = %diagnostics::chain(&error),
                    "no quick preview for the attachment; it shows once converted"
                );
                None
            }
        };
        Ok(Self {
            bytes,
            placeholder,
            permit,
        })
    }
}

pub(crate) struct RestoredImage {
    pub(crate) webp: Vec<u8>,
    pub(crate) permit: tokio::sync::OwnedSemaphorePermit,
    upload: bool,
}

enum Completion {
    Read(u64, Result<SourceImage, LoadAttachmentError>),
    Converted(u64, Result<(BlobHash, Vec<u8>), ConvertAttachmentError>),
    Uploaded(u64, Result<(), editor_core::client::CallError>),
    Restored(u64, Result<RestoredImage, LoadPreviewError>),
}

#[derive(Debug)]
pub struct Attachments {
    pub items: Vec<Attachment>,
    erased: Vec<Attachment>,
    replaced: Vec<(char, char)>,
    pub(crate) shake: Option<(u64, Instant)>,
    pub(crate) notice: Option<editor_core::Problem>,
    client: ForgeClient,
    shelf: Shelf,
    conversions: Arc<tokio::sync::Semaphore>,
    previews: Arc<tokio::sync::Semaphore>,
    delivery: Delivery<Completion>,
}

impl Attachments {
    pub fn new(client: ForgeClient, shelf: Shelf) -> Self {
        Self {
            items: Vec::new(),
            erased: Vec::new(),
            replaced: Vec::new(),
            shake: None,
            notice: None,
            client,
            shelf,
            conversions: Arc::new(tokio::sync::Semaphore::new(2)),
            previews: Arc::new(tokio::sync::Semaphore::new(2)),
            delivery: Delivery::new(
                NonZeroUsize::new(32)
                    .expect("invariant: the attachment delivery capacity is non-zero"),
            ),
        }
    }
    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.delivery.wake_mailbox()
    }
    pub(crate) fn ready_hashes(&self) -> Option<Vec<BlobHash>> {
        self.items
            .iter()
            .map(|item| item.state.hash().cloned())
            .collect()
    }
    pub fn add(&mut self, source: Source, name: String) -> bool {
        if !self.has_room_for(1) {
            self.notice = Some(editor_core::Problem::new(format!(
                "A message can contain at most {MAX_MESSAGE_IMAGES} images."
            )));
            return false;
        }
        let source = Arc::new(source);
        let key = next_key();
        self.items.push(Attachment {
            key,
            name,
            state: State::Encoding,
            preview: None,
            pending_preview: None,
            preview_error: None,
            revealed: None,
            shown: false,
            added: Instant::now(),
            source: None,
            origin: Some(Arc::clone(&source)),
            task: None,
            in_text: false,
        });
        let sender = self.delivery.sender();
        let conversions = Arc::clone(&self.conversions);
        let task = runtime().spawn(async move {
            let permit = conversions
                .acquire_owned()
                .await
                .expect("invariant: the draft conversion pool stays open");
            let result = editor_core::runtime::spawn_blocking(move || {
                SourceImage::read(key, &source, permit)
            })
            .await
            .map_err(LoadAttachmentError::Task)
            .and_then(|result| result.map_err(LoadAttachmentError::Read));
            sender.offer(Completion::Read(key, result)).await;
        });
        if let Some(item) = self.items.last_mut() {
            item.task = Some(task.abort_handle());
        }
        true
    }
    pub(crate) fn has_room_for(&self, count: usize) -> bool {
        count <= MAX_MESSAGE_IMAGES.saturating_sub(self.items.len())
    }

    pub(crate) fn restore(&mut self, hash: BlobHash) -> Option<char> {
        if !self.has_room_for(1) {
            self.notice = Some(editor_core::Problem::new(format!(
                "This draft has more than {MAX_MESSAGE_IMAGES} images, the most a message can contain."
            )));
            return None;
        }
        let key = next_key();
        self.items.push(Attachment {
            key,
            name: "Image".into(),
            state: State::Ready(hash.clone()),
            preview: None,
            pending_preview: None,
            preview_error: None,
            revealed: None,
            shown: true,
            added: Instant::now(),
            source: None,
            origin: None,
            task: None,
            in_text: false,
        });
        self.load_preview(key, hash);
        Some(super::image_marks::mark(key))
    }
    fn load_preview(&mut self, key: u64, hash: BlobHash) {
        let client = self.client.clone();
        let sender = self.delivery.sender();
        let previews = Arc::clone(&self.previews);
        let images = self.shelf.clone();
        let task = runtime().spawn(async move {
            let permit = previews
                .acquire_owned()
                .await
                .expect("invariant: the draft preview pool stays open");
            let result = restored(client, images, hash, permit).await;
            sender.offer(Completion::Restored(key, result)).await;
        });
        let item = self
            .items
            .iter_mut()
            .find(|item| item.key == key)
            .expect("invariant: a restored image belongs to the current draft");
        if let Some(previous) = item.task.replace(task.abort_handle()) {
            previous.abort();
        }
    }
    pub(crate) fn retry_preview(&mut self, key: u64) {
        let Some(item) = self.items.iter_mut().find(|item| item.key == key) else {
            return;
        };
        let Some(hash) = item.state.hash().cloned() else {
            return;
        };
        item.preview_error = None;
        self.load_preview(key, hash);
    }
    pub(crate) fn remove(&mut self, key: u64) {
        self.items.retain(|item| item.key != key);
        self.erased.retain(|item| item.key != key);
    }
    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.erased.clear();
        self.replaced.clear();
    }

    pub(crate) fn follow_text(&mut self, marks: &std::collections::HashSet<char>) {
        let (kept, erased): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|item| !item.in_text || marks.contains(&item.mark()));
        let (returned, still_erased): (Vec<_>, Vec<_>) = std::mem::take(&mut self.erased)
            .into_iter()
            .partition(|item| marks.contains(&item.mark()));
        self.items = kept;
        self.erased = still_erased;
        for item in returned {
            if self.has_room_for(1) {
                self.items.push(item);
            } else {
                self.erased.push(item);
            }
        }
        self.erased.extend(erased);
        self.items.sort_by_key(|item| item.key);
        for item in &mut self.items {
            item.in_text = item.in_text || marks.contains(&item.mark());
        }
    }

    pub(crate) fn take_replaced(&mut self) -> Vec<(char, char)> {
        std::mem::take(&mut self.replaced)
    }

    pub(crate) fn marks(&self) -> Vec<char> {
        self.items.iter().map(Attachment::mark).collect()
    }

    pub(crate) fn mark_for(&self, hash: &BlobHash) -> Option<char> {
        self.items
            .iter()
            .find(|item| item.state.hash() == Some(hash))
            .map(Attachment::mark)
    }
    pub(crate) fn waiting_deadline(&self, now: Instant) -> Option<Instant> {
        self.items
            .iter()
            .filter(|item| item.preparing())
            .map(|item| item.added + WAIT_BEFORE_SHIMMER)
            .filter(|deadline| *deadline > now)
            .min()
    }
    pub(crate) fn uploading(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item.state, State::Encoding | State::Uploading(_)))
    }

    fn unfinished(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item.state, State::Encoding))
    }

    pub fn take_unfinished(&mut self) -> Vec<PendingUpload> {
        self.take_unfinished_in("")
    }

    pub(crate) fn take_unfinished_in(&mut self, text: &str) -> Vec<PendingUpload> {
        if !self.unfinished() {
            return Vec::new();
        }
        let ready: Vec<_> = self
            .items
            .iter()
            .filter(|item| item.state.hash().is_some())
            .map(Attachment::mark)
            .collect();
        let mut pending = super::image_marks::pending(text, &ready);
        self.items
            .iter_mut()
            .filter(|item| matches!(item.state, State::Encoding))
            .filter_map(|item| {
                item.origin.take().map(|origin| PendingUpload {
                    positions: std::mem::take(pending.entry(item.mark()).or_default()),
                    origin,
                    name: item.name.clone(),
                })
            })
            .collect()
    }

    pub(crate) fn add_failed(&mut self, name: String, reason: String) -> u64 {
        let key = next_key();
        tracing::warn!(key, %name, %reason, "an image pasted before leaving the draft can't be added");
        self.items.push(Attachment {
            key,
            name,
            state: State::Failed(reason),
            preview: None,
            pending_preview: None,
            preview_error: None,
            revealed: None,
            shown: true,
            added: Instant::now(),
            source: None,
            origin: None,
            task: None,
            in_text: false,
        });
        key
    }
    #[expect(
        clippy::too_many_lines,
        reason = "each attachment completion kind updates the same item list and notice in one drain pass"
    )]
    pub(crate) fn drain(&mut self, assets: &ImageAssets) -> bool {
        let mut changed = false;
        for completion in self.delivery.drain() {
            let key = match &completion {
                Completion::Read(key, _)
                | Completion::Converted(key, _)
                | Completion::Uploaded(key, _)
                | Completion::Restored(key, _) => *key,
            };
            if find_item(&mut self.items, &mut self.erased, key).is_none() {
                continue;
            }
            changed = true;
            match completion {
                Completion::Read(key, result) => match result {
                    Err(error) => {
                        if let Some(item) = find_item(&mut self.items, &mut self.erased, key) {
                            item.shown = true;
                            fail(item, &error);
                        }
                    }
                    Ok(SourceImage {
                        bytes,
                        placeholder,
                        permit,
                    }) => {
                        let mut hasher = std::hash::DefaultHasher::new();
                        bytes.hash(&mut hasher);
                        let source = (hasher.finish(), bytes.len());
                        let mark = super::image_marks::mark(key);
                        let superseded = self.items.extract_if(.., |item| {
                            item.key != key
                                && item.source == Some(source)
                                && matches!(item.state, State::Failed(_))
                        });
                        self.replaced
                            .extend(superseded.map(|item| (item.mark(), mark)));
                        if let Some(existing) = self
                            .items
                            .iter()
                            .find(|item| item.key != key && item.source == Some(source))
                            .map(|item| item.key)
                        {
                            self.remove(key);
                            self.replaced
                                .push((mark, super::image_marks::mark(existing)));
                            self.shake = Some((existing, Instant::now()));
                            continue;
                        }
                        let Some(item) = find_item(&mut self.items, &mut self.erased, key) else {
                            continue;
                        };
                        item.source = Some(source);
                        item.preview = placeholder.and_then(|image| {
                            let (width, height) = image.dimensions();
                            let inserted =
                                aqua::images::DecodedImage::from_rgba(width, height, image.into_raw())
                                    .map_err(QuickPreviewError::Decode)
                                    .and_then(|image| {
                                        assets.insert(image).map_err(QuickPreviewError::Insert)
                                    });
                            match inserted {
                                Ok(handle) => Some(handle),
                                Err(error) => {
                                    tracing::debug!(key, error = %diagnostics::chain(&error), "couldn't show the attachment's quick preview");
                                    None
                                }
                            }
                        });
                        item.shown = true;
                        let sender = self.delivery.sender();
                        let images = self.shelf.clone();
                        let task = runtime().spawn(async move {
                            let result = editor_core::runtime::spawn_blocking(move || {
                                let _permit = permit;
                                let webp = super::encode::to_webp(&bytes)
                                    .map_err(ConvertAttachmentError::Encode)?;
                                let hash = images
                                    .keep_image(&webp)
                                    .map_err(ConvertAttachmentError::Keep)?;
                                Ok((hash, webp))
                            })
                            .await
                            .map_err(ConvertAttachmentError::Task)
                            .and_then(std::convert::identity);
                            sender.offer(Completion::Converted(key, result)).await;
                        });
                        item.task = Some(task.abort_handle());
                    }
                },
                Completion::Converted(key, result) => {
                    if let Some(item) = find_item(&mut self.items, &mut self.erased, key) {
                        match result {
                            Ok((hash, webp)) => {
                                match assets.decode_preview(webp.clone()) {
                                    Ok(preview) => item.pending_preview = Some(preview),
                                    Err(error) => {
                                        item.preview_error = Some(diagnostics::chain(&error));
                                    }
                                }
                                item.origin = None;
                                item.state = State::Uploading(hash);
                                item.task =
                                    Some(upload(&self.client, self.delivery.sender(), key, webp));
                            }
                            Err(error) => {
                                fail(item, &error);
                            }
                        }
                    }
                }
                Completion::Uploaded(key, result) => {
                    if let Err(error) = result {
                        tracing::info!(
                            key,
                            error = %diagnostics::chain(&error),
                            "couldn't send an image ahead of its message; it goes with the message"
                        );
                    }
                    if let Some(item) = find_item(&mut self.items, &mut self.erased, key)
                        && let State::Uploading(hash) = &item.state
                    {
                        item.state = State::Ready(hash.clone());
                    }
                }
                Completion::Restored(key, result) => {
                    if let Some(item) = find_item(&mut self.items, &mut self.erased, key) {
                        match result {
                            Ok(RestoredImage {
                                webp,
                                permit,
                                upload: ahead,
                            }) => {
                                if ahead && let State::Ready(hash) = &item.state {
                                    item.state = State::Uploading(hash.clone());
                                    item.task = Some(upload(
                                        &self.client,
                                        self.delivery.sender(),
                                        key,
                                        webp.clone(),
                                    ));
                                }
                                match assets.decode_preview_with_guard(webp, permit) {
                                    Ok(preview) => item.pending_preview = Some(preview),
                                    Err(error) => {
                                        item.preview_error = Some(diagnostics::chain(&error));
                                    }
                                }
                            }
                            Err(error) => item.preview_error = Some(diagnostics::chain(&error)),
                        }
                    }
                }
            }
        }
        for item in self.items.iter_mut().chain(&mut self.erased) {
            if let Some(preview) = &item.pending_preview {
                match preview.status() {
                    ImageStatus::Ready { .. } => {
                        item.preview = item.pending_preview.take();
                        changed = true;
                    }
                    ImageStatus::Failed(error) => {
                        abandon_preview(item, error.to_string());
                        changed = true;
                    }
                    ImageStatus::Cancelled => {
                        abandon_preview(item, "The preview was cancelled.".to_owned());
                        changed = true;
                    }
                    ImageStatus::Pending => {}
                }
            }
            if item.state.hash().is_some()
                && item.revealed.is_none()
                && item.pending_preview.is_none()
                && (item.preview.is_some() || item.preview_error.is_some())
            {
                item.revealed = Some(Instant::now());
                changed = true;
            }
        }
        changed
    }
}

pub(crate) async fn restored(
    client: ForgeClient,
    shelf: Shelf,
    hash: BlobHash,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<RestoredImage, LoadPreviewError> {
    let wanted = hash.clone();
    let kept = editor_core::runtime::spawn_blocking(move || shelf.image(&wanted))
        .await
        .map_err(LoadPreviewError::Task)?
        .map_err(LoadPreviewError::Read)?;
    let upload = kept.is_some();
    let webp = match kept {
        Some(webp) => webp,
        None => client
            .blob(&hash, artisan_api::ImageSize::Original)
            .await
            .map_err(LoadPreviewError::Load)?,
    };
    Ok(RestoredImage {
        webp,
        permit,
        upload,
    })
}

fn upload(
    client: &ForgeClient,
    sender: editor_core::delivery::DeliverySender<Completion>,
    key: u64,
    webp: Vec<u8>,
) -> editor_core::runtime::AbortHandle {
    let client = client.clone();
    runtime()
        .spawn(async move {
            let result = client.put_blob(webp).await.map(drop);
            sender.offer(Completion::Uploaded(key, result)).await;
        })
        .abort_handle()
}

fn find_item<'a>(
    items: &'a mut [Attachment],
    erased: &'a mut [Attachment],
    key: u64,
) -> Option<&'a mut Attachment> {
    items.iter_mut().chain(erased).find(|item| item.key == key)
}

fn abandon_preview(item: &mut Attachment, reason: String) {
    item.preview_error = Some(reason);
    item.pending_preview = None;
}

fn fail(item: &mut Attachment, error: &dyn std::error::Error) {
    settle_failed(item, diagnostics::chain(error));
}

fn settle_failed(item: &mut Attachment, reason: String) {
    tracing::warn!(key = item.key, name = %item.name, %reason, "pasted image failed");
    item.state = State::Failed(reason);
}

#[cfg(test)]
#[path = "../../tests/composer/attachment.rs"]
mod tests;
