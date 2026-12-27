use super::{BlobImage, HostChange, HostCompletion, HostData, HostMessage};
use crate::core::runtime::AbortOnDropHandle;
use aqua::images::{DecodedImage, ImageHandle, MediaError};
use artisan_api::{BlobHash, Edge, ProjectId};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use web_time::Instant;

pub(super) const ICON_EDGE: Edge = Edge::SMALLEST;
pub(super) const PARALLEL_READS: usize = 4;

const MISSING_ICON_FRESH: Duration = Duration::from_secs(5);
const ICON_FRESH: Duration = Duration::from_secs(300);
const RETRY_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStanding {
    Due,
    Reading,
    Fresh,
    Stale,
    RetryAt(Instant),
}

impl ReadStanding {
    pub(super) fn failed(checked: Instant) -> Self {
        Self::RetryAt(checked + RETRY_AFTER)
    }

    #[must_use]
    pub const fn answered(self) -> bool {
        match self {
            Self::Fresh | Self::Stale => true,
            Self::Due | Self::Reading | Self::RetryAt(_) => false,
        }
    }

    #[must_use]
    pub fn wants_read(self, now: Instant) -> bool {
        match self {
            Self::Due => true,
            Self::RetryAt(at) => at <= now,
            Self::Reading | Self::Fresh | Self::Stale => false,
        }
    }

    #[must_use]
    pub fn retries_after(self, now: Instant) -> Option<Instant> {
        match self {
            Self::RetryAt(at) => (at > now).then_some(at),
            Self::Due | Self::Reading | Self::Fresh | Self::Stale => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    Due,
    Answered(Instant),
    Failed(Instant),
}

struct Entry {
    hash: Option<BlobHash>,
    read: Read,
}
impl Entry {
    fn expire(&mut self) {
        self.read = Read::Due;
    }
    fn failed(&self) -> bool {
        matches!(self.read, Read::Failed(_))
    }
    fn standing(&self, now: Instant) -> ReadStanding {
        let fresh = if self.hash.is_some() {
            ICON_FRESH
        } else {
            MISSING_ICON_FRESH
        };
        match self.read {
            Read::Due => ReadStanding::Due,
            Read::Failed(checked) => ReadStanding::failed(checked),
            Read::Answered(checked) if now.saturating_duration_since(checked) < fresh => {
                ReadStanding::Fresh
            }
            Read::Answered(_) => ReadStanding::Stale,
        }
    }
}
#[derive(Default)]
pub(super) struct ProjectIcons {
    entries: HashMap<ProjectId, Entry>,
    reading: HashMap<ProjectId, (u64, AbortOnDropHandle<()>)>,
    waiting: VecDeque<ProjectId>,
    generation: u64,
}
impl ProjectIcons {
    pub(super) fn shows(&self, image: &BlobHash) -> bool {
        self.entries
            .values()
            .any(|entry| entry.hash.as_ref() == Some(image))
    }
    pub(super) fn forget(&mut self, project: &ProjectId) {
        self.reading.remove(project);
        self.entries.remove(project);
        self.waiting.retain(|id| id != project);
    }
    pub(super) fn refresh(&mut self, project: &ProjectId) {
        self.reading.remove(project);
        if let Some(entry) = self.entries.get_mut(project) {
            entry.expire();
        }
    }
    pub(super) fn reset(&mut self, kept: impl Fn(&ProjectId) -> bool) {
        self.reading.clear();
        self.entries.retain(|id, _| kept(id));
        self.waiting.clear();
        self.entries.values_mut().for_each(Entry::expire);
    }
}
impl HostData {
    pub fn project_icon(&self, project: &ProjectId) -> Option<Arc<ImageHandle>> {
        let hash = self.project_icons.entries.get(project)?.hash.as_ref()?;
        match self.image(hash, ICON_EDGE)? {
            BlobImage::Ready(image) => Some(image),
            BlobImage::Loading | BlobImage::Failed(_) => None,
        }
    }
    pub fn project_icon_with(
        &self,
        project: &ProjectId,
        dark: bool,
        paint: impl FnOnce(&[u8]) -> Result<DecodedImage, MediaError>,
    ) -> Option<Arc<ImageHandle>> {
        let original = self.project_icon(project)?;
        let hash = self.project_icons.entries.get(project)?.hash.as_ref()?;
        self.painted_thumbnail(hash, dark, paint).or(Some(original))
    }
    pub(super) fn project_icons_reading(&self) -> bool {
        !self.project_icons.reading.is_empty()
    }
    #[must_use]
    pub fn project_icon_standing(&self, project: &ProjectId) -> ReadStanding {
        if self.project_icons.reading.contains_key(project)
            || self.project_icons.waiting.contains(project)
        {
            return ReadStanding::Reading;
        }
        self.project_icons
            .entries
            .get(project)
            .map_or(ReadStanding::Due, |entry| entry.standing(self.clock.now()))
    }
    pub fn project_icons_failed(&self) -> bool {
        self.project_icons.entries.values().any(|entry| {
            entry.failed()
                || entry.hash.as_ref().is_some_and(|hash| {
                    matches!(self.image(hash, ICON_EDGE), Some(BlobImage::Failed(_)))
                })
        })
    }
    pub fn load_project_icon(&mut self, project: &ProjectId) {
        if !self.projects.contains_key(project) || !self.is_live() {
            return;
        }
        let hash = self
            .project_icons
            .entries
            .get(project)
            .and_then(|entry| entry.hash.clone());
        if let Some(hash) = hash {
            self.load_image(hash, ICON_EDGE, false);
        }
        let standing = self.project_icon_standing(project);
        if standing == ReadStanding::Stale || standing.wants_read(self.clock.now()) {
            self.project_icons.waiting.push_back(project.clone());
            self.start_icon_reads();
        }
    }
    pub(super) fn start_icon_reads(&mut self) {
        while self.project_icons.reading.len() < PARALLEL_READS && self.is_live() {
            let Some(project) = self.project_icons.waiting.pop_front() else {
                break;
            };
            self.read_icon(project);
        }
    }
    fn read_icon(&mut self, project: ProjectId) {
        self.project_icons.generation = self.project_icons.generation.wrapping_add(1);
        let generation = self.project_icons.generation;
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task_project = project.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client
                .project_icon(&task_project)
                .await
                .map(|blob| blob.map(|blob| blob.hash));
            sender
                .offer(HostCompletion::ProjectIcon(
                    task_project,
                    generation,
                    result,
                ))
                .await;
        });
        self.project_icons
            .reading
            .insert(project, (generation, AbortOnDropHandle::new(task)));
    }
    pub fn retry_project_icons(&mut self) {
        let mut failed_images = Vec::new();
        self.project_icons.entries.values_mut().for_each(|entry| {
            if entry.failed() {
                entry.expire();
            }
            failed_images.extend(entry.hash.clone());
        });
        for hash in failed_images {
            if matches!(self.image(&hash, ICON_EDGE), Some(BlobImage::Failed(_))) {
                self.load_image(hash, ICON_EDGE, true);
            }
        }
        self.pending_events.changed(HostChange::Icons);
    }
    pub(super) fn finish_project_icon(
        &mut self,
        project: ProjectId,
        generation: u64,
        result: Result<Option<BlobHash>, crate::core::client::CallError>,
    ) -> bool {
        if self
            .project_icons
            .reading
            .get(&project)
            .is_none_or(|(current, _)| *current != generation)
        {
            return false;
        }
        self.project_icons.reading.remove(&project);
        self.start_icon_reads();
        let now = self.clock.now();
        let last = self.project_icons.entries.remove(&project);
        let entry = match result {
            Ok(hash) => Entry {
                hash,
                read: Read::Answered(now),
            },
            Err(error) => {
                tracing::debug!(%project, "project icon read failed: {}", ::diagnostics::chain(&error));
                Entry {
                    hash: last.as_ref().and_then(|entry| entry.hash.clone()),
                    read: Read::Failed(now),
                }
            }
        };
        let changed =
            last.is_none_or(|last| last.hash != entry.hash || last.failed() != entry.failed());
        let hash = entry.hash.clone();
        self.project_icons.entries.insert(project, entry);
        if let Some(hash) = hash {
            self.load_image(hash, ICON_EDGE, false);
        }
        changed
    }
}
