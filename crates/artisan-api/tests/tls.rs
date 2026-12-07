#![cfg(feature = "tls")]

use std::sync::Arc;
use std::time::Duration;

use artisan_api::tls::{Identity, client_config, fingerprint_of, server_config};
use rustls::{ClientConfig, NamedGroup, RootCertStore, ServerConfig, version::TLS13};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, duplex};
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};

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
        server_config(&forge).unwrap(),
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
    exchange(client, server_config(&forge).unwrap(), NamedGroup::X25519).await;
}
