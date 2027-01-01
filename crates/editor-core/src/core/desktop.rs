mod canvas;
mod computer;
mod decoder;
mod feed;
mod legacy;
mod outbox;
mod painter;
mod session;

pub use artisan_api::desktop::keys::physical;
pub use canvas::{Patch, Strokes};
pub use computer::{ChangeComputerError, CheckComputerError, Step, ThisComputer};
pub use feed::{Clip, Ended, Feed, Film, Link, News, ProtocolError, Shape, Status};
pub use outbox::{Order, Remote, Wish};

use crate::core::{ForgeClient, runtime::runtime};

#[must_use]
pub fn connect(client: ForgeClient, name: String, wish: Wish) -> (Remote, Feed) {
    let (remote, orders) = outbox::open(client, wish);
    let (feed, publisher) = feed::open();
    drop(runtime().spawn(async move {
        if let Err(ended) = session::run(name, orders, publisher.clone()).await {
            tracing::debug!(error = %diagnostics::chain(&ended), "remote desktop session ended");
            publisher.publish(News::Ended(ended));
        }
    }));
    (remote, feed)
}
