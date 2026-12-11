use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

pub const CLOUDFLARE_STUN: &str = "stun.cloudflare.com:3478";

const MAGIC_COOKIE: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const MAPPED_ADDRESS: u16 = 0x0001;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;
const HEADER: usize = 20;

pub(crate) type TransactionId = [u8; 12];

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum StunDecodeError {
    #[error("a STUN answer of {bytes} bytes is shorter than its header")]
    Short { bytes: usize },
    #[error("the STUN answer is message type {kind:#06x}, not a binding success")]
    NotSuccess { kind: u16 },
    #[error("the STUN answer lacks the magic cookie")]
    NoCookie,
    #[error("the STUN answer belongs to another transaction")]
    OtherTransaction,
    #[error("the STUN answer says it carries {declared} attribute bytes but has {present}")]
    Truncated { declared: usize, present: usize },
    #[error("the STUN answer carries no mapped address")]
    NoAddress,
}

#[must_use]
pub(crate) fn binding_request(transaction: &TransactionId) -> [u8; HEADER] {
    let mut request = [0_u8; HEADER];
    request[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    request[4..8].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
    request[8..20].copy_from_slice(transaction);
    request
}

pub(crate) fn mapped_address(
    answer: &[u8],
    transaction: &TransactionId,
) -> Result<SocketAddr, StunDecodeError> {
    let header = answer
        .get(..HEADER)
        .ok_or(StunDecodeError::Short { bytes: answer.len() })?;
    let kind = u16::from_be_bytes([header[0], header[1]]);
    if kind != BINDING_SUCCESS {
        return Err(StunDecodeError::NotSuccess { kind });
    }
    if header[4..8] != MAGIC_COOKIE.to_be_bytes() {
        return Err(StunDecodeError::NoCookie);
    }
    if header[8..20] != transaction[..] {
        return Err(StunDecodeError::OtherTransaction);
    }
    let declared = usize::from(u16::from_be_bytes([header[2], header[3]]));
    let attributes = answer
        .get(HEADER..HEADER + declared)
        .ok_or(StunDecodeError::Truncated {
            declared,
            present: answer.len() - HEADER,
        })?;
    let mut xored = None;
    let mut plain = None;
    let mut rest = attributes;
    while let [t0, t1, l0, l1, tail @ ..] = rest {
        let kind = u16::from_be_bytes([*t0, *t1]);
        let length = usize::from(u16::from_be_bytes([*l0, *l1]));
        let Some(value) = tail.get(..length) else {
            break;
        };
        match kind {
            XOR_MAPPED_ADDRESS => xored = address(value, Some(transaction)),
            MAPPED_ADDRESS => plain = address(value, None),
            _ => {}
        }
        rest = tail.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    xored.or(plain).ok_or(StunDecodeError::NoAddress)
}

fn address(value: &[u8], xor: Option<&TransactionId>) -> Option<SocketAddr> {
    let cookie = MAGIC_COOKIE.to_be_bytes();
    let mut mask = [0_u8; 16];
    mask[..4].copy_from_slice(&cookie);
    if let Some(transaction) = xor {
        mask[4..].copy_from_slice(transaction);
    }
    let unmask = |bytes: &[u8]| -> Vec<u8> {
        bytes
            .iter()
            .zip(mask)
            .map(|(byte, key)| match xor {
                Some(_) => byte ^ key,
                None => *byte,
            })
            .collect()
    };
    match value {
        [_, family, p0, p1, rest @ ..] => {
            let port = u16::from_be_bytes([*p0, *p1]);
            let port = match xor {
                Some(_) => port ^ u16::from_be_bytes([cookie[0], cookie[1]]),
                None => port,
            };
            let ip = match (family, rest.len()) {
                (0x01, 4) => {
                    let octets: [u8; 4] = unmask(rest).try_into().ok()?;
                    IpAddr::V4(Ipv4Addr::from(octets))
                }
                (0x02, 16) => {
                    let octets: [u8; 16] = unmask(rest).try_into().ok()?;
                    IpAddr::V6(Ipv6Addr::from(octets))
                }
                _ => return None,
            };
            Some(SocketAddr::new(ip, port))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "../tests/account/stun.rs"]
mod tests;
