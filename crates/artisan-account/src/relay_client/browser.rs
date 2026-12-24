use artisan_runtime::sleep;
use std::{cell::Cell, rc::Rc};
use tokio::sync::mpsc;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};

use super::{
    OpenFailure, Outbound, PING_INTERVAL, RELAY_PING, RELAY_PONG, RelayClose, SocketError,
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

enum Signal {
    Open,
    End(SocketError),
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
    signals: mpsc::Receiver<Signal>,
    awaiting_pong: Rc<Cell<bool>>,
    _open: Closure<dyn FnMut(Event)>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _close: Closure<dyn FnMut(CloseEvent)>,
    _error: Closure<dyn FnMut(Event)>,
}

fn publish(sender: &mpsc::Sender<Signal>, event: Signal) {
    if let Err(error) = sender.try_send(event) {
        tracing::debug!(%error, "the browser Relay socket already ended");
    }
}

fn receive(
    frames: &super::Incoming,
    awaiting_pong: &Cell<bool>,
    data: JsValue,
) -> Result<(), SocketError> {
    if let Some(text) = data.as_string() {
        if text == RELAY_PONG {
            awaiting_pong.set(false);
            Ok(())
        } else {
            frames.text(&text)
        }
    } else if let Ok(bytes) = data.dyn_into::<js_sys::ArrayBuffer>() {
        frames.binary(&js_sys::Uint8Array::new(&bytes).to_vec())
    } else {
        Err(SocketError::Read(SocketCause::Browser))
    }
}

impl BrowserSocket {
    fn new(url: &str, frames: super::Incoming) -> Result<Self, SocketCause> {
        let socket = WebSocket::new(url).map_err(dom)?;
        socket.set_binary_type(BinaryType::Arraybuffer);
        let (sender, signals) = mpsc::channel(2);
        let awaiting_pong = Rc::new(Cell::new(false));
        let open: Closure<dyn FnMut(Event)> = Closure::new({
            let sender = sender.clone();
            move |_| publish(&sender, Signal::Open)
        });
        let message: Closure<dyn FnMut(MessageEvent)> = Closure::new({
            let sender = sender.clone();
            let awaiting_pong = Rc::clone(&awaiting_pong);
            move |event: MessageEvent| {
                if let Err(error) = receive(&frames, &awaiting_pong, event.data()) {
                    publish(&sender, Signal::End(error));
                }
            }
        });
        let close: Closure<dyn FnMut(CloseEvent)> = Closure::new({
            let sender = sender.clone();
            move |event: CloseEvent| publish(&sender, Signal::End(closed(event.code())))
        });
        let error: Closure<dyn FnMut(Event)> = Closure::new(move |_| {
            publish(
                &sender,
                Signal::End(SocketError::Read(SocketCause::Browser)),
            );
        });
        socket.set_onopen(Some(open.as_ref().unchecked_ref()));
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        socket.set_onerror(Some(error.as_ref().unchecked_ref()));
        Ok(Self {
            socket,
            signals,
            awaiting_pong,
            _open: open,
            _message: message,
            _close: close,
            _error: error,
        })
    }

    async fn open(&mut self) -> Result<(), SocketCause> {
        match self.signals.recv().await {
            Some(Signal::Open) => Ok(()),
            Some(Signal::End(error)) => {
                tracing::debug!(%error, "the browser Relay ended before opening");
                Err(SocketCause::Browser)
            }
            None => Err(SocketCause::Browser),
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
        mut outgoing: mpsc::Receiver<Outbound>,
        frames: &super::Incoming,
    ) -> Result<(), SocketError> {
        loop {
            let heartbeat = sleep(PING_INTERVAL);
            tokio::pin!(heartbeat);
            loop {
                tokio::select! {
                    tick = &mut heartbeat => {
                        tick.map_err(SocketCause::Heartbeat).map_err(SocketError::Send)?;
                        if self.awaiting_pong.get() {
                            return Err(SocketError::NoPong { within: PING_INTERVAL });
                        }
                        self.awaiting_pong.set(matches!(frames, super::Incoming::Fleet(_)));
                        self.socket.send_with_str(RELAY_PING).map_err(dom).map_err(SocketError::Send)?;
                        break;
                    }
                    item = outgoing.recv() => {
                        let Some(item) = item else { return Ok(()) };
                        self.send(item)?;
                    }
                    signal = self.signals.recv() => {
                        return Err(match signal {
                            Some(Signal::End(error)) => error,
                            Some(Signal::Open) => unreachable!("invariant: a browser WebSocket opens once"),
                            None => SocketError::PeerClosed,
                        });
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

pub(super) async fn begin_socket(
    url: &str,
    token: CancellationToken,
    incoming: super::Incoming,
) -> Result<mpsc::Sender<Outbound>, OpenFailure> {
    let connect = |source| OpenFailure::Connect {
        url: url.to_owned(),
        source,
    };
    let mut socket = BrowserSocket::new(url, incoming.clone()).map_err(connect)?;
    socket.open().await.map_err(connect)?;
    let (out, outgoing) = mpsc::channel(super::OUTBOX);
    drop(artisan_runtime::spawn(async move {
        let result = token
            .run_until_cancelled(socket.pump(outgoing, &incoming))
            .await;
        if let Some(Err(error)) = result {
            incoming.end(error);
        }
        token.cancel();
    }));
    Ok(out)
}
