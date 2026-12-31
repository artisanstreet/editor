use super::attachment::{LoadPreviewError, RestoredImage, restored};
use super::draft_session::DraftHome;
use super::persistence::{DraftSessions, UnfinishedDraft};
use aqua::images::{ImageAssets, ImageHandle, ImageStatus};
use artisan_api::BlobHash;
use editor_core::{
    Core,
    delivery::Delivery,
    runtime::{AbortOnDropHandle, runtime},
};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
    sync::Arc,
};

enum Picture {
    Reading(
        #[expect(dead_code, reason = "dropping the handle stops the read")] AbortOnDropHandle<()>,
    ),
    Decoding(ImageHandle),
    Ready(ImageHandle),
    Unavailable,
}

pub struct DraftPictures {
    pictures: HashMap<BlobHash, Picture>,
    reads: Arc<tokio::sync::Semaphore>,
    delivery: Delivery<(BlobHash, Result<RestoredImage, LoadPreviewError>)>,
}

impl std::fmt::Debug for DraftPictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftPictures")
            .field("pictures", &self.pictures.len())
            .finish_non_exhaustive()
    }
}

impl DraftPictures {
    #[must_use]
    pub fn new(sessions: &DraftSessions) -> Self {
        Self {
            pictures: HashMap::new(),
            reads: Arc::new(tokio::sync::Semaphore::new(2)),
            delivery: Delivery::with_wake(
                NonZeroUsize::new(32)
                    .expect("invariant: the draft picture delivery capacity is non-zero"),
                sessions.wake_mailbox().sender(),
            ),
        }
    }

    pub fn follow(&mut self, core: &Core, sessions: &DraftSessions, drafts: &[UnfinishedDraft]) {
        let wanted: HashSet<_> = drafts.iter().flat_map(|draft| &draft.images).collect();
        self.pictures.retain(|hash, _| wanted.contains(hash));
        for draft in drafts {
            let host = match &draft.home {
                DraftHome::Thread { host, .. } => core.host(host),
                DraftHome::NewThread => core.active_host(),
            };
            let Some(host) = host else {
                continue;
            };
            for hash in &draft.images {
                if self.pictures.contains_key(hash) {
                    continue;
                }
                let (client, kept) = (host.client.clone(), sessions.shelf());
                let (reads, sender) = (Arc::clone(&self.reads), self.delivery.sender());
                let read = hash.clone();
                let task = runtime().spawn(async move {
                    let permit = reads
                        .acquire_owned()
                        .await
                        .expect("invariant: the draft picture pool stays open");
                    let result = restored(client, kept, read.clone(), permit).await;
                    sender.offer((read, result)).await;
                });
                self.pictures
                    .insert(hash.clone(), Picture::Reading(AbortOnDropHandle::new(task)));
            }
        }
    }

    pub fn drain(&mut self, assets: &ImageAssets) -> bool {
        for (hash, result) in self.delivery.drain() {
            let Some(picture) = self.pictures.get_mut(&hash) else {
                continue;
            };
            *picture = match result {
                Ok(image) => match assets.decode_preview_with_guard(image.webp, image.permit) {
                    Ok(handle) => Picture::Decoding(handle),
                    Err(error) => unavailable(&hash, &error),
                },
                Err(error) => unavailable(&hash, &error),
            };
        }
        let mut changed = false;
        #[expect(
            clippy::iter_over_hash_type,
            reason = "each picture settles independently of the others"
        )]
        for (hash, picture) in &mut self.pictures {
            let Picture::Decoding(handle) = picture else {
                continue;
            };
            *picture = match handle.status() {
                ImageStatus::Pending => continue,
                ImageStatus::Ready { .. } => Picture::Ready(handle.clone()),
                ImageStatus::Failed(error) => unavailable(hash, &error),
                ImageStatus::Cancelled => Picture::Unavailable,
            };
            changed = true;
        }
        changed
    }

    #[must_use]
    pub fn of(&self, draft: &UnfinishedDraft) -> Vec<Option<aqua_core::ImageRef>> {
        draft
            .images
            .iter()
            .map(|hash| match self.pictures.get(hash) {
                Some(Picture::Ready(handle)) => Some(handle.clone().into()),
                Some(Picture::Reading(_) | Picture::Decoding(_) | Picture::Unavailable) | None => {
                    None
                }
            })
            .collect()
    }
}

fn unavailable(hash: &BlobHash, error: &(dyn std::error::Error + 'static)) -> Picture {
    tracing::warn!(image = %hash, error = %diagnostics::chain(error), "couldn't show an image of an unfinished draft");
    Picture::Unavailable
}

#[cfg(test)]
#[path = "../../tests/composer/draft_pictures.rs"]
mod tests;
