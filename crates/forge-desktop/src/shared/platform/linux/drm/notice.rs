use futures::StreamExt as _;
use std::collections::BTreeMap;
use tokio::sync::{mpsc, watch};
use zbus::zvariant::Value;

const STOP: &str = "stop";
const URGENT: u8 = 2;
const STAY: i32 = 0;

fn body(viewers: usize) -> String {
    if viewers == 1 {
        "1 viewer sees this screen".to_owned()
    } else {
        format!("{viewers} viewers see this screen")
    }
}

async fn show(
    viewers: &mut watch::Receiver<usize>,
    stops: &mpsc::Sender<()>,
) -> Result<(), zbus::Error> {
    let bus = zbus::Connection::session().await?;
    let desk = zbus::Proxy::new(
        &bus,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    let mut chosen = desk.receive_signal("ActionInvoked").await?;
    let mut shown: u32 = 0;
    loop {
        let count = *viewers.borrow_and_update();
        if count > 0 {
            let hints = BTreeMap::from([
                ("urgency", Value::from(URGENT)),
                ("resident", Value::from(true)),
            ]);
            shown = desk
                .call(
                    "Notify",
                    &(
                        "Artisan Remote Desktop",
                        shown,
                        "",
                        "This computer is shared",
                        body(count),
                        [STOP, "Stop"],
                        hints,
                        STAY,
                    ),
                )
                .await?;
        } else if shown != 0 {
            desk.call::<_, _, ()>("CloseNotification", &shown).await?;
            shown = 0;
        }
        tokio::select! {
            changed = viewers.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            signal = chosen.next() => {
                let Some(signal) = signal else { return Ok(()) };
                let (notice, action): (u32, String) = signal.body().deserialize()?;
                if notice == shown && action == STOP && stops.send(()).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct Notice {
    viewers: watch::Sender<usize>,
    stops: mpsc::Receiver<()>,
}

impl Notice {
    pub(super) fn new() -> Self {
        let (viewers, mut seen) = watch::channel(0);
        let (sender, stops) = mpsc::channel(1);
        tokio::spawn(async move {
            if let Err(error) = show(&mut seen, &sender).await {
                tracing::warn!(error = %diagnostics::chain(&error), "show that this computer is shared");
            }
        });
        Self { viewers, stops }
    }

    pub(super) fn share(&self, viewers: usize) {
        self.viewers.send_replace(viewers);
    }

    pub(super) async fn stopped(&mut self) {
        if self.stops.recv().await.is_none() {
            std::future::pending::<()>().await;
        }
    }
}
