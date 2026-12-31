#[cfg(not(target_arch = "wasm32"))]
use std::net::SocketAddr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, thiserror::Error)]
#[error("{host} has no address on the public internet")]
#[cfg(not(target_arch = "wasm32"))]
struct NoPublicAddress {
    host: String,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct PublicAddresses;

#[cfg(not(target_arch = "wasm32"))]
impl reqwest::dns::Resolve for PublicAddresses {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let public: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|address| is_public(address.ip()))
                .collect();
            if public.is_empty() {
                let refused: Box<dyn std::error::Error + Send + Sync> =
                    Box::new(NoPublicAddress { host });
                return Err(refused);
            }
            let addresses: reqwest::dns::Addrs = Box::new(public.into_iter());
            Ok(addresses)
        })
    }
}

#[must_use]
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => match V6Route::of(address) {
            V6Route::Native => is_public_v6(address),
            V6Route::Embedded(embedded) => is_public_v4(embedded),
            V6Route::Opaque => false,
        },
    }
}

enum V6Route {
    Native,
    Embedded(Ipv4Addr),
    Opaque,
}

impl V6Route {
    fn of(address: Ipv6Addr) -> Self {
        let v4 = |high: u16, low: u16| {
            let [a, b] = high.to_be_bytes();
            let [c, d] = low.to_be_bytes();
            Ipv4Addr::new(a, b, c, d)
        };
        match address.segments() {
            [0, 0, 0, 0, 0, 0xffff | 0, high, last]
            | [0, 0, 0, 0, 0xffff, 0, high, last]
            | [0x0064, 0xff9b, 0, 0, 0, 0, high, last]
            | [0x2002, high, last, ..] => Self::Embedded(v4(high, last)),
            [0x0064, 0xff9b, 0x0001, ..] | [0x2001, 0, ..] => Self::Opaque,
            _ => Self::Native,
        }
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [first, second, third, _] = address.octets();
    !(address.is_unspecified()
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_documentation()
        || address.is_multicast()
        || first == 0
        || first >= 240
        || (first == 100 && (64..128).contains(&second))
        || (first == 192 && second == 0 && third == 0)
        || (first == 198 && (18..20).contains(&second)))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let [first, second, ..] = address.segments();
    !(address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || address.is_unique_local()
        || address.is_unicast_link_local()
        || (first & 0xffc0) == 0xfec0
        || (first == 0x2001 && second == 0x0db8))
}
