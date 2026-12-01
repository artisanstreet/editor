use artisan_api::{BrowserId, Timestamp};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LIFETIME_MS: Timestamp = 10 * 60 * 1000;
const CODES_HELD: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pairing {
    pub(crate) id: BrowserId,
    pub(crate) name: String,
    key_digest: String,
    pub(crate) paired_at: Timestamp,
    pub(crate) last_seen: Timestamp,
}

pub(crate) struct Proofs {
    pub(crate) forge: String,
    browser: String,
}

impl Proofs {
    pub(crate) fn accepts(&self, given: &str) -> bool {
        same(given, &self.browser)
    }
}

fn same(given: &str, expected: &str) -> bool {
    given.len() == expected.len()
        && given
            .bytes()
            .zip(expected.bytes())
            .fold(0_u8, |differs, (a, b)| differs | (a ^ b))
            == 0
}

impl Pairing {
    pub(crate) fn proofs(&self, browser_nonce: &str, forge_nonce: &str) -> Proofs {
        Proofs {
            forge: proof("forge", &self.key_digest, browser_nonce, forge_nonce),
            browser: proof("browser", &self.key_digest, browser_nonce, forge_nonce),
        }
    }
}

fn proof(role: &str, secret: &str, browser_nonce: &str, forge_nonce: &str) -> String {
    digest(&format!(
        "artisan-browser/{role}\n{secret}\n{browser_nonce}\n{forge_nonce}"
    ))
}

const NONCE_BYTES: usize = 32;

pub(crate) fn new_nonce() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; NONCE_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(crate) fn is_nonce(text: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(text)
        .is_ok_and(|bytes| bytes.len() == NONCE_BYTES)
}

pub(crate) struct Issued {
    pub(crate) pairing: Pairing,
    pub(crate) key: String,
}

fn key_hash(key: &str) -> String {
    digest(key)
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            write!(text, "{byte:02x}").expect("invariant: writing to a String never fails");
            text
        })
}

pub(crate) fn issue(name: &str, now: Timestamp) -> Result<Issued, getrandom::Error> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)?;
    let key = URL_SAFE_NO_PAD.encode(bytes);
    let name = name.trim();
    Ok(Issued {
        pairing: Pairing {
            id: BrowserId::new(),
            name: if name.is_empty() {
                "Browser".to_owned()
            } else {
                name.chars().take(64).collect()
            },
            key_digest: key_hash(&key),
            paired_at: now,
            last_seen: now,
        },
        key,
    })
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

fn digest(text: &str) -> String {
    hex_lower(&Sha256::digest(text.as_bytes()))
}

const CODE_KEY_SALT: &[u8] = b"artisan-browser/pair";
const CODE_KEY_ROUNDS: std::num::NonZeroU32 =
    std::num::NonZeroU32::new(200_000).expect("invariant: the code key takes at least one round");

fn code_key(normalised: &str) -> String {
    let mut key = [0_u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        CODE_KEY_ROUNDS,
        CODE_KEY_SALT,
        normalised.as_bytes(),
        &mut key,
    );
    hex_lower(&key)
}

fn code_proof(code_key: &str, browser_nonce: &str) -> String {
    digest(&format!(
        "artisan-browser/pair\n{code_key}\n{browser_nonce}"
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenCode {
    code_key: String,
    normalised: String,
}

impl OpenCode {
    pub(crate) fn paired_proof(&self, browser_nonce: &str, key: &str) -> String {
        digest(&format!(
            "artisan-browser/paired\n{}\n{browser_nonce}\n{key}",
            self.code_key
        ))
    }
}

fn normalise(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

#[derive(Debug)]
struct Code {
    open: OpenCode,
    expires_at: Timestamp,
}

#[derive(Debug, Default)]
pub(crate) struct Codes {
    open: Vec<Code>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Matched {
    Open(OpenCode),
    Wrong,
    Expired,
}

impl Codes {
    pub(crate) fn hold(&mut self, code: &str, now: Timestamp) -> Timestamp {
        self.open.retain(|held| held.expires_at > now);
        if self.open.len() >= CODES_HELD {
            self.open.remove(0);
        }
        let expires_at = now + CODE_LIFETIME_MS;
        self.open.push(Code {
            open: {
                let normalised = normalise(code);
                OpenCode {
                    code_key: code_key(&normalised),
                    normalised,
                }
            },
            expires_at,
        });
        expires_at
    }

    pub(crate) fn matching(&mut self, browser_nonce: &str, given: &str, now: Timestamp) -> Matched {
        let Some(index) = self
            .open
            .iter()
            .position(|held| same(given, &code_proof(&held.open.code_key, browser_nonce)))
        else {
            return Matched::Wrong;
        };
        if self.open[index].expires_at <= now {
            self.open.remove(index);
            return Matched::Expired;
        }
        Matched::Open(self.open[index].open.clone())
    }

    pub(crate) fn spend(&mut self, code: &OpenCode) {
        self.open
            .retain(|held| held.open.normalised != code.normalised);
    }
}
