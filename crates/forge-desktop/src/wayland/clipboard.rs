use super::Grant;
use artisan_api::{DeviceId, desktop::ClipboardError};
use ashpd::{
    desktop::clipboard::{
        Clipboard as Service, RequestClipboardOptions, SelectionOwnerChanged, SetSelectionOptions,
    },
    zbus::{self, Connection, proxy::SignalStream},
    zvariant::OwnedObjectPath,
};
use async_io::Async;
use futures::{AsyncReadExt, AsyncWriteExt, StreamExt};
use std::{fs::File, io, os::fd::OwnedFd, sync::Arc, time::Duration};
use tokio::{sync::watch, task::JoinHandle, time::timeout};

const TYPES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];
const LIMIT: usize = 65_536;
const DEADLINE: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("request clipboard access from the portal")]
    Request(#[source] ashpd::Error),
    #[error("subscribe to clipboard transfers")]
    Subscribe(#[source] zbus::Error),
    #[error("decode a clipboard notification")]
    Signal(#[source] zbus::Error),
    #[error("open the clipboard transfer pipe")]
    Pipe(#[source] io::Error),
    #[error("read the clipboard")]
    Read(#[source] io::Error),
    #[error("read the UTF-8 or plain text selection: {utf8}")]
    Text {
        utf8: Box<ashpd::Error>,
        #[source]
        plain: Box<ashpd::Error>,
    },
    #[error("the text selection was larger than {LIMIT} bytes")]
    TooLarge,
    #[error("decode the text selection")]
    Decode(#[source] std::string::FromUtf8Error),
    #[error("claim the text selection")]
    Set(#[source] ashpd::Error),
    #[error("start clipboard transfer {serial}")]
    Begin {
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
    #[error("complete clipboard transfer {serial}")]
    Done {
        serial: u32,
        #[source]
        source: Box<ashpd::Error>,
    },
    #[error("clipboard transfer timed out")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("the clipboard service disconnected")]
    Disconnected,
}

impl Error {
    pub(super) const fn failure(&self) -> ClipboardError {
        match self {
            Self::Text { .. } => ClipboardError::Empty,
            Self::TooLarge => ClipboardError::TooLarge,
            Self::Request(_)
            | Self::Subscribe(_)
            | Self::Signal(_)
            | Self::Pipe(_)
            | Self::Read(_)
            | Self::Decode(_)
            | Self::Set(_)
            | Self::Begin { .. }
            | Self::Write { .. }
            | Self::Done { .. }
            | Self::Timeout(_)
            | Self::Disconnected => ClipboardError::Unavailable,
        }
    }
}

struct Transfers {
    service: Arc<Service>,
    session: Arc<Grant>,
    path: OwnedObjectPath,
    text: watch::Sender<Option<Arc<str>>>,
}

impl Transfers {
    async fn send(&self, serial: u32, text: &str) -> Result<(), Error> {
        let pipe = self
            .service
            .selection_write(self.session.as_ref(), serial)
            .await
            .map_err(|source| Error::Begin {
                serial,
                source: Box::new(source),
            })?;
        let mut file = Async::new(File::from(OwnedFd::from(pipe))).map_err(Error::Pipe)?;
        file.write_all(text.as_bytes())
            .await
            .map_err(|source| Error::Write { serial, source })
    }

    async fn complete(&self, serial: u32, success: bool) -> Result<(), Error> {
        self.service
            .selection_write_done(self.session.as_ref(), serial, success)
            .await
            .map_err(|source| Error::Done {
                serial,
                source: Box::new(source),
            })
    }

    async fn transfer(&self, message: &zbus::Message) -> Result<(), Error> {
        let (session, kind, serial) = message
            .body()
            .deserialize::<(OwnedObjectPath, String, u32)>()
            .map_err(Error::Signal)?;
        if self.path != session {
            return Ok(());
        }
        let text = self
            .text
            .borrow()
            .clone()
            .filter(|_| TYPES.contains(&kind.as_str()));
        let Some(text) = text else {
            return timeout(DEADLINE, self.complete(serial, false)).await?;
        };
        let result = timeout(DEADLINE, self.send(serial, &text))
            .await
            .map_err(Error::Timeout)
            .and_then(std::convert::identity);
        timeout(DEADLINE, self.complete(serial, result.is_ok())).await??;
        result
    }

    fn changed(&self, message: &zbus::Message) -> Result<(), Error> {
        let (path, details) = message
            .body()
            .deserialize::<(OwnedObjectPath, SelectionOwnerChanged)>()
            .map_err(Error::Signal)?;
        if self.path == path && details.session_is_owner() != Some(true) {
            self.text.send_replace(None);
        }
        Ok(())
    }

    async fn run(
        self,
        owner: DeviceId,
        mut transfers: SignalStream<'static>,
        mut changes: SignalStream<'static>,
    ) {
        loop {
            let result = tokio::select! {
                message=transfers.next()=>match message{
                    Some(message)=>self.transfer(&message).await,
                    None=>break,
                },
                message=changes.next()=>match message{
                    Some(message)=>self.changed(&message),
                    None=>break,
                },
            };
            if let Err(error) = result {
                tracing::warn!(
                    %owner,
                    error = %diagnostics::chain(&error),
                    "transfer the desktop clipboard"
                );
            }
        }
    }
}

pub(super) struct Clipboard {
    sender: Transfers,
    service: JoinHandle<()>,
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.service.abort();
    }
}

impl Clipboard {
    pub(super) async fn request(
        connection: Connection,
        session: Arc<Grant>,
        path: OwnedObjectPath,
        owner: &DeviceId,
    ) -> Result<Self, Error> {
        let service = Arc::new(
            Service::with_connection(connection)
                .await
                .map_err(Error::Request)?,
        );
        service
            .request(session.as_ref(), RequestClipboardOptions::default())
            .await
            .map_err(Error::Request)?;
        let transfers = service
            .receive_signal("SelectionTransfer")
            .await
            .map_err(Error::Subscribe)?;
        let changes = service
            .receive_signal("SelectionOwnerChanged")
            .await
            .map_err(Error::Subscribe)?;
        let text = watch::Sender::new(None);
        let worker = Transfers {
            service: Arc::clone(&service),
            session: Arc::clone(&session),
            path: path.clone(),
            text: text.clone(),
        };
        Ok(Self {
            sender: Transfers {
                service,
                session,
                path,
                text,
            },
            service: tokio::spawn(worker.run(owner.clone(), transfers, changes)),
        })
    }

    pub(super) async fn write(&self, text: String) -> Result<(), Error> {
        if self.service.is_finished() {
            return Err(Error::Disconnected);
        }
        let data = &self.sender;
        let options = SetSelectionOptions::default().set_mime_types(&TYPES);
        let previous = data.text.send_replace(Some(text.into()));
        let result = timeout(
            DEADLINE,
            data.service.set_selection(data.session.as_ref(), options),
        )
        .await
        .map_err(Error::Timeout)
        .and_then(|r| r.map_err(Error::Set));
        if result.is_err() {
            data.text.send_replace(previous);
        }
        result
    }

    pub(super) async fn read(&self) -> Result<String, Error> {
        timeout(DEADLINE, self.selection()).await?
    }

    async fn selection(&self) -> Result<String, Error> {
        if self.service.is_finished() {
            return Err(Error::Disconnected);
        }
        let data = &self.sender;
        if let Some(text) = data.text.borrow().as_ref() {
            return Ok(text.to_string());
        }
        let session = data.session.as_ref();
        let pipe = match data.service.selection_read(session, TYPES[0]).await {
            Ok(pipe) => pipe,
            Err(utf8) => data
                .service
                .selection_read(session, TYPES[1])
                .await
                .map_err(|plain| Error::Text {
                    utf8: Box::new(utf8),
                    plain: Box::new(plain),
                })?,
        };
        let file = Async::new(File::from(OwnedFd::from(pipe))).map_err(Error::Pipe)?;
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(Error::Read)?;
        if bytes.len() > LIMIT {
            return Err(Error::TooLarge);
        }
        String::from_utf8(bytes).map_err(Error::Decode)
    }
}
