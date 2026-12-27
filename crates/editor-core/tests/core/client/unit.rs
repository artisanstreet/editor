use super::*;

#[tokio::test(start_paused = true)]
async fn persistent_engine_read_failures_cannot_drive_continuous_retries() {
    use axum::{Router, http::StatusCode, routing::get};
    use std::time::Duration;
    use test_support::editor::forge::TlsServer;
    use tokio::time::Instant;

    let unavailable = || async { StatusCode::SERVICE_UNAVAILABLE };
    let router = Router::new()
        .route("/engines", get(unavailable))
        .route("/engines/claude/commands", get(unavailable))
        .route("/engines/codex/commands", get(|| async { "[]" }));
    let server = runtime().spawn(TlsServer::serve(router)).await.unwrap();
    let identity = Identity::generate("test-editor").unwrap();
    let client = ForgeClient::new(server.address(), server.fingerprint(), &identity).unwrap();

    let start = Instant::now();
    for _ in 0..5 {
        let models = client.engines_compact().await;
        let commands = client.engine_commands(EngineId::Claude).await;
        assert!(matches!(
            *models.unwrap_err().failure,
            CallFailure::Answer(_)
        ));
        assert!(matches!(
            *commands.unwrap_err().failure,
            CallFailure::Answer(_)
        ));
    }
    assert_eq!(start.elapsed(), Duration::from_secs(10));

    let recovered = Instant::now();
    assert!(
        client
            .engine_commands(EngineId::Codex)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(recovered.elapsed(), Duration::ZERO);
}

#[test]
fn relay_uploads_preserve_binary_data_content_type_and_encoded_file_name() {
    let http = reqwest::Client::new();
    let bytes = [0xfb_u8, 0xff];
    let upload = || {
        http.put(format!("{RELAY_ORIGIN}/uploads"))
            .query(&[("name", "a+b&c")])
            .body(bytes.to_vec())
    };
    for (request, expected) in [
        (upload(), "application/octet-stream"),
        (
            upload().header("content-type", ""),
            "application/octet-stream",
        ),
        (upload().header("content-type", "image/webp"), "image/webp"),
    ] {
        let (method, path, body) = relay_parts(request).unwrap();
        assert_eq!(method, "PUT");
        assert_eq!(path, "/uploads?name=a%2Bb%26c");
        let (content_type, decoded) = artisan_api::request_body_bytes(body.as_ref()).unwrap();
        assert_eq!(content_type, expected);
        assert_eq!(decoded, bytes);
    }
}

#[test]
fn relay_json_distinguishes_empty_bodies_from_null_and_malformed_data() {
    let http = reqwest::Client::new();
    let request = || {
        http.post(RELAY_ORIGIN)
            .header("content-type", "application/json; charset=utf-8")
    };
    assert_eq!(relay_parts(request()).unwrap().2, None);
    assert_eq!(relay_parts(request().body("")).unwrap().2, None);
    assert_eq!(
        relay_parts(request().body("null")).unwrap().2,
        Some(serde_json::Value::Null)
    );
    assert!(matches!(
        relay_parts(request().body("{")),
        Err(CallFailure::EncodeBody(_))
    ));
}

#[test]
fn incompatible_forges_are_identified_even_when_the_state_shape_changes() {
    let state = State {
        protocol: artisan_api::PROTOCOL_VERSION + 1,
        ..test_support::editor::forge::empty_state()
    };
    let mut changed = serde_json::to_value(&state).unwrap();
    changed["head"] = serde_json::Value::Null;
    for bytes in [
        serde_json::to_vec(&state).unwrap(),
        serde_json::to_vec(&changed).unwrap(),
    ] {
        assert!(matches!(
            decode_state(&bytes),
            Err(CallFailure::Incompatible { forge_version, protocol })
                if forge_version == state.forge_version && protocol == state.protocol
        ));
    }
}

#[test]
fn a_positional_array_is_rejected_even_when_it_decodes_as_a_state() {
    let state = test_support::editor::forge::empty_state();
    let bytes = serde_json::to_vec(&(
        state.head,
        state.forge_version,
        state.desktop,
        state.desktop_place,
        state.platform,
        state.protocol,
        state.queues_messages,
        state.projects,
        state.threads,
        state.threads_next,
        state.runs,
        state.settings,
        state.engines,
    ))
    .unwrap();
    serde_json::from_slice::<State>(&bytes).unwrap();
    assert!(matches!(decode_state(&bytes), Err(CallFailure::Decode(_))));
}

#[test]
fn malformed_state_reports_the_bad_field_unless_the_response_was_truncated() {
    let bytes = serde_json::to_vec(&serde_json::json!({
        "head": null,
        "forge_version": "test",
        "protocol": artisan_api::PROTOCOL_VERSION,
    }))
    .unwrap();
    let expected = serde_json::from_slice::<State>(&bytes).unwrap_err();
    assert!(matches!(
        decode_state(&bytes),
        Err(CallFailure::Decode(error)) if error.to_string() == expected.to_string()
    ));
    assert!(matches!(
        decode_state(br#"{"head":null,"protocol":"#),
        Err(CallFailure::Decode(error)) if error.is_eof()
    ));
}

#[test]
fn pending_prefetched_state_is_awaited_once_and_then_cleared() {
    let seeded = State {
        head: 77,
        forge_version: "prefetch".into(),
        desktop: artisan_api::desktop::Support::Unreported,
        desktop_place: artisan_api::desktop::shared::Place::Unreported,
        platform: artisan_api::platform::Platform::Unreported,
        protocol: artisan_api::PROTOCOL_VERSION,
        queues_messages: true,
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
