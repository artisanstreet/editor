pub(super) mod frames;

use std::ops::Range;
use std::rc::Rc;

use artisan_api::{ContentRange, ContentRef, SourceIndexFormat, SourceIndexRange};

use frames::{Arrival, Fragment, FrameRequest, FrameUpdate, Frames, Route, Task, frame_around};

pub(super) const RANGE_BYTES: u32 = 65_536;
pub const PAGE_LEAVES: usize = artisan_api::SOURCE_INDEX_PAGE_LEAVES as usize;
fn validate_page(
    reference: &ContentRef,
    format: SourceIndexFormat,
    offset: Option<u64>,
    page: &SourceIndexRange,
) -> Result<(), String> {
    if page.index.source != *reference
        || page.index.format != format
        || page.index.version != artisan_api::SOURCE_INDEX_VERSION
        || !page.index.metadata.id.is_valid()
        || page.start > page.end
        || page.end > page.index.leaves
        || page.end - page.start != page.leaves.len() as u64
        || page.leaves.len() > artisan_api::SOURCE_INDEX_PAGE_LEAVES as usize
        || offset.is_some_and(|offset| page.start != offset.min(page.index.leaves))
        || offset.is_none() && page.end != page.index.leaves
        || usize::try_from(page.index.leaves).is_err()
    {
        return Err("Markdown descriptor page does not match its immutable source".to_owned());
    }
    for (position, leaf) in page.leaves.iter().enumerate() {
        let source_fits = (leaf.source_start..=reference.bytes).contains(&leaf.source_end);
        let metadata_fits = leaf.metadata_start < leaf.metadata_end
            && leaf.metadata_end <= page.index.metadata.bytes;
        if leaf.ordinal != page.start + position as u64 || !source_fits || !metadata_fits {
            return Err("Markdown descriptor does not match its source or metadata".to_owned());
        }
    }
    Ok(())
}

fn platform_offset(offset: u64) -> Result<usize, String> {
    usize::try_from(offset)
        .map_err(|error| format!("Markdown source offset {offset} exceeds this platform: {error}"))
}

#[derive(Debug)]
pub struct RangeCollector {
    reference: ContentRef,
    range: Range<usize>,
    cursor: usize,
    text: String,
}

impl RangeCollector {
    pub(crate) fn new(reference: ContentRef, range: Range<usize>) -> Result<Self, String> {
        if range.start > range.end
            || u64::try_from(range.end).map_or(true, |end| end > reference.bytes)
        {
            return Err("Markdown source range is outside its immutable source".to_owned());
        }
        let cursor = range.start;
        let text = String::with_capacity(range.len().min(RANGE_BYTES as usize));
        Ok(Self {
            reference,
            range,
            cursor,
            text,
        })
    }

    pub(crate) fn next_request(&self) -> Option<(u64, u32)> {
        (self.cursor < self.range.end).then(|| {
            let remaining = self.range.end - self.cursor;
            (
                self.cursor as u64,
                RANGE_BYTES.min(u32::try_from(remaining.max(4)).unwrap_or(u32::MAX)),
            )
        })
    }

    pub(crate) fn push(&mut self, page: &ContentRange) -> Result<(), String> {
        let cursor = self.cursor as u64;
        if page.id != self.reference.id
            || page.total != self.reference.bytes
            || page.start > cursor
            || page.end <= cursor
            || page.end > self.reference.bytes
            || page.end - page.start != page.text.len() as u64
            || page.text.len() > RANGE_BYTES as usize + 3
        {
            return Err("Markdown source response does not match its immutable range".to_owned());
        }
        let start = platform_offset(cursor - page.start)?;
        let end = platform_offset(page.end.min(self.range.end as u64) - page.start)?;
        let fragment = page
            .text
            .get(start..end)
            .ok_or("Markdown source response splits a UTF-8 boundary")?;
        self.text.try_reserve(fragment.len()).map_err(|error| {
            format!(
                "Could not grow Markdown source range {:?} at byte {cursor}: {error}",
                self.range
            )
        })?;
        self.text.push_str(fragment);
        self.cursor = platform_offset(page.end.min(self.range.end as u64))?;
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Result<String, String> {
        if self.cursor != self.range.end {
            return Err("Markdown source range is incomplete".to_owned());
        }
        Ok(std::mem::take(&mut self.text))
    }
}

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::sync::Arc;

use artisan_api::{SourceIndexHeader, SourceLeafDescriptor};

use super::source_index::{normalize_leaf, normalize_message_leaf};
use super::{IndexedLeafContent, MarkdownEngine};
use editor_core::{delivery::Delivery, host::ScopedSourceProvider, runtime};

pub(super) const DELIVERIES: NonZeroUsize =
    NonZeroUsize::new(64).expect("invariant: a delivery has room for messages");

#[derive(Clone)]
pub struct StoredSource {
    pub(super) provider: ScopedSourceProvider,
    header: Arc<SourceIndexHeader>,
    revision: u64,
    pub(super) owner: String,
}

impl std::fmt::Debug for StoredSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredSource").finish_non_exhaustive()
    }
}

impl StoredSource {
    pub fn source_ref(&self) -> &ContentRef {
        &self.header.source
    }
    pub fn format(&self) -> SourceIndexFormat {
        self.header.format
    }
    pub fn block_count(&self) -> usize {
        usize::try_from(self.header.leaves).unwrap_or(usize::MAX)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PagePreparation {
    Pending,
    Ready(SourceLeafDescriptor),
    Failed { offset: u64, cause: String },
}

fn page_start(ordinal: usize) -> u64 {
    (ordinal - ordinal % PAGE_LEAVES) as u64
}

#[derive(Debug, Clone)]
pub enum StoredPreparation {
    Pending,
    Ready(StoredSource),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum LeafPreparation {
    Pending,
    Ready(Rc<StoredLeaf>),
    Failed(String),
}

pub struct StoredLeaf {
    pub(crate) descriptor: SourceLeafDescriptor,
    source: Arc<str>,
    pub(crate) context: artisan_markdown_index::LeafContext,
    pub(crate) table_continues: bool,
    pub(crate) content: IndexedLeafContent,
    mentions: LeafMentions,
    proof: LeafProof,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeafKind {
    Plain,
    Message { images: usize },
}

enum LeafMentions {
    Plain,
    Message(Box<MessageMentions>),
}

struct MessageMentions {
    resolved_with: std::cell::RefCell<Arc<artisan_mentions::MessageVocabulary>>,
    record: Arc<artisan_markdown_index::LeafRecord>,
    start: usize,
    images: usize,
    applied: Vec<artisan_mentions::MessageMention>,
}

enum Revision {
    Kept,
    Remark(PreparationInput),
}

impl MessageMentions {
    fn current(&self, vocabulary: &Arc<artisan_mentions::MessageVocabulary>) -> bool {
        Arc::ptr_eq(&self.resolved_with.borrow(), vocabulary)
    }

    fn revision(
        &self,
        key: &str,
        source: &Arc<str>,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
    ) -> Revision {
        if self.current(vocabulary) {
            return Revision::Kept;
        }
        match super::mentions::leaf_mentions(
            &self.record.view(),
            self.start,
            source,
            vocabulary,
            self.images,
        ) {
            Ok(resolved) if resolved == self.applied => {
                self.resolved_with.replace(Arc::clone(vocabulary));
                Revision::Kept
            }
            Ok(_) => Revision::Remark(PreparationInput::Retained {
                record: Arc::clone(&self.record),
                source: Arc::clone(source),
            }),
            Err(error) => {
                tracing::warn!(leaf = key, %error, "resolve stored message mentions; keeping the shown marks");
                Revision::Kept
            }
        }
    }
}

impl StoredLeaf {
    fn revision(
        &self,
        key: &str,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
    ) -> Revision {
        match &self.mentions {
            LeafMentions::Plain => Revision::Kept,
            LeafMentions::Message(mentions) => mentions.revision(key, &self.source, vocabulary),
        }
    }
}

enum PreparationInput {
    Fetched {
        metadata: Fragment,
        source: Fragment,
    },
    Retained {
        record: Arc<artisan_markdown_index::LeafRecord>,
        source: Arc<str>,
    },
}

struct PreparedParts {
    context: artisan_markdown_index::LeafContext,
    table_continues: bool,
    content: IndexedLeafContent,
    mentions: LeafMentions,
    source: Arc<str>,
}

#[derive(Debug, thiserror::Error)]
pub enum PrepareLeafError {
    #[error("Markdown metadata of leaf {leaf} is not a leaf record")]
    Metadata {
        leaf: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("Markdown leaf {leaf} has offset {offset}, beyond this platform")]
    Offset {
        leaf: String,
        offset: u64,
        #[source]
        source: std::num::TryFromIntError,
    },
    #[error("Markdown metadata of leaf {leaf} does not match its descriptor")]
    Descriptor { leaf: String },
    #[error("Couldn't prepare Markdown leaf {leaf}")]
    Normalize {
        leaf: String,
        #[source]
        source: super::MarkdownIndexError,
    },
    #[error("Markdown preparation worker stopped before it finished leaf {leaf}")]
    WorkerStopped {
        leaf: String,
        #[source]
        source: tokio::sync::oneshot::error::RecvError,
    },
}

impl StoredLeaf {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub const fn context(&self) -> &artisan_markdown_index::LeafContext {
        &self.context
    }

    pub const fn content(&self) -> &IndexedLeafContent {
        &self.content
    }
}

impl std::fmt::Debug for StoredLeaf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredLeaf").finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct LeafProof {
    provider: ScopedSourceProvider,
    owner: String,
    key: String,
    reference: ContentRef,
    descriptor: SourceLeafDescriptor,
    generation: u64,
}

impl std::fmt::Debug for LeafProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeafProof").finish_non_exhaustive()
    }
}

impl LeafProof {
    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }
}

impl StoredLeaf {
    pub fn proof(&self) -> &LeafProof {
        &self.proof
    }
}

enum IndexPhase {
    Loading { _task: Task },
    Ready(StoredSource),
    Failed(String),
}

enum FetchState {
    Loading { _task: Task },
    Failed(String),
}

struct PageFetch {
    start: u64,
    state: FetchState,
}

struct IndexEntry {
    owner: String,
    provider: ScopedSourceProvider,
    reference: ContentRef,
    format: SourceIndexFormat,
    revision: u64,
    phase: IndexPhase,
    pages: BTreeMap<u64, SourceIndexRange>,
    fetches: Vec<PageFetch>,
    frames: Frames,
}

impl IndexEntry {
    fn page_of(&self, ordinal: u64) -> Option<&SourceIndexRange> {
        self.pages
            .values()
            .find(|page| (page.start..page.end).contains(&ordinal))
    }

    fn descriptor(&self, ordinal: u64) -> Option<&SourceLeafDescriptor> {
        let page = self.page_of(ordinal)?;
        page.leaves.get(usize::try_from(ordinal - page.start).ok()?)
    }
}

enum LeafPhase {
    Fetching,
    Working { _task: Task },
    Ready(Rc<StoredLeaf>),
    Remarking { shown: Rc<StoredLeaf>, _task: Task },
    Failed(String),
}

impl LeafPhase {
    const fn shown(&self) -> Option<&Rc<StoredLeaf>> {
        match self {
            Self::Ready(leaf) | Self::Remarking { shown: leaf, .. } => Some(leaf),
            Self::Fetching | Self::Working { .. } | Self::Failed(_) => None,
        }
    }
}

struct LeafEntry {
    kind: LeafKind,
    source: StoredSource,
    descriptor: SourceLeafDescriptor,
    generation: u64,
    phase: LeafPhase,
}

enum Completion {
    Index {
        owner: String,
        revision: u64,
        offset: Option<u64>,
        result: Result<SourceIndexRange, String>,
    },
    Range(Arrival),
    Prepared {
        key: String,
        generation: u64,
        vocabulary: Option<Arc<artisan_mentions::MessageVocabulary>>,
        result: Result<Box<PreparedParts>, Box<FailedPreparation>>,
    },
}

impl From<Arrival> for Completion {
    fn from(arrival: Arrival) -> Self {
        Self::Range(arrival)
    }
}

struct FailedPreparation {
    error: PrepareLeafError,
    retry: Option<PreparationInput>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredUpdate {
    Index { owner: String, revision: u64 },
    Leaf { key: String, ordinal: usize },
    Remarked { key: String, ordinal: usize },
}

pub struct StoredOwner {
    indices: Vec<IndexEntry>,
    leaves: HashMap<String, LeafEntry>,
    generation: u64,
    engine: MarkdownEngine,
    delivery: Delivery<Completion>,
    vocabulary: Arc<artisan_mentions::MessageVocabulary>,
}

impl std::fmt::Debug for StoredOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredOwner").finish_non_exhaustive()
    }
}

impl Default for StoredOwner {
    fn default() -> Self {
        Self {
            indices: Vec::new(),
            leaves: HashMap::new(),
            generation: 0,
            engine: MarkdownEngine::default(),
            delivery: Delivery::new(DELIVERIES),
            vocabulary: Arc::default(),
        }
    }
}

fn leaf_ordinal(key: &str, ordinal: u64) -> usize {
    usize::try_from(ordinal)
        .unwrap_or_else(|_| panic!("invariant: leaf {key} has an ordinal that fits its index"))
}

fn leaf_offset(leaf: &str, offset: u64) -> Result<usize, PrepareLeafError> {
    usize::try_from(offset).map_err(|source| PrepareLeafError::Offset {
        leaf: leaf.to_owned(),
        offset,
        source,
    })
}

struct LeafJob<'a> {
    key: &'a str,
    descriptor: &'a SourceLeafDescriptor,
    message: Option<(&'a Arc<artisan_mentions::MessageVocabulary>, usize)>,
}

fn prepare_parts(
    job: &LeafJob<'_>,
    input: &PreparationInput,
) -> Result<Box<PreparedParts>, PrepareLeafError> {
    let leaf = || job.key.to_owned();
    let (record, source) = match input {
        PreparationInput::Fetched { metadata, source } => (
            Arc::new(
                serde_json::from_str::<artisan_markdown_index::LeafRecord>(metadata.text())
                    .map_err(|source| PrepareLeafError::Metadata {
                        leaf: leaf(),
                        source,
                    })?,
            ),
            Arc::from(source.text()),
        ),
        PreparationInput::Retained { record, source } => (Arc::clone(record), Arc::clone(source)),
    };
    let start = leaf_offset(job.key, job.descriptor.source_start)?;
    let end = leaf_offset(job.key, job.descriptor.source_end)?;
    if record.leaf.source_range() != (start..end) {
        return Err(PrepareLeafError::Descriptor { leaf: leaf() });
    }
    let normalized = |source: super::MarkdownIndexError| PrepareLeafError::Normalize {
        leaf: leaf(),
        source,
    };
    let (content, resolved) = match job.message {
        Some((vocabulary, images)) => {
            let message =
                normalize_message_leaf(&record.view(), start, &source, vocabulary, images)
                    .map_err(normalized)?;
            (
                message.content,
                Some((Arc::clone(vocabulary), images, message.mentions)),
            )
        }
        None => (
            normalize_leaf(&record.view(), start, &source).map_err(normalized)?,
            None,
        ),
    };
    Ok(Box::new(PreparedParts {
        context: record.context.clone(),
        table_continues: record.table_continues,
        content,
        mentions: match resolved {
            Some((vocabulary, images, applied)) => {
                LeafMentions::Message(Box::new(MessageMentions {
                    resolved_with: std::cell::RefCell::new(vocabulary),
                    record,
                    start,
                    images,
                    applied,
                }))
            }
            None => LeafMentions::Plain,
        },
        source,
    }))
}

impl StoredOwner {
    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.delivery.wake_mailbox()
    }
    pub(super) const fn engine(&self) -> &MarkdownEngine {
        &self.engine
    }
    fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
    fn same_provider(a: &ScopedSourceProvider, b: &ScopedSourceProvider) -> bool {
        a.is_available() && b.is_available() && a.host() == b.host() && a.instance() == b.instance()
    }
    pub fn clear(&mut self) {
        self.indices.clear();
        self.leaves.clear();
        self.generation = self.generation.wrapping_add(1);
    }
    pub fn release(&mut self, owner: &str) {
        self.indices.retain(|entry| entry.owner != owner);
        self.leaves.retain(|_, entry| entry.source.owner != owner);
    }
    fn forget_disconnected(&mut self) {
        self.indices.retain(|entry| entry.provider.is_available());
        self.leaves
            .retain(|_, entry| entry.source.provider.is_available());
    }
    pub fn ensure(
        &mut self,
        owner: &str,
        provider: ScopedSourceProvider,
        reference: ContentRef,
        format: SourceIndexFormat,
    ) -> StoredPreparation {
        self.forget_disconnected();
        if !provider.is_available() {
            return StoredPreparation::Failed("Host disconnected".to_owned());
        }
        if let Some(index) = self.indices.iter().position(|entry| entry.owner == owner) {
            let same = {
                let entry = &self.indices[index];
                Self::same_provider(&entry.provider, &provider)
                    && entry.reference == reference
                    && entry.format == format
            };
            if same {
                return self.current(owner);
            }
            self.release(owner);
        }
        let revision = self.next_generation();
        let Some(future) = provider.index_range(
            reference.clone(),
            format,
            None,
            artisan_api::SOURCE_INDEX_PAGE_LEAVES,
        ) else {
            return StoredPreparation::Failed("Host disconnected".to_owned());
        };
        let phase = IndexPhase::Loading {
            _task: self.spawn_index(owner, revision, None, future),
        };
        self.indices.push(IndexEntry {
            owner: owner.to_owned(),
            provider,
            reference,
            format,
            revision,
            phase,
            pages: BTreeMap::new(),
            fetches: Vec::new(),
            frames: Frames::default(),
        });
        self.current(owner)
    }
    fn spawn_index(
        &self,
        owner: &str,
        revision: u64,
        offset: Option<u64>,
        future: runtime::BoxFuture<
            'static,
            Result<SourceIndexRange, editor_core::client::RangeError>,
        >,
    ) -> Task {
        let owner = owner.to_owned();
        let sender = self.delivery.sender();
        Task::spawn(async move {
            let result = future.await.map_err(|error| error.to_string());
            sender
                .offer(Completion::Index {
                    owner,
                    revision,
                    offset,
                    result,
                })
                .await;
        })
    }
    pub fn current(&self, owner: &str) -> StoredPreparation {
        let Some(entry) = self
            .indices
            .iter()
            .find(|entry| entry.owner == owner && entry.provider.is_available())
        else {
            return StoredPreparation::Pending;
        };
        match &entry.phase {
            IndexPhase::Loading { .. } => StoredPreparation::Pending,
            IndexPhase::Ready(source) => StoredPreparation::Ready(source.clone()),
            IndexPhase::Failed(error) => StoredPreparation::Failed(error.clone()),
        }
    }
    fn index_of(&self, source: &StoredSource) -> Option<usize> {
        self.indices.iter().position(|entry| {
            entry.owner == source.owner
                && entry.provider.is_available()
                && Self::same_provider(&entry.provider, &source.provider)
                && matches!(&entry.phase, IndexPhase::Ready(current)
                    if current.revision == source.revision && current.header == source.header)
        })
    }
    pub fn descriptor(
        &self,
        source: &StoredSource,
        ordinal: usize,
    ) -> Option<&SourceLeafDescriptor> {
        self.indices[self.index_of(source)?].descriptor(u64::try_from(ordinal).ok()?)
    }
    pub fn page(&mut self, source: &StoredSource, ordinal: usize) -> PagePreparation {
        let Some(index) = self
            .index_of(source)
            .filter(|_| ordinal < source.block_count())
        else {
            return PagePreparation::Pending;
        };
        if let Some(descriptor) = self.indices[index].descriptor(ordinal as u64) {
            return PagePreparation::Ready(descriptor.clone());
        }
        let start = page_start(ordinal);
        match self.indices[index]
            .fetches
            .iter()
            .find(|fetch| fetch.start == start)
            .map(|fetch| &fetch.state)
        {
            Some(FetchState::Loading { .. }) => PagePreparation::Pending,
            Some(FetchState::Failed(cause)) => PagePreparation::Failed {
                offset: start,
                cause: cause.clone(),
            },
            None => self.start_page(index, start),
        }
    }
    pub fn retry_page(&mut self, owner: &str, offset: u64) -> bool {
        let Some(index) = self.indices.iter().position(|entry| {
            entry.owner == owner
                && entry.provider.is_available()
                && matches!(entry.phase, IndexPhase::Ready(_))
        }) else {
            return false;
        };
        let fetches = &mut self.indices[index].fetches;
        let Some(failed) = fetches.iter().position(|fetch| {
            fetch.start == offset && matches!(fetch.state, FetchState::Failed(_))
        }) else {
            return false;
        };
        fetches.remove(failed);
        self.start_page(index, offset);
        true
    }
    fn start_page(&mut self, index: usize, start: u64) -> PagePreparation {
        let entry = &self.indices[index];
        let state = match entry.provider.index_range(
            entry.reference.clone(),
            entry.format,
            Some(start),
            artisan_api::SOURCE_INDEX_PAGE_LEAVES,
        ) {
            Some(future) => FetchState::Loading {
                _task: self.spawn_index(&entry.owner, entry.revision, Some(start), future),
            },
            None => FetchState::Failed("Host disconnected".to_owned()),
        };
        let preparation = match &state {
            FetchState::Loading { .. } => PagePreparation::Pending,
            FetchState::Failed(cause) => PagePreparation::Failed {
                offset: start,
                cause: cause.clone(),
            },
        };
        self.indices[index].fetches.push(PageFetch { start, state });
        preparation
    }
    pub fn source_is_current(&self, source: &StoredSource) -> bool {
        self.index_of(source).is_some()
    }
    pub fn leaf_is_current(&self, proof: &LeafProof) -> bool {
        proof.provider.is_available()
            && self.indices.iter().any(|entry| {
                entry.owner == proof.owner
                    && Self::same_provider(&entry.provider, &proof.provider)
                    && entry.reference == proof.reference
                    && entry.format == SourceIndexFormat::Markdown
                    && matches!(entry.phase, IndexPhase::Ready(_))
            })
            && self.leaves.get(&proof.key).is_some_and(|entry| {
                entry.generation == proof.generation
                    && entry.source.owner == proof.owner
                    && entry.descriptor == proof.descriptor
                    && entry.phase.shown().is_some()
            })
    }
    pub fn leaf(&mut self, key: &str, source: &StoredSource, ordinal: usize) -> LeafPreparation {
        self.prepare_leaf(key, source, ordinal, LeafKind::Plain)
    }

    pub fn message_leaf(
        &mut self,
        key: &str,
        source: &StoredSource,
        ordinal: usize,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
        images: usize,
    ) -> LeafPreparation {
        self.revise_mentions(vocabulary);
        self.prepare_leaf(key, source, ordinal, LeafKind::Message { images })
    }

    pub fn revise_mentions(&mut self, vocabulary: &Arc<artisan_mentions::MessageVocabulary>) {
        if Arc::ptr_eq(&self.vocabulary, vocabulary) {
            return;
        }
        self.vocabulary = Arc::clone(vocabulary);
        let remarks: Vec<_> = self
            .leaves
            .iter()
            .filter_map(|(key, entry)| {
                let LeafPhase::Ready(shown) = &entry.phase else {
                    return None;
                };
                match shown.revision(key, vocabulary) {
                    Revision::Kept => None,
                    Revision::Remark(input) => Some((key.clone(), input)),
                }
            })
            .collect();
        for (key, input) in remarks {
            self.work(&key, input);
        }
    }

    pub fn retire_outside(&mut self, owner: &str, window: &Range<usize>) {
        self.leaves.retain(|key, entry| {
            entry.source.owner != owner
                || window.contains(&leaf_ordinal(key, entry.descriptor.ordinal))
                || entry
                    .phase
                    .shown()
                    .is_some_and(|leaf| Rc::strong_count(leaf) > 1)
        });
        let kept: Vec<u64> = self
            .leaves
            .values()
            .filter(|entry| entry.source.owner == owner)
            .map(|entry| entry.descriptor.ordinal)
            .collect();
        let window = window.start as u64..window.end as u64;
        let wanted = |leaves: &Range<u64>| {
            (leaves.start < window.end && window.start < leaves.end)
                || kept.iter().any(|leaf| leaves.contains(leaf))
        };
        for entry in self.indices.iter_mut().filter(|entry| entry.owner == owner) {
            entry
                .pages
                .retain(|_, page| wanted(&(page.start..page.end)));
            entry
                .fetches
                .retain(|fetch| wanted(&(fetch.start..fetch.start + PAGE_LEAVES as u64)));
            entry.frames.retain(wanted);
        }
    }

    fn prepare_leaf(
        &mut self,
        key: &str,
        source: &StoredSource,
        ordinal: usize,
        kind: LeafKind,
    ) -> LeafPreparation {
        if source.format() != SourceIndexFormat::Markdown {
            return LeafPreparation::Failed(
                "Literal sources require the literal projection renderer".to_owned(),
            );
        }
        let Some(descriptor) = self.descriptor(source, ordinal).cloned() else {
            return LeafPreparation::Pending;
        };
        let current = self.leaves.get(key).is_some_and(|entry| {
            entry.source.owner == source.owner
                && entry.kind == kind
                && Self::same_provider(&entry.source.provider, &source.provider)
                && entry.source.header.source == source.header.source
                && entry.descriptor == descriptor
        });
        if !current {
            let generation = self.next_generation();
            self.leaves.insert(
                key.to_owned(),
                LeafEntry {
                    kind,
                    source: source.clone(),
                    descriptor: descriptor.clone(),
                    generation,
                    phase: LeafPhase::Fetching,
                },
            );
            self.fetch(key, source, &descriptor);
        }
        let entry = self
            .leaves
            .get_mut(key)
            .unwrap_or_else(|| panic!("invariant: a prepared leaf {key} has an entry"));
        match &entry.phase {
            LeafPhase::Ready(leaf) | LeafPhase::Remarking { shown: leaf, .. } => {
                LeafPreparation::Ready(Rc::clone(leaf))
            }
            LeafPhase::Failed(error) => LeafPreparation::Failed(error.clone()),
            LeafPhase::Fetching | LeafPhase::Working { .. } => LeafPreparation::Pending,
        }
    }

    fn fetch(&mut self, key: &str, source: &StoredSource, wanted: &SourceLeafDescriptor) {
        let index = self
            .index_of(source)
            .unwrap_or_else(|| panic!("invariant: leaf {key} belongs to a current source"));
        let entry = &mut self.indices[index];
        if !entry.frames.covers(wanted.ordinal) {
            let descriptors = frame_around(wanted, u64::from(RANGE_BYTES), true, |ordinal| {
                (!entry.frames.covers(ordinal))
                    .then(|| entry.descriptor(ordinal).cloned())
                    .flatten()
            });
            let requested = entry.frames.request(
                &FrameRequest {
                    descriptors: &descriptors,
                    metadata: Some(&source.header.metadata),
                    source: &source.header.source,
                },
                &Route {
                    provider: &entry.provider,
                    owner: &entry.owner,
                    revision: entry.revision,
                    sender: self.delivery.sender(),
                },
            );
            if let Err(cause) = requested {
                self.fail(key, cause);
                return;
            }
        }
        self.begin(key);
    }

    fn begin(&mut self, key: &str) {
        let Some(entry) = self
            .leaves
            .get(key)
            .filter(|entry| matches!(entry.phase, LeafPhase::Fetching))
        else {
            return;
        };
        let input = self.index_of(&entry.source).and_then(|index| {
            let frames = &self.indices[index].frames;
            Some(PreparationInput::Fetched {
                metadata: frames.metadata(&entry.descriptor)?,
                source: frames.source(&entry.descriptor)?,
            })
        });
        if let Some(input) = input {
            self.work(key, input);
        }
    }

    fn fail(&mut self, key: &str, cause: String) {
        if let Some(entry) = self.leaves.get_mut(key) {
            entry.phase = LeafPhase::Failed(cause);
        }
    }

    fn work(&mut self, key: &str, input: PreparationInput) {
        let entry = self
            .leaves
            .get_mut(key)
            .unwrap_or_else(|| panic!("invariant: leaf {key} is prepared while it has an entry"));
        let shown = entry.phase.shown().cloned();
        let descriptor = entry.descriptor.clone();
        let message = match entry.kind {
            LeafKind::Plain => None,
            LeafKind::Message { images } => Some((Arc::clone(&self.vocabulary), images)),
        };
        let vocabulary = message
            .as_ref()
            .map(|(vocabulary, _)| Arc::clone(vocabulary));
        let (reply, receiver) = tokio::sync::oneshot::channel();
        let job_key = key.to_owned();
        let started = self.engine.run(move || {
            if !reply.is_closed() {
                let job = LeafJob {
                    key: &job_key,
                    descriptor: &descriptor,
                    message: message
                        .as_ref()
                        .map(|(vocabulary, images)| (vocabulary, *images)),
                };
                let result = prepare_parts(&job, &input).map_err(|error| {
                    Box::new(FailedPreparation {
                        error,
                        retry: Some(input),
                    })
                });
                if reply.send(result).is_err() {
                    tracing::debug!(leaf = job_key, "the prepared leaf is no longer wanted");
                }
            }
            std::future::ready(())
        });
        if let Err(error) = started {
            let cause = diagnostics::chain(&error);
            match shown {
                Some(shown) => {
                    tracing::warn!(
                        leaf = key,
                        error = %cause,
                        "mark a stored message leaf again; keeping the shown leaf"
                    );
                    entry.phase = LeafPhase::Ready(shown);
                }
                None => entry.phase = LeafPhase::Failed(cause),
            }
            return;
        }
        let generation = entry.generation;
        let key = key.to_owned();
        let sender = self.delivery.sender();
        let task = Task::spawn(async move {
            let result = receiver.await.unwrap_or_else(|source| {
                Err(Box::new(FailedPreparation {
                    error: PrepareLeafError::WorkerStopped {
                        leaf: key.clone(),
                        source,
                    },
                    retry: None,
                }))
            });
            sender
                .offer(Completion::Prepared {
                    key,
                    generation,
                    vocabulary,
                    result,
                })
                .await;
        });
        entry.phase = match shown {
            Some(shown) => LeafPhase::Remarking { shown, _task: task },
            None => LeafPhase::Working { _task: task },
        };
    }

    fn publish(
        &mut self,
        key: String,
        generation: u64,
        attempted: Option<&Arc<artisan_mentions::MessageVocabulary>>,
        result: Result<Box<PreparedParts>, Box<FailedPreparation>>,
    ) -> Option<StoredUpdate> {
        let entry = self
            .leaves
            .get_mut(&key)
            .filter(|entry| entry.generation == generation)?;
        let ordinal = leaf_ordinal(&key, entry.descriptor.ordinal);
        let shown = match &entry.phase {
            LeafPhase::Remarking { shown, .. } => Some(Rc::clone(shown)),
            LeafPhase::Working { .. } => None,
            LeafPhase::Fetching | LeafPhase::Ready(_) | LeafPhase::Failed(_) => {
                unreachable!(
                    "invariant: leaf {key} publishes only the preparation it is waiting for"
                )
            }
        };
        let obsolete = attempted.is_some_and(|used| !Arc::ptr_eq(used, &self.vocabulary));
        let parts = match result {
            Ok(parts) => parts,
            Err(failed) => {
                let FailedPreparation { error, retry } = *failed;
                if let Some(input) = retry.filter(|_| obsolete) {
                    self.prepare_again(&key, shown.as_ref(), input);
                    return None;
                }
                let described = diagnostics::chain(&error);
                tracing::warn!(
                    leaf = key,
                    error = described,
                    "prepare a stored Markdown leaf"
                );
                if let Some(shown) = shown {
                    entry.phase = LeafPhase::Ready(shown);
                    return None;
                }
                entry.phase = LeafPhase::Failed(described);
                return Some(StoredUpdate::Leaf { key, ordinal });
            }
        };
        if let LeafMentions::Message(mentions) = &parts.mentions
            && let Revision::Remark(input) =
                mentions.revision(&key, &parts.source, &self.vocabulary)
        {
            self.prepare_again(&key, shown.as_ref(), input);
            return None;
        }
        entry.phase = LeafPhase::Ready(Rc::new(StoredLeaf {
            descriptor: entry.descriptor.clone(),
            source: parts.source,
            context: parts.context,
            table_continues: parts.table_continues,
            content: parts.content,
            mentions: parts.mentions,
            proof: LeafProof {
                provider: entry.source.provider.clone(),
                owner: entry.source.owner.clone(),
                key: key.clone(),
                reference: entry.source.header.source.clone(),
                descriptor: entry.descriptor.clone(),
                generation,
            },
        }));
        Some(match shown {
            Some(_) => StoredUpdate::Remarked { key, ordinal },
            None => StoredUpdate::Leaf { key, ordinal },
        })
    }

    fn prepare_again(
        &mut self,
        key: &str,
        shown: Option<&Rc<StoredLeaf>>,
        input: PreparationInput,
    ) {
        let input = match shown {
            None => input,
            Some(shown) => match shown.revision(key, &self.vocabulary) {
                Revision::Remark(input) => input,
                Revision::Kept => {
                    if let Some(entry) = self.leaves.get_mut(key) {
                        entry.phase = LeafPhase::Ready(Rc::clone(shown));
                    }
                    return;
                }
            },
        };
        self.work(key, input);
    }

    fn accept_index(
        &mut self,
        owner: String,
        revision: u64,
        offset: Option<u64>,
        result: Result<SourceIndexRange, String>,
    ) -> Option<StoredUpdate> {
        let entry = self
            .indices
            .iter_mut()
            .find(|entry| entry.owner == owner && entry.revision == revision)?;
        let validated = result.and_then(|page| {
            validate_page(&entry.reference, entry.format, offset, &page)?;
            Ok(page)
        });
        match (offset, validated) {
            (None, Ok(page)) => {
                entry.phase = IndexPhase::Ready(StoredSource {
                    provider: entry.provider.clone(),
                    header: Arc::new(page.index.clone()),
                    revision,
                    owner: owner.clone(),
                });
                entry.pages.insert(page.start, page);
            }
            (None, Err(error)) => entry.phase = IndexPhase::Failed(error),
            (Some(start), validated) => {
                let fetch = entry.fetches.iter_mut().find(|fetch| {
                    fetch.start == start && matches!(fetch.state, FetchState::Loading { .. })
                })?;
                let IndexPhase::Ready(source) = &entry.phase else {
                    unreachable!("page {start} of {owner} fetched before its index")
                };
                match validated {
                    Ok(page) if page.index == *source.header => {
                        entry.fetches.retain(|fetch| fetch.start != start);
                        entry.pages.insert(page.start, page);
                    }
                    Ok(_) => {
                        fetch.state = FetchState::Failed(
                            "Markdown descriptor page does not match its immutable source"
                                .to_owned(),
                        );
                    }
                    Err(error) => fetch.state = FetchState::Failed(error),
                }
            }
        }
        Some(StoredUpdate::Index { owner, revision })
    }

    fn accept_range(&mut self, arrival: Arrival) -> Vec<StoredUpdate> {
        let Some(entry) = self
            .indices
            .iter_mut()
            .find(|entry| entry.owner == arrival.owner && entry.revision == arrival.revision)
        else {
            return Vec::new();
        };
        let update = entry.frames.accept(
            arrival,
            &Route {
                provider: &entry.provider,
                owner: &entry.owner,
                revision: entry.revision,
                sender: self.delivery.sender(),
            },
        );
        let owner = entry.owner.clone();
        let waiting = |leaves: &HashMap<String, LeafEntry>, range: &Range<u64>| {
            let mut waiting: Vec<_> = leaves
                .iter()
                .filter(|(_, leaf)| {
                    leaf.source.owner == owner
                        && matches!(leaf.phase, LeafPhase::Fetching)
                        && range.contains(&leaf.descriptor.ordinal)
                })
                .map(|(key, leaf)| (leaf.descriptor.ordinal, key.clone()))
                .collect();
            waiting.sort_unstable();
            waiting
        };
        match update {
            FrameUpdate::Waiting => Vec::new(),
            FrameUpdate::Ready(range) => {
                for (_, key) in waiting(&self.leaves, &range) {
                    self.begin(&key);
                }
                Vec::new()
            }
            FrameUpdate::Failed { leaves, cause } => waiting(&self.leaves, &leaves)
                .into_iter()
                .map(|(ordinal, key)| {
                    self.fail(&key, cause.clone());
                    StoredUpdate::Leaf {
                        ordinal: leaf_ordinal(&key, ordinal),
                        key,
                    }
                })
                .collect(),
        }
    }

    pub fn drain(&mut self) -> Vec<StoredUpdate> {
        self.forget_disconnected();
        let mut updates = Vec::new();
        for completion in self.delivery.drain() {
            match completion {
                Completion::Index {
                    owner,
                    revision,
                    offset,
                    result,
                } => updates.extend(self.accept_index(owner, revision, offset, result)),
                Completion::Range(arrival) => updates.extend(self.accept_range(arrival)),
                Completion::Prepared {
                    key,
                    generation,
                    result,
                    vocabulary,
                } => updates.extend(self.publish(key, generation, vocabulary.as_ref(), result)),
            }
        }
        updates
    }
}

#[cfg(test)]
#[path = "../../../tests/markdown/stored.rs"]
mod tests;
