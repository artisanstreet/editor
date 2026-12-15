use crate::keys::{BrowserIdentity, CodeKey, PairOffer};
use crate::presentation::Presentation;
use artisan_api::{BrowserIcon, BrowserId, Timestamp};
use serde::{Deserialize, Serialize};

const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LIFETIME_MS: Timestamp = 10 * 60 * 1000;
const CODES_HELD: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pairing {
    pub(crate) id: BrowserId,
    pub(crate) name: String,
    #[serde(
        default,
        deserialize_with = "read_icon",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) icon: Option<BrowserIcon>,
    pub(crate) identity: BrowserIdentity,
    pub(crate) paired_at: Timestamp,
    pub(crate) last_seen: Timestamp,
}

fn read_icon<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<BrowserIcon>, D::Error> {
    let data = serde_json::Value::deserialize(input)?;
    match serde_json::from_value(data) {
        Ok(icon) => Ok(icon),
        Err(error) => {
            tracing::warn!(
                "ignored damaged browser artwork: {}",
                diagnostics::chain(&error)
            );
            Ok(None)
        }
    }
}

impl Pairing {
    pub(crate) fn identify(&mut self, found: Option<Presentation>, product: &str) {
        match found {
            Some(Presentation { name, icon }) => {
                self.name = name;
                if icon.is_some() {
                    self.icon = icon;
                }
            }
            None if self.icon.is_none() => self.name = crate::presentation::fallback(product),
            None => {}
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Current(Pairing),
    BeforeDeviceKeys { id: BrowserId },
}

pub(crate) fn parse(text: &str) -> Result<Vec<Pairing>, serde_json::Error> {
    let stored: Vec<Stored> = serde_json::from_str(text)?;
    Ok(stored
        .into_iter()
        .filter_map(|entry| match entry {
            Stored::Current(pairing) => Some(pairing),
            Stored::BeforeDeviceKeys { id } => {
                tracing::info!(browser = %id, "dropped a pairing from before device keys; pair that browser again");
                None
            }
        })
        .collect())
}

pub(crate) fn new_code() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes)?;
    let letter = |byte: &u8| char::from(CODE_ALPHABET[usize::from(byte % 32)]);
    let (first, second) = bytes.split_at(4);
    Ok(format!(
        "{}-{}",
        first.iter().map(letter).collect::<String>(),
        second.iter().map(letter).collect::<String>()
    ))
}

const CODE_KEY_SALT: &[u8] = b"artisan-browser/pair";
const CODE_KEY_ROUNDS: std::num::NonZeroU32 =
    std::num::NonZeroU32::new(200_000).expect("invariant: the code key takes at least one round");

fn normalise(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn code_key(code: &str) -> CodeKey {
    let mut key = [0_u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        CODE_KEY_ROUNDS,
        CODE_KEY_SALT,
        normalise(code).as_bytes(),
        &mut key,
    );
    CodeKey::new(key)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HeldCode {
    code_key: CodeKey,
    expires_at: Timestamp,
}

impl HeldCode {
    pub(crate) fn new(code: &str, now: Timestamp) -> Self {
        Self {
            code_key: code_key(code),
            expires_at: now + CODE_LIFETIME_MS,
        }
    }

    pub(crate) const fn key(&self) -> &CodeKey {
        &self.code_key
    }
}

pub(crate) fn hold(held: &mut Vec<HeldCode>, code: HeldCode, now: Timestamp) -> Timestamp {
    held.retain(|open| open.expires_at > now);
    if held.len() >= CODES_HELD {
        held.remove(0);
    }
    let expires_at = code.expires_at;
    held.push(code);
    expires_at
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Matched {
    Open(HeldCode),
    Wrong,
    Expired,
}

pub(crate) fn matching(
    held: &[HeldCode],
    offer: &PairOffer<'_>,
    given: &str,
    now: Timestamp,
) -> Matched {
    let found = held
        .iter()
        .find(|open| offer.proven_by(&open.code_key, given));
    match found {
        None => Matched::Wrong,
        Some(open) if open.expires_at <= now => Matched::Expired,
        Some(open) => Matched::Open(open.clone()),
    }
}

pub(crate) fn spend(held: &mut Vec<HeldCode>, spent: &HeldCode, now: Timestamp) {
    held.retain(|open| open.code_key != spent.code_key && open.expires_at > now);
}
