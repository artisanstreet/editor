mod broker;
mod command;
mod keys;
mod listener;
mod mcp;
mod pairings;
mod peers;
mod presentation;
mod reply;
mod tools;
mod wire;

pub use broker::{
    Broker, CallError, CodesError, LoadPairingsError, PairCodeError, RemoveBrowserError,
    SavePairingsError,
};
pub use listener::serve;
pub use mcp::{BrowserError, BrowserMcp};
pub use peers::{PeerAnswer, PeerBrowser, PeerCall, PeerCallError, PeerCallId, PeerFailure, Peers};
pub use reply::ReplyShapeError;
pub use wire::{CallId, Failure};

#[must_use]
pub fn address_for(forge: std::net::SocketAddr) -> std::net::SocketAddr {
    std::net::SocketAddr::new(
        std::net::Ipv4Addr::LOCALHOST.into(),
        forge.port().wrapping_add(1),
    )
}

#[cfg(test)]
#[path = "../tests/lib/unit.rs"]
mod tests;
