use super::*;

#[test]
fn pending_prefetched_state_is_awaited_once_and_then_cleared() {
    let seeded = State {
        head: 77,
        forge_version: "prefetch".into(),
        desktop: artisan_api::desktop::Support::Unreported,
        desktop_place: artisan_api::desktop::shared::Place::Unreported,
        platform: artisan_api::platform::Platform::Unreported,
        protocol: artisan_api::PROTOCOL_VERSION,
        projects: Vec::new(),
        threads: Vec::new(),
        threads_next: None,
        runs: Vec::new(),
        settings: serde_json::Map::new(),
        engines: Vec::new(),
        engines_revision: Some(1),
        browsers: None,
        browsers_revision: Some(0),
        waiting: Vec::new(),
        turn_holders: Vec::new(),
        account: None,
        database_rollback: None,
    };
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let client = ForgeClient {
        name: ForgeName::Unnamed,
        http: reqwest::Client::new(),
        transport: Transport::Direct(format!("https://127.0.0.1:{closed_port}")),
        initial_state: Arc::new(std::sync::Mutex::new(InitialState::Pending(rx))),
    };
    tx.send(Ok(seeded.clone())).unwrap();
    let first = runtime()
        .block_on(client.state())
        .expect("first state call consumes the in-flight prefetch");
    assert_eq!(first, seeded);
    let second = runtime().block_on(client.state());
    assert!(
        second.is_err(),
        "second state call must hit the transport after consuming the prefetch"
    );
}
