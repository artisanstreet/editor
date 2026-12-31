use super::*;

#[tokio::test]
async fn a_second_forge_on_the_computer_listens_on_the_fallback_port() {
    let (first, _) = bind_direct(0).await.unwrap();
    let taken = first.local_addr().unwrap().port();
    let (reserved, _) = bind_direct(0).await.unwrap();
    let free = reserved.local_addr().unwrap().port();
    drop(reserved);

    let second = bind_first_free(taken, free).await.unwrap();

    assert_eq!(second.selection, DirectPort::Fallback);
    assert_eq!(second.listener.local_addr().unwrap().port(), free);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_failed_listener_stops_advertising_its_port_while_forge_stays_running() {
    let (listener, stack) = bind_direct(0).await.unwrap();
    socket2::SockRef::from(&listener)
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    let direct = DirectListener {
        listener,
        stack,
        selection: DirectPort::Primary,
    };
    let server = test_support::http::StubServer::serve(axum::Router::new()).await;
    let (_directory, app) = crate::relay::tests::test_app();
    let peer = crate::relay::Peer {
        machine_secret: [1; 32],
        account: "account".into(),
        machine: "machine".into(),
        core: crate::core::CoreClient::new(server.url()).unwrap(),
        app,
        stun_server: String::new(),
    };
    let tasks = tokio_util::task::TaskTracker::new();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let (report, port) = tokio::sync::watch::channel(None);
    direct.start(peer, &shutdown, &tasks, report);
    tasks.close();
    test_support::wait::within(
        "direct endpoint advertising to end with its listener",
        Duration::from_secs(5),
        tasks.wait(),
    )
    .await;
    assert_eq!(*port.borrow(), None);
}
