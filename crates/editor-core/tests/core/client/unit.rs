use super::*;

#[test]
fn initial_state_is_returned_once_without_a_second_round_trip() {
    let seeded = State {
        head: 42,
        forge_version: "test".into(),
        protocol: artisan_api::PROTOCOL_VERSION,
        projects: Vec::new(),
        threads: Vec::new(),
        threads_next: None,
        runs: Vec::new(),
        settings: serde_json::Map::new(),
        engines: Vec::new(),
        engines_revision: Some(3),
        browsers: None,
        browsers_revision: Some(1),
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
    let client = ForgeClient {
        http: reqwest::Client::new(),
        transport: Transport::Direct(format!("https://127.0.0.1:{closed_port}")),
        initial_state: Arc::new(std::sync::Mutex::new(Some(seeded.clone()))),
    };
    let first = runtime()
        .block_on(client.state())
        .expect("first state call uses cached initial_state");
    assert_eq!(first, seeded);
    let second = runtime().block_on(client.state());
    assert!(
        second.is_err(),
        "second state call must hit the transport instead of returning stale cache"
    );
}
