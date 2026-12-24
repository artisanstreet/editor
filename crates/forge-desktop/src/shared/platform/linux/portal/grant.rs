use super::{name::introduce, store::RestoreToken};
use ashpd::{
    desktop::{
        CreateSessionOptions, PersistMode, ResponseError, Session,
        clipboard::{Clipboard, RequestClipboardOptions},
        remote_desktop::{
            ConnectToEISOptions, DeviceType, RemoteDesktop, SelectDevicesOptions, SelectedDevices,
            StartOptions,
        },
        screencast::{
            CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
        },
    },
    zbus::{self, Connection, Proxy, proxy::SignalStream},
    zvariant::{self, LE, OwnedObjectPath, serialized::Context},
};
use std::{os::fd::OwnedFd, sync::Arc, time::Duration};
use tokio::time::timeout;

const CLOSE_WAIT: Duration = Duration::from_secs(2);
const LIBEI_VERSION: u32 = 2;

pub(crate) type Lease = Session<RemoteDesktop>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum GrantError {
    #[error("the person at the computer did not allow screen sharing")]
    Declined(#[source] ashpd::Error),
    #[error("connect to the desktop bus")]
    Bus(#[source] zbus::Error),
    #[error("open the remote desktop portal")]
    Remote(#[source] ashpd::Error),
    #[error("open the screen sharing portal")]
    Screens(#[source] ashpd::Error),
    #[error("create a screen sharing session")]
    Create(#[source] ashpd::Error),
    #[error("read the path of the screen sharing session")]
    Path(#[from] zvariant::Error),
    #[error("follow the end of the screen sharing session")]
    Follow(#[source] zbus::Error),
    #[error("ask for a keyboard and a pointer")]
    Devices(#[source] ashpd::Error),
    #[error("ask for the displays")]
    Sources(#[source] ashpd::Error),
    #[error("start screen sharing")]
    Start(#[source] ashpd::Error),
    #[error("the portal shared no display")]
    NoDisplay,
    #[error("connect to PipeWire for display {node}")]
    Pipe {
        node: u32,
        #[source]
        source: ashpd::Error,
    },
}

#[derive(Debug)]
pub(crate) struct SharedDisplay {
    pub node: u32,
    pub position: Option<(i32, i32)>,
    pub size: Option<(i32, i32)>,
    pub pipe: OwnedFd,
}

#[derive(Debug)]
pub(crate) enum Keys {
    Libei(OwnedFd),
    Portal,
    Refused,
}

impl std::fmt::Debug for Granted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Granted")
            .field("displays", &self.displays)
            .field("keys", &self.keys)
            .field("clipboard", &self.clipboard.is_some())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Clipping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clipping").finish_non_exhaustive()
    }
}

pub struct Clipping {
    pub service: Clipboard,
    pub transfers: SignalStream<'static>,
    pub changes: SignalStream<'static>,
}

pub(crate) struct Granted {
    pub closing: Closing,
    pub remote: RemoteDesktop,
    pub path: OwnedObjectPath,
    pub closed: SignalStream<'static>,
    pub displays: Vec<SharedDisplay>,
    pub keys: Keys,
    pub clipboard: Option<Clipping>,
    pub token: Option<RestoreToken>,
}

#[derive(Debug)]
pub(crate) struct Closing(Option<Arc<Lease>>);

impl Closing {
    pub(crate) fn lease(&self) -> &Arc<Lease> {
        self.0
            .as_ref()
            .expect("invariant: a screen sharing session is closed only once, when it is dropped")
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        if let Some(lease) = self.0.take() {
            tokio::spawn(async move {
                match timeout(CLOSE_WAIT, lease.close()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::debug!(error = %diagnostics::chain(&error), "close screen sharing");
                    }
                    Err(error) => tracing::warn!(%error, "close screen sharing"),
                }
            });
        }
    }
}

fn started(error: ashpd::Error) -> GrantError {
    if matches!(error, ashpd::Error::Response(ResponseError::Cancelled)) {
        GrantError::Declined(error)
    } else {
        GrantError::Start(error)
    }
}

async fn clipboard(connection: &Connection, lease: &Lease) -> Result<Clipping, ashpd::Error> {
    let service = Clipboard::with_connection(connection.clone()).await?;
    let transfers = service.receive_signal("SelectionTransfer").await?;
    let changes = service.receive_signal("SelectionOwnerChanged").await?;
    service
        .request(lease, RequestClipboardOptions::default())
        .await?;
    Ok(Clipping {
        service,
        transfers,
        changes,
    })
}

async fn choose_displays(screens: &Screencast, lease: &Lease) -> Result<(), GrantError> {
    let modes = screens
        .available_cursor_modes()
        .await
        .map_err(GrantError::Sources)?;
    let cursor = if modes.contains(CursorMode::Metadata) {
        CursorMode::Metadata
    } else {
        CursorMode::Embedded
    };
    screens
        .select_sources(
            lease,
            SelectSourcesOptions::default()
                .set_cursor_mode(cursor)
                .set_sources(Some(SourceType::Monitor.into()))
                .set_multiple(true),
        )
        .await
        .and_then(|reply| reply.response())
        .map_err(GrantError::Sources)
}

async fn open_displays(
    screens: &Screencast,
    lease: &Lease,
    selected: &SelectedDevices,
) -> Result<Vec<SharedDisplay>, GrantError> {
    let mut displays = Vec::new();
    for stream in selected.streams() {
        let node = stream.pipe_wire_node_id();
        displays.push(SharedDisplay {
            node,
            position: stream.position(),
            size: stream.size(),
            pipe: screens
                .open_pipe_wire_remote(lease, OpenPipeWireRemoteOptions::default())
                .await
                .map_err(|source| GrantError::Pipe { node, source })?,
        });
    }
    Ok(displays)
}

async fn take_keys(remote: &RemoteDesktop, lease: &Lease, selected: &SelectedDevices) -> Keys {
    let wanted = DeviceType::Keyboard | DeviceType::Pointer;
    if !selected.devices().contains(wanted) {
        Keys::Refused
    } else if remote.version() < LIBEI_VERSION {
        Keys::Portal
    } else {
        match remote
            .connect_to_eis(lease, ConnectToEISOptions::default())
            .await
        {
            Ok(pipe) => Keys::Libei(pipe),
            Err(error) => {
                tracing::info!(error = %diagnostics::chain(&error), "the portal offers no libei");
                Keys::Portal
            }
        }
    }
}

pub(crate) async fn negotiate(
    token: Option<RestoreToken>,
    with_clipboard: bool,
) -> Result<Granted, GrantError> {
    let connection = Connection::session().await.map_err(GrantError::Bus)?;
    if let Err(error) = introduce(&connection).await {
        tracing::info!(error = %diagnostics::chain(&error), "screen sharing is asked for without a name");
    }
    let remote = RemoteDesktop::with_connection(connection.clone())
        .await
        .map_err(GrantError::Remote)?;
    let screens = Screencast::with_connection(connection.clone())
        .await
        .map_err(GrantError::Screens)?;
    let session = remote
        .create_session(CreateSessionOptions::default())
        .await
        .map_err(GrantError::Create)?;
    let closing = Closing(Some(Arc::new(session)));
    let lease = Arc::clone(closing.lease());
    let (path, _) = zvariant::to_bytes(Context::new_dbus(LE, 0), lease.as_ref())?
        .deserialize::<OwnedObjectPath>()?;
    let closed = Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        path.clone(),
        "org.freedesktop.portal.Session",
    )
    .await
    .map_err(GrantError::Follow)?
    .receive_signal("Closed")
    .await
    .map_err(GrantError::Follow)?;
    let kinds = remote
        .available_device_types()
        .await
        .map_err(GrantError::Devices)?;
    remote
        .select_devices(
            &lease,
            SelectDevicesOptions::default()
                .set_devices(kinds)
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_ref().map(RestoreToken::as_str)),
        )
        .await
        .and_then(|reply| reply.response())
        .map_err(GrantError::Devices)?;
    choose_displays(&screens, &lease).await?;
    let clipping = if with_clipboard {
        match clipboard(&connection, &lease).await {
            Ok(clipping) => Some(clipping),
            Err(error) => {
                tracing::info!(error = %diagnostics::chain(&error), "the portal shares no clipboard");
                None
            }
        }
    } else {
        None
    };
    let selected = remote
        .start(&lease, None, StartOptions::default())
        .await
        .and_then(|reply| reply.response())
        .map_err(started)?;
    if selected.streams().is_empty() {
        return Err(GrantError::NoDisplay);
    }
    let displays = open_displays(&screens, &lease, &selected).await?;
    let keys = take_keys(&remote, &lease, &selected).await;
    Ok(Granted {
        closing,
        remote,
        path,
        closed,
        displays,
        keys,
        clipboard: clipping.filter(|_| selected.is_clipboard_enabled()),
        token: selected.restore_token().and_then(RestoreToken::new),
    })
}
