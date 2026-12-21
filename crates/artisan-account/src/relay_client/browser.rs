use artisan_runtime::sleep;
use tokio::sync::mpsc;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};

use super::{
    Frame, Inbound, OpenFailure, Outbound, PING_INTERVAL, RELAY_PING, RELAY_PONG, RedialGate,
    RelayClose, ServerFrame, Socket, SocketError,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum SocketCause {
    #[error("WebSocket API rejected the operation: {0}")]
    Dom(String),
    #[error("the browser reported a WebSocket error")]
    Browser,
    #[error("the browser could not schedule the Relay heartbeat")]
    Heartbeat(#[source] artisan_runtime::DeadlineError),
}

fn dom(error: JsValue) -> SocketCause {
    let reason = match error.dyn_into::<js_sys::Error>() {
        Ok(error) => String::from(error.message()),
        Err(other) => other.as_string().unwrap_or_else(|| format!("{other:?}")),
    };
    SocketCause::Dom(reason)
}

enum Incoming {
    Open,
    Text(String),
    Binary(Vec<u8>),
    Closed { code: u16 },
    Error,
}

const NO_STATUS: u16 = 1005;
const ABNORMAL: u16 = 1006;

const fn closed(code: u16) -> SocketError {
    match code {
        NO_STATUS | ABNORMAL => SocketError::PeerClosed,
        code => SocketError::Closed(RelayClose::from_code(code)),
    }
}

struct BrowserSocket {
    socket: WebSocket,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    _open: Closure<dyn FnMut(Event)>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _close: Closure<dyn FnMut(CloseEvent)>,
    _error: Closure<dyn FnMut(Event)>,
}

fn publish<T>(sender: &mpsc::UnboundedSender<T>, event: T) {
    if sender.send(event).is_err() {
        tracing::debug!("the browser Relay socket event arrived after its reader closed");
    }
}

impl BrowserSocket {
    fn new(url: &str) -> Result<Self, SocketCause> {
        let socket = WebSocket::new(url).map_err(dom)?;
        socket.set_binary_type(BinaryType::Arraybuffer);
        let (sender, incoming) = mpsc::unbounded_channel();
        let open: Closure<dyn FnMut(Event)> = Closure::new({
            let sender = sender.clone();
            move |_| publish(&sender, Incoming::Open)
        });
        let message: Closure<dyn FnMut(MessageEvent)> = Closure::new({
            let sender = sender.clone();
            move |event: MessageEvent| {
                let data = event.data();
                let incoming = if let Some(text) = data.as_string() {
                    Incoming::Text(text)
                } else if let Ok(bytes) = data.dyn_into::<js_sys::ArrayBuffer>() {
                    Incoming::Binary(js_sys::Uint8Array::new(&bytes).to_vec())
                } else {
                    Incoming::Error
                };
                publish(&sender, incoming);
            }
        });
        let close: Closure<dyn FnMut(CloseEvent)> = Closure::new({
            let sender = sender.clone();
            move |event: CloseEvent| publish(&sender, Incoming::Closed { code: event.code() })
        });
        let error: Closure<dyn FnMut(Event)> =
            Closure::new(move |_| publish(&sender, Incoming::Error));
        socket.set_onopen(Some(open.as_ref().unchecked_ref()));
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        socket.set_onerror(Some(error.as_ref().unchecked_ref()));
        Ok(Self {
            socket,
            incoming,
            _open: open,
            _message: message,
            _close: close,
            _error: error,
        })
    }

    async fn open(&mut self) -> Result<(), SocketCause> {
        match self.incoming.recv().await {
            Some(Incoming::Open) => Ok(()),
            Some(
                Incoming::Text(_) | Incoming::Binary(_) | Incoming::Closed { .. } | Incoming::Error,
            )
            | None => Err(SocketCause::Browser),
        }
    }

    fn send(&self, outbound: Outbound) -> Result<(), SocketError> {
        let result = match outbound {
            Outbound::Text(text) => self.socket.send_with_str(&text),
            Outbound::Binary(bytes) => self.socket.send_with_u8_array(&bytes),
        };
        result.map_err(dom).map_err(SocketError::Send)
    }

    async fn pump(
        mut self,
        mut outgoing: mpsc::UnboundedReceiver<Outbound>,
        frames: &mpsc::UnboundedSender<Result<Inbound, SocketError>>,
    ) -> Result<(), SocketError> {
        loop {
            let heartbeat = sleep(PING_INTERVAL);
            tokio::pin!(heartbeat);
            loop {
                tokio::select! {
                    tick = &mut heartbeat => {
                        tick.map_err(SocketCause::Heartbeat).map_err(SocketError::Send)?;
                        self.socket.send_with_str(RELAY_PING).map_err(dom).map_err(SocketError::Send)?;
                        break;
                    }
                    item = outgoing.recv() => {
                        let Some(item) = item else { return Ok(()) };
                        self.send(item)?;
                    }
                    event = self.incoming.recv() => {
                        let frame = match event {
                            Some(Incoming::Text(text)) if text == RELAY_PONG => continue,
                            Some(Incoming::Text(text)) => match ServerFrame::read(&text).map_err(SocketError::Control)? {
                                ServerFrame::Presence { .. } => continue,
                                ServerFrame::Error { code, message } => return Err(SocketError::Refused { code, message }),
                                ServerFrame::Challenge { nonce } => Inbound::Challenge { nonce },
                                ServerFrame::Ready { hop, .. } => Inbound::Ready { hop },
                            },
                            Some(Incoming::Binary(bytes)) => Inbound::Frame(Frame::decode(&bytes).map_err(SocketError::Frame)?),
                            Some(Incoming::Open) => continue,
                            Some(Incoming::Error) => return Err(SocketError::Read(SocketCause::Browser)),
                            Some(Incoming::Closed { code }) => return Err(closed(code)),
                            None => return Err(SocketError::PeerClosed),
                        };
                        if frames.send(Ok(frame)).is_err() {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}

impl Drop for BrowserSocket {
    fn drop(&mut self) {
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onclose(None);
        self.socket.set_onerror(None);
        if let Err(error) = self.socket.close() {
            tracing::debug!(error = %dom(error), "the browser Relay socket could not be closed");
        }
    }
}

pub(super) async fn connect_socket(
    url: &str,
    token: CancellationToken,
    gate: RedialGate,
) -> Result<Socket, OpenFailure> {
    let connect = |source| OpenFailure::Connect {
        url: url.to_owned(),
        source,
    };
    let mut socket = BrowserSocket::new(url).map_err(connect)?;
    socket.open().await.map_err(connect)?;
    let (out, outgoing) = mpsc::unbounded_channel();
    let (incoming, frames) = mpsc::unbounded_channel();
    let pump_token = token.clone();
    drop(artisan_runtime::spawn(async move {
        let result = pump_token
            .run_until_cancelled(socket.pump(outgoing, &incoming))
            .await;
        if let Some(Err(error)) = result {
            if let Some(close) = error.relay_close() {
                gate.observe(close);
            }
            publish(&incoming, Err(error));
        }
        pump_token.cancel();
    }));
    Ok(Socket { out, frames, token })
}
