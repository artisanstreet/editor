#![cfg(feature = "tls")]

use std::sync::Arc;
use std::time::Duration;

use artisan_api::ForgePin;
use artisan_api::tls::{
    Identities, Identity, client_config, fingerprint, fingerprint_of, ml_dsa_pin, server_config,
};
use rustls::{ClientConfig, NamedGroup, RootCertStore, ServerConfig, version::TLS13};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, duplex};
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};

fn forge_identities(classical: &Identity) -> Identities {
    Identities {
        classical: classical.clone(),
        ml_dsa: Identity::generate_ml_dsa("forge.test").expect("generate an ML-DSA identity"),
    }
}

fn released_identity(name: &str) -> Identity {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
    let key = EcdsaKeyPair::generate_pkcs8(
        &ECDSA_P256_SHA256_ASN1_SIGNING,
        &ring::rand::SystemRandom::new(),
    )
    .expect("generate a P-256 key the way released versions do");
    let signer = rcgen::KeyPair::try_from(key.as_ref()).expect("read the P-256 key");
    let certificate = rcgen::CertificateParams::new(vec![name.to_owned()])
        .expect("name the certificate")
        .self_signed(&signer)
        .expect("sign the certificate");
    Identity {
        certificate: STANDARD.encode(certificate.der()),
        key: artisan_api::Secret::new(STANDARD.encode(key.as_ref())),
    }
}

async fn certificates(
    client: ClientConfig,
    server: ServerConfig,
) -> std::io::Result<(String, String)> {
    let (client_io, server_io) = duplex(64 * 1024);
    let connector = TlsConnector::from(Arc::new(client));
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let (client, server) = timeout(Duration::from_secs(5), async {
        tokio::try_join!(
            connector.connect(
                "forge.test".try_into().expect("a valid server name"),
                client_io
            ),
            acceptor.accept(server_io)
        )
    })
    .await
    .expect("finish or refuse the TLS handshake")?;
    let presented = |certificates: Option<&[rustls::pki_types::CertificateDer<'_>]>| {
        fingerprint(certificates.expect("the peer shows its certificate")[0].as_ref())
    };
    Ok((
        presented(client.get_ref().1.peer_certificates()),
        presented(server.get_ref().1.peer_certificates()),
    ))
}

#[tokio::test(flavor = "current_thread")]
async fn a_forge_shows_each_editor_the_certificate_it_pinned() {
    let forge = Identities::generate("forge.test").unwrap();
    let editor = Identities::generate("editor.test").unwrap();
    for pin in [
        ForgePin::Classical(fingerprint_of(&forge.classical.certificate).unwrap()),
        ml_dsa_pin(&forge.ml_dsa.certificate).unwrap(),
    ] {
        let own = editor.facing(&pin);
        let (shown_by_forge, shown_by_editor) = certificates(
            client_config(own, &pin).unwrap(),
            server_config(&forge).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(shown_by_forge, pin.digest());
        assert_eq!(shown_by_editor, fingerprint_of(&own.certificate).unwrap());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn an_editor_that_pinned_ml_dsa_refuses_a_classical_or_unknown_certificate() {
    let forge = Identities::generate("forge.test").unwrap();
    let editor = Identities::generate("editor.test").unwrap();
    let classical_as_ml_dsa =
        ForgePin::MlDsa(fingerprint_of(&forge.classical.certificate).unwrap());
    let stranger = Identities::generate("forge.test").unwrap();
    let unknown = ml_dsa_pin(&stranger.ml_dsa.certificate).unwrap();
    for pin in [classical_as_ml_dsa, unknown] {
        certificates(
            client_config(editor.facing(&pin), &pin).unwrap(),
            server_config(&forge).unwrap(),
        )
        .await
        .expect_err("the Editor connects only to the ML-DSA certificate it pinned");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn identities_saved_by_released_versions_still_connect() {
    let forge = forge_identities(&released_identity("forge.test"));
    let editor = released_identity("editor.test");
    let pin = ForgePin::Classical(fingerprint_of(&forge.classical.certificate).unwrap());
    let (_, shown_by_editor) = certificates(
        client_config(&editor, &pin).unwrap(),
        server_config(&forge).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        shown_by_editor,
        fingerprint_of(&editor.certificate).unwrap()
    );
}

#[test]
fn a_pin_keeps_its_kind_when_saved_and_pins_saved_before_ml_dsa_stay_classical() {
    let digest = "ab".repeat(32);
    for pin in [
        ForgePin::Classical(digest.clone()),
        ForgePin::MlDsa(digest.clone()),
    ] {
        let saved = serde_json::to_string(&pin).unwrap();
        assert_eq!(serde_json::from_str::<ForgePin>(&saved).unwrap(), pin);
    }
    assert_eq!(
        serde_json::from_str::<ForgePin>(&format!("\"{digest}\"")).unwrap(),
        ForgePin::Classical(digest)
    );
}

async fn exchange(client: ClientConfig, server: ServerConfig, expected: NamedGroup) {
    let (client_io, server_io) = duplex(8192);
    let connector = TlsConnector::from(Arc::new(client));
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let (client, server) = timeout(Duration::from_secs(5), async {
        tokio::try_join!(
            connector.connect(
                "forge.test".try_into().expect("valid test server name"),
                client_io
            ),
            acceptor.accept(server_io)
        )
    })
    .await
    .expect("complete the TLS handshake")
    .expect("both endpoints accept the negotiated connection");
    let (mut client, mut server) = (client, server);
    for group in [
        client.get_ref().1.negotiated_key_exchange_group(),
        server.get_ref().1.negotiated_key_exchange_group(),
    ] {
        assert_eq!(
            group.map(rustls::crypto::SupportedKxGroup::name),
            Some(expected),
            "both endpoints negotiate the expected key exchange"
        );
    }
    timeout(Duration::from_secs(5), async {
        client
            .write_all(b"paired")
            .await
            .expect("send paired payload");
        let mut request = [0; 6];
        server
            .read_exact(&mut request)
            .await
            .expect("receive paired payload");
        assert_eq!(&request, b"paired", "TLS preserves the application payload");
    })
    .await
    .expect("deliver data over the negotiated connection");
}

#[tokio::test(flavor = "current_thread")]
async fn current_editor_and_forge_exchange_data_over_hybrid_tls() {
    let forge = Identity::generate("forge.test").unwrap();
    let editor = Identity::generate("editor.test").unwrap();
    let pin = fingerprint_of(&forge.certificate).unwrap();
    exchange(
        client_config(&editor, &pin).unwrap(),
        server_config(&forge_identities(&forge)).unwrap(),
        NamedGroup::X25519MLKEM768,
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn current_editor_can_still_connect_to_a_classical_forge() {
    let forge = Identity::generate("forge.test").unwrap();
    let editor = Identity::generate("editor.test").unwrap();
    let pin = fingerprint_of(&forge.certificate).unwrap();
    let server =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![forge.certificate_der().unwrap()],
                forge.key_der().unwrap(),
            )
            .unwrap();
    exchange(
        client_config(&editor, &pin).unwrap(),
        server,
        NamedGroup::X25519,
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn current_forge_can_still_accept_a_classical_editor() {
    let forge = Identity::generate("forge.test").unwrap();
    let editor = Identity::generate("editor.test").unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(forge.certificate_der().unwrap()).unwrap();
    let client =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![editor.certificate_der().unwrap()],
                editor.key_der().unwrap(),
            )
            .unwrap();
    exchange(
        client,
        server_config(&forge_identities(&forge)).unwrap(),
        NamedGroup::X25519,
    )
    .await;
}
