use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures::{SinkExt as _, StreamExt as _};
use ring::rand::SystemRandom;
use ring::{aead, agreement, digest, hkdf, hmac, pbkdf2, signature};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub struct ExtensionStandIn {
    socket: Ws,
    to_forge: Sealed,
    from_forge: Sealed,
    pub id: String,
}

impl std::fmt::Debug for ExtensionStandIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtensionStandIn")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

struct Sealed {
    key: aead::LessSafeKey,
    frame: u64,
}

impl Sealed {
    fn new(prk: &hkdf::Prk, direction: &'static [u8]) -> Self {
        let info = [direction];
        let key = prk
            .expand(&info, &aead::AES_256_GCM)
            .expect("expand a session key");
        Self {
            key: aead::LessSafeKey::new(key.into()),
            frame: 0,
        }
    }

    fn nonce(&mut self) -> aead::Nonce {
        let mut bytes = [0_u8; aead::NONCE_LEN];
        bytes[aead::NONCE_LEN - 8..].copy_from_slice(&self.frame.to_be_bytes());
        self.frame += 1;
        aead::Nonce::assume_unique_for_key(bytes)
    }
}

fn transcript(label: &str, fields: &[&[u8]]) -> digest::Digest {
    let mut context = digest::Context::new(&digest::SHA256);
    for field in std::iter::once(label.as_bytes()).chain(fields.iter().copied()) {
        let length = u32::try_from(field.len()).expect("a short transcript field");
        context.update(&length.to_be_bytes());
        context.update(field);
    }
    context.finish()
}

fn decoded(value: &Value) -> Vec<u8> {
    URL_SAFE_NO_PAD
        .decode(value.as_str().expect("a base64url string"))
        .expect("decode base64url")
}

fn code_key(code: &str) -> hmac::Key {
    let normalised: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .collect();
    let mut key = [0_u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(200_000).expect("a positive round count"),
        b"artisan-browser/pair",
        normalised.as_bytes(),
        &mut key,
    );
    hmac::Key::new(hmac::HMAC_SHA256, &key)
}

async fn next_message(socket: &mut Ws) -> Message {
    crate::wait::within("a frame from Forge", crate::wait::LIVENESS, async {
        loop {
            let message = socket
                .next()
                .await
                .expect("Forge closed the browser's socket")
                .expect("read the browser's socket");
            if matches!(message, Message::Text(_) | Message::Binary(_)) {
                return message;
            }
        }
    })
    .await
}

impl ExtensionStandIn {
    pub async fn pair(address: &str, code: &str, name: &str) -> Self {
        let mut request = format!("ws://{address}/")
            .into_client_request()
            .expect("build the extension's request");
        request.headers_mut().insert(
            "origin",
            "chrome-extension://abcdefghijklmnop"
                .parse()
                .expect("an origin header"),
        );
        let (mut socket, _response) = tokio_tungstenite::connect_async(request)
            .await
            .expect("connect to Forge's browser listener");

        let random = SystemRandom::new();
        let algorithm = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
        let pkcs8 = signature::EcdsaKeyPair::generate_pkcs8(algorithm, &random)
            .expect("generate the browser's identity");
        let pair = signature::EcdsaKeyPair::from_pkcs8(algorithm, pkcs8.as_ref(), &random)
            .expect("read the browser's identity");
        let identity = signature::KeyPair::public_key(&pair).as_ref();
        let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &random)
            .expect("generate a key share");
        let public = private.compute_public_key().expect("compute a key share");
        let proof = hmac::sign(
            &code_key(code),
            transcript("artisan-browser/2 pair", &[public.as_ref(), identity]).as_ref(),
        );
        let introduction = json!({
            "type": "pair",
            "protocol": 2,
            "share": URL_SAFE_NO_PAD.encode(public.as_ref()),
            "identity": URL_SAFE_NO_PAD.encode(identity),
            "code_proof": URL_SAFE_NO_PAD.encode(proof.as_ref()),
            "name": name,
            "product": "Helium 138",
            "replaces": null,
        });
        socket
            .send(Message::text(introduction.to_string()))
            .await
            .expect("introduce the browser");
        let Message::Text(reply) = next_message(&mut socket).await else {
            panic!("Forge sealed its pairing reply");
        };
        let reply: Value = serde_json::from_str(&reply).expect("decode Forge's pairing reply");
        assert_eq!(reply["type"], "paired", "{reply}");
        let id = reply["browser"].as_str().expect("a browser id").to_owned();
        let forge_share = decoded(&reply["share"]);
        let agreed = transcript(
            "artisan-browser/2 paired",
            &[
                public.as_ref(),
                identity,
                id.as_bytes(),
                &decoded(&reply["forge"]),
                &forge_share,
            ],
        );
        let prk = agreement::agree_ephemeral(
            private,
            &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, forge_share),
            |secret| hkdf::Salt::new(hkdf::HKDF_SHA256, agreed.as_ref()).extract(secret),
        )
        .expect("agree on a session");
        let mut paired = Self {
            socket,
            to_forge: Sealed::new(&prk, b"artisan-browser/2 browser to forge"),
            from_forge: Sealed::new(&prk, b"artisan-browser/2 forge to browser"),
            id,
        };
        let welcome = paired.hear().await;
        assert_eq!(welcome["type"], "welcome", "{welcome}");
        paired
    }

    pub async fn hear(&mut self) -> Value {
        let Message::Binary(sealed) = next_message(&mut self.socket).await else {
            panic!("Forge sent an unsealed frame after pairing");
        };
        let mut sealed = sealed.to_vec();
        let nonce = self.from_forge.nonce();
        let opened = self
            .from_forge
            .key
            .open_in_place(nonce, aead::Aad::empty(), &mut sealed)
            .expect("open Forge's frame");
        serde_json::from_slice(opened).expect("decode Forge's frame")
    }

    pub async fn say(&mut self, frame: Value) {
        let mut sealed = frame.to_string().into_bytes();
        let nonce = self.to_forge.nonce();
        self.to_forge
            .key
            .seal_in_place_append_tag(nonce, aead::Aad::empty(), &mut sealed)
            .expect("seal the browser's frame");
        self.socket
            .send(Message::binary(sealed))
            .await
            .expect("send the browser's frame");
    }
}
