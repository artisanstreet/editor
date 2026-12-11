pub use artisan_account::endpoint::{Endpoint, EndpointKind};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

pub const DIRECT_PORT: u16 = 47_910;
const MAX_ENDPOINTS: usize = 16;
const SCAN_INTERVAL: Duration = Duration::from_secs(30);

const VIRTUAL_LINKS: [&str; 12] = [
    "docker",
    "br-",
    "veth",
    "virbr",
    "vethernet",
    "lxc",
    "lxd",
    "cni",
    "flannel",
    "podman",
    "vmnet",
    "vboxnet",
];
const OVERLAY_LINKS: [&str; 6] = ["tailscale", "utun", "wg", "zt", "nebula", "wt0"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Interface {
    name: String,
    address: IpAddr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stack {
    Dual,
    V4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Virtual,
    Overlay,
    Physical,
}

#[must_use]
fn classify(interfaces: &[Interface], stack: Stack, port: u16) -> Vec<Endpoint> {
    interfaces
        .iter()
        .filter_map(|interface| {
            let kind = match (interface.address, stack) {
                (IpAddr::V4(address), _) => v4_kind(link(&interface.name), address),
                (IpAddr::V6(address), Stack::Dual) => v6_kind(link(&interface.name), address),
                (IpAddr::V6(_), Stack::V4) => None,
            }?;
            Some(Endpoint {
                kind,
                address: interface.address,
                port,
            })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(MAX_ENDPOINTS)
        .collect()
}

fn link(name: &str) -> Link {
    let name = name.to_ascii_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    match () {
        () if starts(&VIRTUAL_LINKS) => Link::Virtual,
        () if starts(&OVERLAY_LINKS) => Link::Overlay,
        () => Link::Physical,
    }
}

fn v4_kind(link: Link, address: Ipv4Addr) -> Option<EndpointKind> {
    let unroutable = address.is_loopback()
        || address.is_unspecified()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || address.is_documentation();
    let shared = address.octets()[0] == 100 && address.octets()[1] & 0xc0 == 64;
    match link {
        _ if unroutable => None,
        Link::Virtual => None,
        Link::Overlay => Some(EndpointKind::Overlay),
        Link::Physical if shared => Some(EndpointKind::Overlay),
        Link::Physical if address.is_private() => Some(EndpointKind::Lan),
        Link::Physical => Some(EndpointKind::Public),
    }
}

fn v6_kind(link: Link, address: Ipv6Addr) -> Option<EndpointKind> {
    let segments = address.segments();
    let unroutable = address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || address.is_unicast_link_local();
    let tailnet = segments[0] == 0xfd7a && segments[1] == 0x115c && segments[2] == 0xa1e0;
    let fly = segments[0] == 0xfdaa;
    let unique_local = address.is_unique_local();
    let global = segments[0] & 0xe000 == 0x2000;
    match link {
        _ if unroutable => None,
        Link::Overlay => Some(EndpointKind::Overlay),
        Link::Physical if tailnet || fly => Some(EndpointKind::Overlay),
        Link::Physical if unique_local => Some(EndpointKind::Lan),
        Link::Physical if global => Some(EndpointKind::Public),
        Link::Virtual | Link::Physical => None,
    }
}

#[derive(Debug, thiserror::Error)]
enum PublishError {
    #[error("list the network interfaces of machine {machine}")]
    Interfaces {
        machine: String,
        #[source]
        source: std::io::Error,
    },
    #[error("publish {count} direct endpoints of machine {machine}")]
    Publish {
        machine: String,
        count: usize,
        #[source]
        source: crate::core::CoreCallError,
    },
}

fn interfaces(machine: &str) -> Result<Vec<Interface>, PublishError> {
    let found = if_addrs::get_if_addrs().map_err(|source| PublishError::Interfaces {
        machine: machine.to_owned(),
        source,
    })?;
    Ok(found
        .into_iter()
        .map(|interface| {
            let address = interface.ip();
            Interface {
                name: interface.name,
                address,
            }
        })
        .collect())
}

pub(crate) struct Publisher {
    pub(crate) core: crate::core::CoreClient,
    pub(crate) machine: String,
    pub(crate) secret: [u8; 32],
    pub(crate) stack: Stack,
    pub(crate) port: u16,
}

impl Publisher {
    pub(crate) async fn run(self, shutdown: tokio_util::sync::CancellationToken) {
        let mut published: Option<Vec<Endpoint>> = None;
        let mut failing = false;
        let mut ticks = tokio::time::interval(SCAN_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                _ = ticks.tick() => {},
            }
            match self.turn(published.as_deref()).await {
                Ok(Some(endpoints)) => {
                    tracing::info!(
                        machine = %self.machine,
                        count = endpoints.len(),
                        "published direct endpoints"
                    );
                    published = Some(endpoints);
                    failing = false;
                }
                Ok(None) => {}
                Err(error) if failing => {
                    tracing::debug!(
                        error = diagnostics::chain(&error),
                        "direct endpoints unpublished"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        error = diagnostics::chain(&error),
                        "direct endpoints unpublished"
                    );
                    failing = true;
                }
            }
        }
    }

    async fn turn(
        &self,
        published: Option<&[Endpoint]>,
    ) -> Result<Option<Vec<Endpoint>>, PublishError> {
        let endpoints = classify(&interfaces(&self.machine)?, self.stack, self.port);
        if published == Some(endpoints.as_slice()) {
            return Ok(None);
        }
        self.core
            .publish_endpoints(&self.machine, &self.secret, &endpoints)
            .await
            .map_err(|source| PublishError::Publish {
                machine: self.machine.clone(),
                count: endpoints.len(),
                source,
            })?;
        Ok(Some(endpoints))
    }
}

#[cfg(test)]
#[path = "../tests/endpoints/unit.rs"]
mod tests;
