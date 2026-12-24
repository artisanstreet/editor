use crate::shared::platform::linux::compositor::{presence::SETTLE, wire::Order};
use ashpd::zbus::{self, Connection, Proxy};
use futures::StreamExt as _;
use tokio::sync::mpsc;

#[derive(Debug, thiserror::Error)]
pub(crate) enum IdleError {
    #[error("connect to the idle monitor of the desktop")]
    Connect(#[source] zbus::Error),
    #[error("watch for activity at the computer")]
    Watch(#[source] zbus::Error),
    #[error("read an activity notice")]
    Notice(#[source] zbus::Error),
}

pub(crate) async fn follow(orders: mpsc::UnboundedSender<Order>) -> Result<(), IdleError> {
    let connection = Connection::session().await.map_err(IdleError::Connect)?;
    let monitor = Proxy::new(
        &connection,
        "org.gnome.Mutter.IdleMonitor",
        "/org/gnome/Mutter/IdleMonitor/Core",
        "org.gnome.Mutter.IdleMonitor",
    )
    .await
    .map_err(IdleError::Connect)?;
    let mut fired = monitor
        .receive_signal("WatchFired")
        .await
        .map_err(IdleError::Watch)?;
    let settle =
        u64::try_from(SETTLE.as_millis()).expect("invariant: the idle time is under a minute");
    let idle: u32 = monitor
        .call("AddIdleWatch", &(settle,))
        .await
        .map_err(IdleError::Watch)?;
    let mut active: u32 = monitor
        .call("AddUserActiveWatch", &())
        .await
        .map_err(IdleError::Watch)?;
    while let Some(message) = fired.next().await {
        let watch: u32 = message.body().deserialize().map_err(IdleError::Notice)?;
        let present = if watch == active {
            true
        } else if watch == idle {
            active = monitor
                .call("AddUserActiveWatch", &())
                .await
                .map_err(IdleError::Watch)?;
            false
        } else {
            continue;
        };
        if orders.send(Order::Activity { present }).is_err() {
            return Ok(());
        }
    }
    Ok(())
}
