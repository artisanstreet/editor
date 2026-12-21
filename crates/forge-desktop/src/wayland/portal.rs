use super::{Grant, clipboard::Clipboard};
use artisan_api::{
    DeviceId,
    desktop::{ClipboardError, Failure},
};
use ashpd::{
    desktop::{
        CreateSessionOptions, PersistMode, ResponseError,
        remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions, StartOptions},
        screencast::{
            CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
        },
    },
    zbus::{self, Connection, Proxy, proxy::SignalStream},
    zvariant::{self, LE, OwnedObjectPath, serialized::Context},
};
use std::{os::fd::OwnedFd, sync::Arc, time::Duration};
use tokio::time::timeout;

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("connect to the desktop bus")]
    Bus(#[source] zbus::Error),
    #[error("open the remote desktop portal")]
    Remote(#[source] ashpd::Error),
    #[error("open the screen sharing portal")]
    Screen(#[source] ashpd::Error),
    #[error("request an interactive desktop grant")]
    Create(#[source] ashpd::Error),
    #[error("read the desktop grant's object path")]
    Path(#[from] zvariant::Error),
    #[error("subscribe to revocation of the desktop grant")]
    Revocation(#[source] zbus::Error),
    #[error("request keyboard and pointer access")]
    Devices(#[source] ashpd::Error),
    #[error("request a single monitor")]
    Source(#[source] ashpd::Error),
    #[error("wait for the user to approve sharing")]
    Start(#[source] ashpd::Error),
    #[error("the portal did not grant access to a keyboard and pointer")]
    Denied,
    #[error("expected one display but received {count}")]
    Displays { count: usize },
    #[error("connect to PipeWire through the grant")]
    Pipe(#[source] ashpd::Error),
}

impl Error {
    pub(super) const fn failure(&self) -> Failure {
        match self {
            Self::Denied
            | Self::Start(ashpd::Error::Response(ResponseError::Cancelled))
            | Self::Devices(ashpd::Error::Response(ResponseError::Cancelled))
            | Self::Source(ashpd::Error::Response(ResponseError::Cancelled)) => Failure::Declined,
            Self::Bus(_)
            | Self::Remote(_)
            | Self::Screen(_)
            | Self::Create(_)
            | Self::Path(_)
            | Self::Revocation(_)
            | Self::Devices(_)
            | Self::Source(_)
            | Self::Start(_)
            | Self::Displays { .. }
            | Self::Pipe(_) => Failure::PortalUnavailable,
        }
    }
}

struct Lease {
    owner: DeviceId,
    session: Arc<Grant>,
}

impl Lease {
    async fn end(self) {
        match timeout(Duration::from_secs(2), self.session.close()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::debug!(
                    owner = %self.owner,
                    error = %diagnostics::chain(&error),
                    "end desktop sharing"
                );
            }
            Err(error) => {
                tracing::warn!(
                    owner = %self.owner,
                    %error,
                    "timed out ending desktop sharing"
                );
            }
        }
    }
}

struct Cleanup(Option<Lease>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(lease) = self.0.take() {
            tokio::spawn(lease.end());
        }
    }
}

pub(super) struct Portal {
    pub(super) remote: RemoteDesktop,
    pub(super) session: Arc<Grant>,
    pub(super) clipboard: Result<Clipboard, ClipboardError>,
    pub(super) closed: SignalStream<'static>,
    pub(super) node: u32,
    pub(super) logical: Option<(i32, i32)>,
    cleanup: Cleanup,
}

async fn watch_session(
    connection: &Connection,
    session: &Grant,
) -> Result<(OwnedObjectPath, SignalStream<'static>), Error> {
    let (path, _) =
        zvariant::to_bytes(Context::new_dbus(LE, 0), session)?.deserialize::<OwnedObjectPath>()?;
    let signal = Proxy::new(
        connection,
        "org.freedesktop.portal.Desktop",
        path.clone(),
        "org.freedesktop.portal.Session",
    )
    .await
    .map_err(Error::Revocation)?;
    let closed = signal
        .receive_signal("Closed")
        .await
        .map_err(Error::Revocation)?;
    Ok((path, closed))
}

impl Portal {
    pub(super) async fn request(owner: &DeviceId) -> Result<(Self, OwnedFd), Error> {
        let connection = Connection::session().await.map_err(Error::Bus)?;
        let remote = RemoteDesktop::with_connection(connection.clone())
            .await
            .map_err(Error::Remote)?;
        let screen = Screencast::with_connection(connection.clone())
            .await
            .map_err(Error::Screen)?;
        let session = Arc::new(
            remote
                .create_session(CreateSessionOptions::default())
                .await
                .map_err(Error::Create)?,
        );
        let cleanup = Cleanup(Some(Lease {
            owner: owner.clone(),
            session: Arc::clone(&session),
        }));
        let (path, closed) = watch_session(&connection, &session).await?;
        let devices = DeviceType::Keyboard | DeviceType::Pointer;
        remote
            .select_devices(
                &session,
                SelectDevicesOptions::default()
                    .set_devices(devices)
                    .set_persist_mode(PersistMode::DoNot),
            )
            .await
            .and_then(|reply| reply.response())
            .map_err(Error::Devices)?;
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::Embedded)
            .set_sources(Some(SourceType::Monitor.into()))
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
        screen
            .select_sources(session.as_ref(), options)
            .await
            .and_then(|reply| reply.response())
            .map_err(Error::Source)?;
        let clipboard =
            match Clipboard::request(connection.clone(), Arc::clone(&session), path, owner).await {
                Ok(clipboard) => Ok(clipboard),
                Err(error) => {
                    tracing::info!(
                        %owner,
                        error = %diagnostics::chain(&error),
                        "clipboard sharing unavailable"
                    );
                    Err(ClipboardError::Unsupported)
                }
            };
        let selected = remote
            .start(&session, None, StartOptions::default())
            .await
            .and_then(|reply| reply.response())
            .map_err(Error::Start)?;
        if !selected.devices().contains(devices) {
            return Err(Error::Denied);
        }
        let [display] = selected.streams() else {
            return Err(Error::Displays {
                count: selected.streams().len(),
            });
        };
        let fd = screen
            .open_pipe_wire_remote(session.as_ref(), OpenPipeWireRemoteOptions::default())
            .await
            .map_err(Error::Pipe)?;
        let node = display.pipe_wire_node_id();
        let logical = display.size().filter(|(w, h)| *w > 0 && *h > 0);
        Ok((
            Self {
                remote,
                session,
                clipboard: clipboard.and_then(|service| {
                    if selected.is_clipboard_enabled() {
                        Ok(service)
                    } else {
                        Err(ClipboardError::Denied)
                    }
                }),
                closed,
                node,
                logical,
                cleanup,
            },
            fd,
        ))
    }

    pub(super) async fn close(mut self) {
        drop(self.clipboard);
        if let Some(lease) = self.cleanup.0.take() {
            lease.end().await;
        }
    }
}
