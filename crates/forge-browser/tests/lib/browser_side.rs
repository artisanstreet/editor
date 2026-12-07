use crate::keys::{BROWSER_SIGNS, FORGE_SIGNS, Session, Side, Transcript};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::{agreement, hmac, signature};

pub(crate) struct Browser {
    pair: signature::EcdsaKeyPair,
}

impl Browser {
    pub(crate) fn new() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap();
        Self {
            pair: signature::EcdsaKeyPair::from_pkcs8(
                &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
                pkcs8.as_ref(),
                &rng,
            )
            .unwrap(),
        }
    }

    pub(crate) fn identity(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.identity_bytes())
    }

    fn identity_bytes(&self) -> &[u8] {
        signature::KeyPair::public_key(&self.pair).as_ref()
    }
}

pub(crate) struct Share {
    private: agreement::EphemeralPrivateKey,
    public: Vec<u8>,
}

impl Share {
    pub(crate) fn fresh() -> Self {
        let private =
            agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new())
                .unwrap();
        let public = private.compute_public_key().unwrap().as_ref().to_vec();
        Self { private, public }
    }

    pub(crate) fn encoded(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.public)
    }

    fn agree(self, forge_share: &str, transcript: &Transcript) -> Session {
        agreement::agree_ephemeral(
            self.private,
            &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, decoded(forge_share)),
            |secret| Session::derive(secret, transcript, Side::Browser),
        )
        .unwrap()
    }
}

fn decoded(text: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(text).unwrap()
}

fn mac(code_key: &[u8], transcript: &Transcript) -> String {
    URL_SAFE_NO_PAD.encode(hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, code_key),
        transcript.as_bytes(),
    ))
}

pub(crate) fn code_proof(code_key: &[u8], share: &Share, browser: &Browser) -> String {
    code_proof_for(code_key, share, browser.identity_bytes())
}

pub(crate) fn code_proof_for(code_key: &[u8], share: &Share, identity: &[u8]) -> String {
    mac(
        code_key,
        &Transcript::of("artisan-browser/2 pair", &[&share.public, identity]),
    )
}

pub(crate) struct Paired {
    pub(crate) forge: String,
    pub(crate) session: Option<Session>,
}

pub(crate) fn accept_paired(
    code_key: &[u8],
    share: Share,
    browser: &Browser,
    reply: &serde_json::Value,
) -> Paired {
    let id = reply["browser"].as_str().unwrap().to_owned();
    let forge = reply["forge"].as_str().unwrap().to_owned();
    let forge_share = reply["share"].as_str().unwrap();
    let transcript = Transcript::of(
        "artisan-browser/2 paired",
        &[
            &share.public,
            browser.identity_bytes(),
            id.as_bytes(),
            &decoded(&forge),
            &decoded(forge_share),
        ],
    );
    let honest = mac(code_key, &transcript) == reply["proof"].as_str().unwrap();
    Paired {
        forge,
        session: honest.then(|| share.agree(forge_share, &transcript)),
    }
}

pub(crate) struct Answer {
    pub(crate) forge_proved_itself: bool,
    pub(crate) signature: String,
    pub(crate) session: Session,
}

pub(crate) fn answer_challenge(
    browser: &Browser,
    id: &str,
    share: Share,
    forge: &str,
    challenge: &serde_json::Value,
) -> Answer {
    let forge_share = challenge["share"].as_str().unwrap();
    let transcript = Transcript::of(
        "artisan-browser/2 hello",
        &[
            id.as_bytes(),
            browser.identity_bytes(),
            &share.public,
            &decoded(forge),
            &decoded(forge_share),
        ],
    );
    let forge_proved_itself =
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, decoded(forge))
            .verify(
                &[FORGE_SIGNS, transcript.as_bytes()].concat(),
                &decoded(challenge["signature"].as_str().unwrap()),
            )
            .is_ok();
    let signed = browser
        .pair
        .sign(
            &SystemRandom::new(),
            &[BROWSER_SIGNS, transcript.as_bytes()].concat(),
        )
        .unwrap();
    Answer {
        forge_proved_itself,
        signature: URL_SAFE_NO_PAD.encode(signed.as_ref()),
        session: share.agree(forge_share, &transcript),
    }
}
