use super::{
    PasskeyPrompt, PromptError,
    bridge::{Bridge, BuildError, LIMIT, Reply, Request},
};
use crate::core::runtime;
use tokio::sync::oneshot;
use web_sys::{
    BroadcastChannel, MessageEvent, Window,
    wasm_bindgen::{JsCast as _, JsValue, closure::Closure},
};

#[derive(Debug, thiserror::Error)]
pub(super) enum PreviewError {
    #[error("could not prepare a passkey request for the local Editor")]
    Prepare(#[from] BuildError),
    #[error("the local Editor could not open a passkey tab")]
    Blocked,
    #[error("the passkey tab failed to {operation} on port {port}")]
    Browser {
        operation: &'static str,
        port: u16,
        #[source]
        source: PromptError,
    },
    #[error("the passkey tab on port {port} did not respond")]
    Timeout {
        port: u16,
        #[source]
        source: artisan_runtime::DeadlineError,
    },
    #[error("the passkey channel on port {port} closed without a response")]
    Closed {
        port: u16,
        #[source]
        source: oneshot::error::RecvError,
    },
}

impl From<PreviewError> for PromptError {
    fn from(error: PreviewError) -> Self {
        Self::System(Box::new(error))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Preview {
    port: u16,
}

struct Connection {
    channel: BroadcastChannel,
    listener: Closure<dyn FnMut(MessageEvent)>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.channel.set_onmessage(None);
        self.channel.close();
    }
}

impl Preview {
    pub(super) fn detect(window: &Window) -> Result<Option<PasskeyPrompt>, PromptError> {
        let location = window.location();
        if location.hostname().map_err(super::browser::rejected)? != "127.0.0.1" {
            return Ok(None);
        }
        let value = location.port().map_err(super::browser::rejected)?;
        match value.parse::<u16>() {
            Ok(port @ 1024..) => Ok(Some(PasskeyPrompt::available(Self { port }))),
            Ok(_) => Ok(Some(PasskeyPrompt::Unsupported)),
            Err(error) => {
                tracing::debug!(%error,"local Editor requires an explicit port");
                Ok(Some(PasskeyPrompt::Unsupported))
            }
        }
    }

    fn error(self, operation: &'static str) -> impl FnOnce(JsValue) -> PreviewError {
        move |reason| PreviewError::Browser {
            operation,
            port: self.port,
            source: super::browser::rejected(reason),
        }
    }

    pub(super) async fn prompt(self, request: Request<'_>) -> Result<Reply, PreviewError> {
        let window = web_sys::window().ok_or(PreviewError::Blocked)?;
        let bridge = Bridge::new(self.port, request)?;
        let channel = BroadcastChannel::new(&format!("artisan-passkey-{}", bridge.token()))
            .map_err(self.error("open the reply channel"))?;
        let (sender, receiver) = oneshot::channel();
        let mut pending = Some(sender);
        let destination = bridge.destination().to_owned();
        let listener = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let Some(data) = event.data().as_string() {
                match bridge.decode(data.as_bytes()) {
                    Ok(answer) => {
                        if let Some(sender) = pending.take()
                            && sender.send(answer).is_err()
                        {
                            tracing::debug!("the passkey operation ended before the reply arrived");
                        }
                    }
                    Err(error) => tracing::debug!(%error, "ignoring an invalid passkey reply"),
                }
            }
        });
        let connection = Connection { channel, listener };
        connection
            .channel
            .set_onmessage(Some(connection.listener.as_ref().unchecked_ref()));
        let tab = window
            .open_with_url_and_target("about:blank", "_blank")
            .map_err(self.error("open a tab"))?
            .ok_or(PreviewError::Blocked)?;
        tab.set_opener(&JsValue::NULL)
            .map_err(self.error("detach the tab"))?;
        tab.location()
            .replace(&destination)
            .map_err(self.error("visit the passkey page"))?;
        let reply = runtime::timeout(LIMIT, receiver)
            .await
            .map_err(|source| PreviewError::Timeout {
                port: self.port,
                source,
            })?
            .map_err(|source| PreviewError::Closed {
                port: self.port,
                source,
            })?;
        if let Err(reason) = connection.channel.post_message(&JsValue::TRUE) {
            let error = self.error("acknowledge the reply")(reason);
            tracing::debug!(error = %diagnostics::chain(&error), "the browser tab could not confirm delivery");
        }
        Ok(reply)
    }
}
