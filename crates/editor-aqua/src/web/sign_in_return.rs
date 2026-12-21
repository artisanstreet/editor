use crate::core::mcp_sign_in::{RETURN_CHANNEL, Relayed, Settlement, returned_state};
use crate::core::runtime::{DeadlineError, timeout};
use std::time::Duration;
use tokio::sync::mpsc;
use wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use web_sys::{BroadcastChannel, HtmlCanvasElement, MessageEvent};

const CLAIMED_WITHIN: Duration = Duration::from_mins(1);

pub(super) struct Returned {
    state: String,
    query: String,
}

impl Returned {
    pub(super) fn here() -> Result<Option<Self>, JsValue> {
        let Some(window) = web_sys::window() else {
            return Ok(None);
        };
        let query = window.location().search()?;
        Ok(returned_state(&query).map(|state| Self { state, query }))
    }

    #[expect(
        clippy::future_not_send,
        reason = "The sign-in return channel lives on the browser window"
    )]
    pub(super) async fn hand_over(self, canvas: &HtmlCanvasElement) -> Result<(), JsValue> {
        canvas.set_attribute("data-startup-stage", "sign-in-returning")?;
        let channel = BroadcastChannel::new(RETURN_CHANNEL)?;
        let (sender, mut received) = mpsc::unbounded_channel();
        let listener = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let Some(text) = event.data().as_string()
                && sender.send(text).is_err()
            {
                tracing::debug!("the Editor answered after this page stopped waiting");
            }
        });
        channel.set_onmessage(Some(listener.as_ref().unchecked_ref()));
        channel.post_message(&JsValue::from_str(
            &Relayed::Returned { query: self.query }.encode(),
        ))?;
        let attempt = self.state;
        let settled = timeout(CLAIMED_WITHIN, async {
            loop {
                let text = received.recv().await.expect(
                    "invariant: the listener holding the sender lives as long as this wait",
                );
                match Relayed::decode(&text) {
                    Ok(Relayed::Settled {
                        state: settled,
                        outcome,
                    }) if settled == attempt => break outcome,
                    Ok(Relayed::Settled { .. } | Relayed::Returned { .. }) => {}
                    Err(error) => {
                        tracing::debug!("ignoring an unreadable message between tabs: {error}");
                    }
                }
            }
        })
        .await;
        channel.set_onmessage(None);
        channel.close();
        let stage = match settled {
            Ok(Settlement::SignedIn) => "sign-in-finished",
            Ok(Settlement::Failed) => "sign-in-failed",
            Err(DeadlineError::Elapsed { .. }) => "sign-in-unclaimed",
            Err(
                error @ (DeadlineError::NoWindow { .. }
                | DeadlineError::Schedule { .. }
                | DeadlineError::Closed { .. }),
            ) => {
                tracing::warn!(error = %diagnostics::chain(&error), "waiting for the Editor to finish the sign-in");
                "sign-in-unclaimed"
            }
        };
        canvas.set_attribute("data-startup-stage", stage)
    }
}
