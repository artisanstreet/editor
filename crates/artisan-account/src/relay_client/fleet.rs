use super::{
    Inbound, OpenFailure, Outbound, RedialGate, RelayClose, Socket, SocketError, Writer,
    begin_socket, control,
};
use crate::Frame;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const HANDOFF: Duration = Duration::from_secs(2);

#[derive(Serialize)]
#[serde(tag = "_tag")]
enum Request<'a> {
    Open {
        route: NonZeroU32,
        machine: &'a str,
        ticket: &'a str,
    },
    Authenticate {
        route: NonZeroU32,
        sig: &'a str,
    },
    Close {
        route: NonZeroU32,
    },
}

impl Request<'_> {
    fn encode(&self) -> Result<Outbound, SocketError> {
        serde_json::to_string(self)
            .map(Outbound::Text)
            .map_err(SocketError::Encode)
    }
}

#[derive(Deserialize)]
#[serde(tag = "_tag")]
enum Reply {
    Control { route: NonZeroU32, text: String },
    Closed { route: NonZeroU32, code: u16 },
}

#[derive(Debug)]
struct Reader {
    frames: mpsc::Sender<Result<Inbound, SocketError>>,
    token: CancellationToken,
    gate: RedialGate,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

#[derive(Debug, Default)]
pub(super) struct Router(Mutex<BTreeMap<NonZeroU32, Reader>>);

impl Router {
    fn readers(&self) -> std::sync::MutexGuard<'_, BTreeMap<NonZeroU32, Reader>> {
        self.0
            .lock()
            .expect("invariant: no panics during fleet routing")
    }

    fn route(&self, route: NonZeroU32, frame: Result<Inbound, SocketError>) {
        let readers = self.readers();
        if let Some(reader) = readers.get(&route) {
            let terminal = frame.is_err();
            if let Err(error) = &frame {
                reader.gate.observe_failure(error);
            }
            if reader.frames.try_send(frame).is_err() || terminal {
                reader.token.cancel();
            }
        }
    }

    pub(super) fn text(&self, text: &str) -> Result<(), SocketError> {
        match serde_json::from_str(text).map_err(SocketError::Control)? {
            Reply::Control { route, text } => {
                if let Some(frame) = control(&text, true).transpose() {
                    self.route(route, frame);
                }
            }
            Reply::Closed { route, code } => {
                self.route(route, Err(SocketError::Closed(RelayClose::from_code(code))));
            }
        }
        Ok(())
    }

    pub(super) fn binary(&self, bytes: &[u8]) -> Result<(), SocketError> {
        let (prefix, frame) = bytes.split_first_chunk::<4>().ok_or(SocketError::Route)?;
        let route = NonZeroU32::new(u32::from_be_bytes(*prefix)).ok_or(SocketError::Route)?;
        self.route(
            route,
            Frame::decode(frame)
                .map(Inbound::Frame)
                .map_err(SocketError::Frame),
        );
        Ok(())
    }

    pub(super) fn end(&self, error: SocketError) {
        let error = Arc::new(error);
        let readers = std::mem::take(&mut *self.readers());
        for reader in readers.into_values() {
            reader.gate.observe_failure(&error);
            if reader
                .frames
                .try_send(Err(SocketError::Fleet(Arc::clone(&error))))
                .is_err()
            {
                tracing::debug!("a fleet reader left before the connection closed");
            }
        }
    }
}

#[derive(Debug)]
struct Link {
    url: String,
    router: Arc<Router>,
    out: mpsc::Sender<Outbound>,
    token: CancellationToken,
}

impl Link {
    async fn open(url: &str, token: CancellationToken) -> Result<Arc<Self>, OpenFailure> {
        let router = Arc::new(Router::default());
        let out = begin_socket(
            url,
            token.clone(),
            super::Incoming::Fleet(Arc::clone(&router)),
        )
        .await?;
        Ok(Arc::new(Self {
            url: url.to_owned(),
            router,
            out,
            token,
        }))
    }

    async fn release(&self, route: NonZeroU32, parent: &CancellationToken) {
        let (removed, last) = {
            let mut readers = self.router.readers();
            (readers.remove(&route), readers.is_empty())
        };
        if removed.is_some()
            && let Err(error) = (Request::Close { route })
                .encode()
                .and_then(|packet| super::enqueue(&self.out, packet))
        {
            tracing::debug!(%route, %error, "could not release a Relay route");
            self.router.end(error);
            self.token.cancel();
        }
        if last && removed.is_some() {
            tokio::select! {
                biased;
                () = parent.cancelled() => {}
                () = self.token.cancelled() => {}
                elapsed = artisan_runtime::sleep(HANDOFF) => {
                    if let Err(error) = elapsed {
                        tracing::warn!(%route, %error, "could not keep the idle Relay socket for a replacement route");
                    }
                }
            }
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

#[derive(Debug)]
pub(super) struct Channel {
    link: Weak<Link>,
    route: NonZeroU32,
}

impl Channel {
    fn link(&self) -> Result<Arc<Link>, SocketError> {
        self.link
            .upgrade()
            .filter(|link| !link.token.is_cancelled())
            .ok_or(SocketError::Ended)
    }

    pub(super) fn authenticate(&self, sig: &str) -> Result<(), SocketError> {
        super::enqueue(
            &self.link()?.out,
            Request::Authenticate {
                route: self.route,
                sig,
            }
            .encode()?,
        )
    }

    pub(super) fn send(&self, bytes: &[u8]) -> Result<(), SocketError> {
        let mut packet = Vec::with_capacity(4 + bytes.len());
        packet.extend_from_slice(&self.route.get().to_be_bytes());
        packet.extend_from_slice(bytes);
        super::enqueue(&self.link()?.out, Outbound::Binary(packet))
    }
}

#[derive(Debug, Default)]
enum Connection {
    #[default]
    Idle,
    Connected {
        link: Weak<Link>,
        next: NonZeroU32,
    },
    Failed {
        at: web_time::Instant,
        url: String,
        error: Arc<OpenFailure>,
    },
}

#[derive(Debug, Default)]
struct Network {
    connection: tokio::sync::Mutex<Connection>,
    stop: CancellationToken,
}

#[derive(Clone, Debug)]
pub struct Fleet(Arc<Mutex<Option<Arc<Network>>>>);

impl Default for Fleet {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Some(Arc::new(Network::default())))))
    }
}

impl Fleet {
    fn network(&self) -> std::sync::MutexGuard<'_, Option<Arc<Network>>> {
        self.0
            .lock()
            .expect("invariant: replacing a Relay network never panics")
    }

    pub fn suspend(&self) {
        let previous = self.network().take();
        if let Some(network) = previous {
            network.stop.cancel();
        }
    }

    pub fn resume(&self) {
        self.network()
            .get_or_insert_with(|| Arc::new(Network::default()));
    }

    pub(super) async fn open(
        &self,
        url: &str,
        machine: &str,
        ticket: &str,
        token: CancellationToken,
        gate: RedialGate,
    ) -> Result<Socket, OpenFailure> {
        let network = self
            .network()
            .clone()
            .ok_or(OpenFailure::Socket(SocketError::Ended))?;
        network
            .stop
            .run_until_cancelled(network.open(url, machine, ticket, token, gate))
            .await
            .ok_or(OpenFailure::Socket(SocketError::Ended))?
    }
}

impl Network {
    async fn open(
        &self,
        url: &str,
        machine: &str,
        ticket: &str,
        parent: CancellationToken,
        gate: RedialGate,
    ) -> Result<Socket, OpenFailure> {
        let token = parent.child_token();
        let mut connection = self.connection.lock().await;
        let available = match &*connection {
            Connection::Connected { link, next } => link
                .upgrade()
                .filter(|link| {
                    link.url == url && !link.token.is_cancelled() && !link.out.is_closed()
                })
                .map(|link| (link, *next)),
            Connection::Failed {
                at,
                url: failed,
                error,
            } if failed == url && at.elapsed() < Duration::from_secs(1) => {
                return Err(OpenFailure::Fleet(Arc::clone(error)));
            }
            Connection::Idle | Connection::Failed { .. } => None,
        };
        let (link, route) = match available {
            Some(pair) => pair,
            None => match Link::open(url, self.stop.child_token()).await {
                Ok(link) => (link, NonZeroU32::MIN),
                Err(error) => {
                    let error = Arc::new(error);
                    *connection = Connection::Failed {
                        at: web_time::Instant::now(),
                        url: url.to_owned(),
                        error: Arc::clone(&error),
                    };
                    return Err(OpenFailure::Fleet(error));
                }
            },
        };
        *connection = match route.checked_add(1) {
            Some(next) => Connection::Connected {
                link: Arc::downgrade(&link),
                next,
            },
            None => Connection::Idle,
        };
        let packet = Request::Open {
            route,
            machine,
            ticket,
        }
        .encode()
        .map_err(OpenFailure::Socket)?;
        let (incoming, frames) = mpsc::channel(super::INBOX);
        link.router.readers().insert(
            route,
            Reader {
                frames: incoming,
                token: token.clone(),
                gate,
            },
        );
        if link.token.is_cancelled() {
            link.router.readers().remove(&route);
            return Err(OpenFailure::Socket(SocketError::Ended));
        }
        if let Err(error) = super::enqueue(&link.out, packet) {
            link.router.readers().remove(&route);
            return Err(OpenFailure::Socket(error));
        }
        drop(connection);
        let weak = Arc::downgrade(&link);
        let cancelled = token.clone();
        let cleanup = async move {
            tokio::select! {
                biased;
                () = link.token.cancelled() => { link.router.readers().remove(&route); }
                () = cancelled.cancelled() => link.release(route, &parent).await,
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        drop(tokio::spawn(cleanup));
        #[cfg(target_arch = "wasm32")]
        drop(artisan_runtime::spawn(cleanup));
        Ok(Socket {
            out: Writer::Shared(Channel { link: weak, route }),
            frames,
            token,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../../tests/relay_client/fleet.rs"]
mod tests;
