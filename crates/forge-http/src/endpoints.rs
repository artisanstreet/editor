pub use artisan_account::endpoint::{Endpoint, EndpointKind};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

pub const DIRECT_PORT: u16 = 47_910;
pub const FALLBACK_DIRECT_PORT: u16 = 27_910;
const MAX_ENDPOINTS: usize = 16;
const SCAN_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectPort {
    Primary,
    Fallback,
}

impl DirectPort {
    #[must_use]
    pub const fn number(self) -> u16 {
        match self {
            Self::Primary => DIRECT_PORT,
            Self::Fallback => FALLBACK_DIRECT_PORT,
        }
    }
}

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
const LOOPBACK_LINKS: [&str; 2] = ["lo0", "loopback"];
const WSL_INTEROP: [&str; 2] = [
    "/proc/sys/fs/binfmt_misc/WSLInterop",
    "/proc/sys/fs/binfmt_misc/WSLInterop-late",
];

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
pub(crate) enum Network {
    Host,
    WslNat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Listener {
    stack: Stack,
    network: Network,
    port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Virtual,
    Overlay,
    Physical,
}

#[must_use]
fn classify(interfaces: &[Interface], listener: Listener) -> Vec<Endpoint> {
    interfaces
        .iter()
        .filter_map(|interface| {
            let link = match (link(&interface.name), listener.network) {
                (Link::Physical, Network::WslNat) => Link::Virtual,
                (link, _) => link,
            };
            let kind = match (interface.address, listener.stack) {
                (IpAddr::V4(address), _) => v4_kind(link, address),
                (IpAddr::V6(address), Stack::Dual) => v6_kind(link, address),
                (IpAddr::V6(_), Stack::V4) => None,
            }?;
            Some(Endpoint {
                kind,
                address: interface.address,
                port: listener.port,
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
        () if name == "lo" || starts(&LOOPBACK_LINKS) => Link::Virtual,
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

#[must_use]
fn wsl_network(networking_mode: &str) -> Network {
    match networking_mode.trim() {
        "mirrored" => Network::Host,
        _ => Network::WslNat,
    }
}

async fn detect_network(machine: &str) -> Network {
    if !WSL_INTEROP
        .iter()
        .any(|path| std::path::Path::new(path).exists())
    {
        return Network::Host;
    }
    let mode = tokio::process::Command::new("wslinfo")
        .arg("--networking-mode")
        .output()
        .await;
    match mode {
        Ok(output) if output.status.success() => {
            let network = wsl_network(&String::from_utf8_lossy(&output.stdout));
            tracing::info!(%machine, ?network, "detected WSL networking");
            network
        }
        Ok(output) => {
            tracing::warn!(%machine, status = %output.status, "wslinfo failed; treating WSL as NAT, so only overlay addresses are published");
            Network::WslNat
        }
        Err(error) => {
            tracing::warn!(%machine, %error, "wslinfo is missing; treating WSL as NAT, so only overlay addresses are published");
            Network::WslNat
        }
    }
}

impl Publisher {
    pub(crate) async fn run(self, shutdown: tokio_util::sync::CancellationToken) {
        let listener = Listener {
            stack: self.stack,
            network: detect_network(&self.machine).await,
            port: self.port,
        };
        let mut published: Option<Vec<Endpoint>> = None;
        let mut failing = false;
        let mut ticks = tokio::time::interval(SCAN_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                _ = ticks.tick() => {},
            }
            match self.turn(listener, published.as_deref()).await {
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
        listener: Listener,
        published: Option<&[Endpoint]>,
    ) -> Result<Option<Vec<Endpoint>>, PublishError> {
        let endpoints = classify(&interfaces(&self.machine)?, listener);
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
