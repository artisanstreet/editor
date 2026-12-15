mod metadata;
pub(crate) use metadata::{Label, Preview};

use super::{
    loads::Loads,
    resource_cache::{Load, ResourceLoader},
    source::{self, MediaBytes, MediaFetcher, MediaLoadError, MediaSource, Owned, Parsed},
};
use editor_core::media_http;
use std::sync::Arc;

struct Loader;
impl ResourceLoader for Loader {
    const VIEW_BOUND: bool = true;
    type Source = Owned<Parsed>;
    type Output = Result<Arc<[u8]>, MediaLoadError>;
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioLoadError {
    #[error("remote audio requires consent")]
    Remote,
    #[error("no Forge is connected to read the file from")]
    NoHost,
    #[error(transparent)]
    Load(#[from] MediaLoadError),
}

#[derive(Clone)]
pub struct AudioAssets {
    loads: Loads<Loader, Result<MediaBytes, MediaLoadError>>,
}

impl std::fmt::Debug for AudioAssets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioAssets").finish_non_exhaustive()
    }
}
impl Default for AudioAssets {
    fn default() -> Self {
        Self::new()
    }
}
impl AudioAssets {
    pub(crate) fn lease(
        &self,
        fetcher: Option<&MediaFetcher>,
        waiter: u64,
    ) -> crate::ui::media::resource_cache::ViewLease {
        self.loads.cache(fetcher).lease::<Loader>(waiter)
    }

    pub fn new() -> Self {
        Self {
            loads: Loads::new(),
        }
    }
    pub fn bind(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        ctx.bind_mailbox(window, &self.wake_mailbox());
    }
    pub fn wake_mailbox(&self) -> std::cell::Ref<'_, aqua::mailbox::Mailbox<()>> {
        self.loads.wake_mailbox()
    }
    pub fn request(
        &self,
        fetcher: Option<&MediaFetcher>,
        source: &MediaSource,
        part: &str,
        waiter: u64,
        wake: aqua::mailbox::Wake,
    ) -> Option<Result<Arc<[u8]>, AudioLoadError>> {
        self.loads.discard_stale();
        match (source.parsed(), fetcher) {
            (Parsed::Url(_), Some(scope)) if !scope.waits_for_consent(source) => {}
            (Parsed::Url(_), _) => return Some(Err(AudioLoadError::Remote)),
            (Parsed::Invalid, _) => return Some(Err(MediaLoadError::Invalid.into())),
            (Parsed::File { .. }, None) => return Some(Err(AudioLoadError::NoHost)),
            (Parsed::Data(payload), _) => return Some(Ok(Arc::clone(&payload.bytes))),
            (Parsed::File { .. }, Some(_)) => {}
        }
        let key = Self::key(fetcher, source, part);
        let cache = self.loads.cache(fetcher);
        let membership = fetcher.map_or_else(|| Arc::<[u64]>::from([]), |f| Arc::clone(f.owner()));
        match cache.load::<Loader>(&membership, &key, source.raw().len(), waiter, wake) {
            Load::Ready(result) => Some(result.map_err(AudioLoadError::from)),
            Load::Pending => None,
            Load::Start(ticket) => {
                let source = source.clone();
                let transport = fetcher.map(MediaFetcher::provider);
                self.loads.start(ticket, async move {
                    let fetcher = transport.map(|provider| {
                        let scope = provider.scope().to_owned();
                        MediaFetcher::new(scope, move |request| provider.fetch(request))
                    });
                    source::load_image_bytes(
                        &source,
                        fetcher.as_ref(),
                        &media_http::client(),
                        artisan_api::ImageSize::Original,
                    )
                    .await
                });
                None
            }
        }
    }
    fn key(fetcher: Option<&MediaFetcher>, source: &MediaSource, part: &str) -> Owned<Parsed> {
        let owner = fetcher.map_or_else(|| part.to_owned(), |f| f.asset_owner(part, false));
        Owned::new(owner, source.parsed().clone())
    }
    pub(crate) fn forget(&self, fetcher: Option<&MediaFetcher>, source: &MediaSource, part: &str) {
        let key = Self::key(fetcher, source, part);
        self.loads.cache(fetcher).forget::<Loader>(&key);
    }
    pub fn drain(&self) -> bool {
        self.loads.drain(|result| {
            let retained = result.as_ref().map_or(0, |loaded| loaded.bytes.len());
            (result.map(|loaded| loaded.bytes), retained)
        })
    }
}

#[cfg(test)]
#[path = "../../../tests/ui/media/audio.rs"]
mod tests;
