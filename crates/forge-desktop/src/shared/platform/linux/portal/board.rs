use super::grant::{Clipping, Lease};
use crate::shared::{
    ClipboardItem,
    platform::linux::compositor::wire::clipboard::{Kind, choose, drain, mimes, pour},
};
use artisan_api::desktop::shared::ClipboardFailure;
use ashpd::{
    desktop::clipboard::{Clipboard, SelectionOwnerChanged, SetSelectionOptions},
    zbus::{self, proxy::SignalStream},
    zvariant::OwnedObjectPath,
};
use futures::StreamExt as _;
use std::{io, sync::Arc, time::Duration};
use tokio::{sync::watch, task::JoinHandle, time::timeout};

const ANSWER: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
enum TransferError {
    #[error("read a clipboard notice")]
    Notice(#[from] zbus::Error),
    #[error("answer clipboard transfer {serial}")]
    Answer {
        serial: u32,
        #[source]
        source: Box<ashpd::Error>,
    },
    #[error("write clipboard transfer {serial}")]
    Write {
        serial: u32,
        #[source]
        source: io::Error,
    },
}

#[derive(Clone, Debug, Default)]
enum Content {
    #[default]
    Unknown,
    Offered(Vec<String>),
    Ours(Arc<ClipboardItem>),
}

struct Porter {
    service: Arc<Clipboard>,
    lease: Arc<Lease>,
    path: OwnedObjectPath,
    content: watch::Sender<Content>,
}

pub struct Board {
    service: Arc<Clipboard>,
    lease: Arc<Lease>,
    content: watch::Sender<Content>,
    porter: JoinHandle<()>,
}

impl std::fmt::Debug for Board {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Board")
            .field("content", &*self.content.borrow())
            .finish_non_exhaustive()
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.porter.abort();
    }
}

impl Porter {
    async fn transfer(&self, message: &zbus::Message) -> Result<(), TransferError> {
        let (session, mime, serial) = message
            .body()
            .deserialize::<(OwnedObjectPath, String, u32)>()?;
        if session != self.path {
            return Ok(());
        }
        let item = match &*self.content.borrow() {
            Content::Ours(item) if mimes(item).contains(&mime.as_str()) => Some(Arc::clone(item)),
            Content::Ours(_) | Content::Offered(_) | Content::Unknown => None,
        };
        let answer = |source| TransferError::Answer {
            serial,
            source: Box::new(source),
        };
        let written = match item {
            Some(item) => {
                let pipe = self
                    .service
                    .selection_write(self.lease.as_ref(), serial)
                    .await
                    .map_err(answer)?;
                pour(&item, pipe.into())
                    .await
                    .map(|()| true)
                    .map_err(|source| TransferError::Write { serial, source })
            }
            None => Ok(false),
        };
        let success = matches!(written, Ok(true));
        self.service
            .selection_write_done(self.lease.as_ref(), serial, success)
            .await
            .map_err(answer)?;
        written.map(drop)
    }

    fn changed(&self, message: &zbus::Message) -> Result<(), TransferError> {
        let (session, change) = message
            .body()
            .deserialize::<(OwnedObjectPath, SelectionOwnerChanged)>()?;
        if session == self.path && change.session_is_owner() != Some(true) {
            self.content
                .send_replace(Content::Offered(change.mime_types().to_vec()));
        }
        Ok(())
    }

    async fn carry(self, mut transfers: SignalStream<'static>, mut changes: SignalStream<'static>) {
        loop {
            let result = tokio::select! {
                message = transfers.next() => match message {
                    Some(message) => self.transfer(&message).await,
                    None => return,
                },
                message = changes.next() => match message {
                    Some(message) => self.changed(&message),
                    None => return,
                },
            };
            if let Err(error) = result {
                tracing::warn!(error = %diagnostics::chain(&error), "share the clipboard");
            }
        }
    }
}

fn failed(error: &ashpd::Error) -> ClipboardFailure {
    tracing::warn!(error = %diagnostics::chain(error), "use the clipboard of the portal");
    ClipboardFailure::Failed
}

impl Board {
    pub fn open(clipping: Clipping, lease: Arc<Lease>, path: OwnedObjectPath) -> Self {
        let service = Arc::new(clipping.service);
        let content = watch::Sender::new(Content::default());
        let porter = Porter {
            service: Arc::clone(&service),
            lease: Arc::clone(&lease),
            path,
            content: content.clone(),
        };
        Self {
            service,
            lease,
            content,
            porter: tokio::spawn(porter.carry(clipping.transfers, clipping.changes)),
        }
    }

    async fn fetch(&self, kind: Kind, mime: &str) -> Result<ClipboardItem, ClipboardFailure> {
        let read = self.service.selection_read(self.lease.as_ref(), mime);
        match timeout(ANSWER, read).await {
            Ok(Ok(pipe)) => drain(kind, pipe.into()).await,
            Ok(Err(error)) => Err(failed(&error)),
            Err(error) => {
                tracing::warn!(%error, "the portal did not hand over the clipboard");
                Err(ClipboardFailure::Failed)
            }
        }
    }

    pub async fn read(&self) -> Result<ClipboardItem, ClipboardFailure> {
        let content = self.content.borrow().clone();
        match content {
            Content::Unknown => Err(ClipboardFailure::Empty),
            Content::Ours(item) => Ok(ClipboardItem::clone(&item)),
            Content::Offered(offered) => {
                let (kind, mime) = choose(&offered).ok_or(ClipboardFailure::Empty)?;
                self.fetch(kind, mime).await
            }
        }
    }

    pub async fn write(&self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        let offered = mimes(&item);
        let previous = self.content.send_replace(Content::Ours(Arc::new(item)));
        let options = SetSelectionOptions::default().set_mime_types(offered);
        let claimed = timeout(
            ANSWER,
            self.service.set_selection(self.lease.as_ref(), options),
        )
        .await;
        let failure = match claimed {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) => failed(&error),
            Err(error) => {
                tracing::warn!(%error, "the portal did not take the clipboard");
                ClipboardFailure::Failed
            }
        };
        self.content.send_replace(previous);
        Err(failure)
    }
}
