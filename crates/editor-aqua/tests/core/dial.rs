use editor_aqua::core::{Core, EditorFiles, HostConfig, HostId, HostKind, Services};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const ACCOUNT: &str = "acct_dial";
const MACHINE: &str = "mch_dial";
const CORE_URL: &str = "http://127.0.0.1:1";

fn write_files(files: &EditorFiles) {
    let profile = serde_json::json!({
        "account_id": ACCOUNT,
        "email": "dial@example.invalid",
        "display_name": "Dial",
        "totp_enrolled": false,
        "machines": [{
            "id": MACHINE,
            "label": "Local Forge",
            "public_key": {"kty": "OKP", "crv": "Ed25519", "x": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
            "created_at": "2026-01-01T00:00:00.000Z"
        }]
    });
    let account = serde_json::json!({
        "base_url": CORE_URL,
        "session_token": "dial-session",
        "profile": profile,
    });
    std::fs::write(files.dir.join("account.json"), account.to_string())
        .expect("the fixture file is written");
    let hosts = serde_json::json!({
        "hosts": [HostConfig {
            id: HostId(MACHINE.into()),
            name: "Local Forge".into(),
            address: "127.0.0.1:1".into(),
            fingerprint: "0".repeat(64),
            kind: HostKind::Local,
        }],
        "last": MACHINE,
    });
    std::fs::write(files.dir.join("hosts.json"), hosts.to_string())
        .expect("the fixture file is written");
}

#[test]
fn saved_local_forge_is_dialed_while_the_binding_read_is_pending() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    write_files(&files);
    let (release, blocked) = mpsc::channel::<()>();
    let blocked = Mutex::new(blocked);
    let services = Services::new(
        CORE_URL,
        editor_aqua::core::Ae::new(test_support::editor::account::ScriptedAe::new(move |_| {
            let released = blocked.lock().unwrap().recv();
            match released {
                Ok(()) | Err(mpsc::RecvError) => {}
            }
            Err(editor_aqua::core::ae::AeError::Failed {
                command: "account status".to_owned(),
                detail: "released".to_owned(),
            })
        })),
        editor_aqua::core::RelayRoute::Off,
        editor_aqua::core::Clock::system(),
        editor_aqua::core::Wsl::new(test_support::editor::wsl::RecordedWsl),
    );
    let core = Core::with_services(files, services).unwrap();
    let id = HostId(MACHINE.into());
    assert!(
        core.host(&id).is_some(),
        "a saved local Forge attaches synchronously before any async drain"
    );
    assert!(
        core.account().reading_local_forge(),
        "the binding read should still be pending"
    );
    drop(release);
}

#[test]
fn startup_prefetch_hydrates_a_saved_local_forge_in_one_state_request() {
    use axum::routing::get;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let state_hits = std::sync::Arc::new(AtomicUsize::new(0));
    let hits = std::sync::Arc::clone(&state_hits);
    let router = axum::Router::new()
        .route(
            "/state",
            get(move || {
                let hits = std::sync::Arc::clone(&hits);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let mut state = test_support::editor::forge::empty_state();
                    state.head = 9;
                    axum::Json(state)
                }
            }),
        )
        .route(
            "/events",
            get(|| async {
                test_support::http::event_stream([], test_support::http::StreamEnd::Hang)
            }),
        );
    let forge = editor_aqua::core::runtime::runtime()
        .block_on(test_support::editor::forge::TlsServer::serve(router));
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let _identity = files.identity().unwrap();
    let profile = serde_json::json!({
        "account_id": ACCOUNT,
        "email": "dial@example.invalid",
        "display_name": "Dial",
        "totp_enrolled": false,
        "machines": [{
            "id": MACHINE,
            "label": "Local Forge",
            "public_key": {"kty": "OKP", "crv": "Ed25519", "x": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
            "created_at": "2026-01-01T00:00:00.000Z"
        }]
    });
    let account = serde_json::json!({
        "base_url": CORE_URL,
        "session_token": "dial-session",
        "profile": profile,
    });
    std::fs::write(files.dir.join("account.json"), account.to_string()).unwrap();
    let hosts = serde_json::json!({
        "hosts": [HostConfig {
            id: HostId(MACHINE.into()),
            name: "Local Forge".into(),
            address: forge.address().to_owned(),
            fingerprint: forge.fingerprint().to_owned(),
            kind: HostKind::Local,
        }],
        "last": MACHINE,
    });
    std::fs::write(files.dir.join("hosts.json"), hosts.to_string()).unwrap();

    let prefetch = editor_aqua::core::StartupPrefetch::start(files.clone());
    test_support::wait::wait_until(
        "startup prefetch requests /state before Core::init runs",
        Duration::from_secs(10),
        || state_hits.load(Ordering::SeqCst) == 1,
    );

    let services = Services::new(
        CORE_URL,
        editor_aqua::core::Ae::new(test_support::editor::account::ScriptedAe::new(|_| {
            Err(editor_aqua::core::ae::AeError::Failed {
                command: "account status".to_owned(),
                detail: "not needed to hydrate a saved Forge".to_owned(),
            })
        })),
        editor_aqua::core::RelayRoute::Off,
        editor_aqua::core::Clock::system(),
        editor_aqua::core::Wsl::new(test_support::editor::wsl::RecordedWsl),
    );
    let mut core = Core::with_services_and_prefetch(files, services, prefetch).unwrap();
    let id = HostId(MACHINE.into());
    assert!(core.host(&id).is_some());
    test_support::wait::wait_until(
        "the prefetched host becomes live",
        Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            core.host(&id)
                .is_some_and(|host| host.status == editor_aqua::core::ConnectionStatus::Live)
        },
    );
    assert_eq!(
        state_hits.load(Ordering::SeqCst),
        1,
        "Core must reuse the prefetched /state instead of requesting /state a second time"
    );
}

#[cfg(unix)]
async fn pair_server() -> (
    String,
    String,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use artisan_api::tls::Identity;
    use base64::Engine as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test listener binds");
    let address = listener
        .local_addr()
        .expect("the test listener has an address")
        .to_string();
    let identity = Identity::generate("pairing-forge").expect("a test identity generates");
    let certificate = identity
        .certificate_der()
        .expect("the test identity encodes its certificate");
    let encoded = base64::engine::general_purpose::STANDARD.encode(certificate.as_ref());
    let config = rustls::ServerConfig::builder_with_provider(artisan_api::tls::provider())
        .with_safe_default_protocol_versions()
        .expect("the test TLS config accepts the default protocol versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate],
            identity
                .key_der()
                .expect("the test identity encodes its key"),
        )
        .expect("the test TLS config accepts the identity");
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    let pairings = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&pairings);
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener
                .accept()
                .await
                .expect("the test listener accepts a connection");
            let Ok(mut socket) = acceptor.accept(socket).await else {
                continue;
            };
            let mut request = Vec::new();
            let mut byte = [0; 1];
            while !request.ends_with(b"\r\n\r\n")
                && socket.read(&mut byte).await.expect("the test socket reads") == 1
            {
                request.push(byte[0]);
            }
            if request.starts_with(b"POST /pair ") {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            let body = br#"{"device_id":"device-1"}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket
                .write_all(head.as_bytes())
                .await
                .expect("the test Forge writes its reply");
            socket
                .write_all(body)
                .await
                .expect("the test Forge writes its reply");
            socket
                .shutdown()
                .await
                .expect("the test Forge writes its reply");
        }
    });
    (address, encoded, pairings)
}

#[cfg(unix)]
#[test]
fn a_pairing_that_cannot_be_saved_is_not_left_connected_and_can_be_retried() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    write_files(&files);
    std::fs::remove_file(files.dir.join("hosts.json")).unwrap();
    let (address, certificate, pairings) =
        editor_aqua::core::runtime::runtime().block_on(pair_server());
    let invite = serde_json::json!({
        "code": "pair-code",
        "forge_certificate": certificate,
        "address": address,
    })
    .to_string();
    let status = serde_json::json!({
        "enrolled": true,
        "machine_id": MACHINE,
        "account_id": ACCOUNT,
    })
    .to_string();
    let services = Services::new(
        CORE_URL,
        editor_aqua::core::Ae::new(test_support::editor::account::ScriptedAe::new(
            move |args| match args {
                ["account", ..] => Ok(status.clone()),
                ["pair", "--local"] => Ok(invite.clone()),
                _ => Err(editor_aqua::core::ae::AeError::Failed {
                    command: args.join(" "),
                    detail: "unexpected ae call".to_owned(),
                }),
            },
        )),
        editor_aqua::core::RelayRoute::Off,
        editor_aqua::core::Clock::system(),
        editor_aqua::core::Wsl::new(test_support::editor::wsl::RecordedWsl),
    );
    let mut core = Core::with_services(files.clone(), services).unwrap();
    std::fs::set_permissions(&files.dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let id = HostId(MACHINE.into());
    let deadline = Instant::now() + Duration::from_secs(20);
    while core.account().last_error().is_none_or(|error| {
        error.headline() != "Couldn't save the pairing with this machine's Forge."
    }) {
        assert!(
            Instant::now() < deadline,
            "the pairing never reported that it could not be saved"
        );
        core.drain_with(|_, _| {});
        std::thread::yield_now();
    }
    assert_eq!(pairings.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(core.host(&id).is_none());

    std::fs::set_permissions(&files.dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    core.connect_machine(MACHINE);
    while core.host(&id).is_none() {
        assert!(
            Instant::now() < deadline,
            "retrying the pairing did not connect this machine's Forge"
        );
        core.drain_with(|_, _| {});
        std::thread::yield_now();
    }
    assert_eq!(pairings.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(
        files
            .hosts()
            .unwrap()
            .hosts
            .iter()
            .any(|host| host.id == id)
    );
}
