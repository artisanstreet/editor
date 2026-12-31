use super::*;
use crate::{ChannelId, FrameKind, RelayRole, ServerFrame};
use futures::{SinkExt as _, StreamExt as _, future::try_join_all};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

const WAIT: Duration = Duration::from_secs(5);

fn control_packet(route: u32, frame: &ServerFrame) -> Message {
    Message::Text(
        serde_json::json!({
            "_tag": "Control",
            "route": route,
            "text": serde_json::to_string(frame).expect("test reply encodes"),
        })
        .to_string()
        .into(),
    )
}

#[tokio::test]
async fn concurrent_calls_and_events_on_twenty_forges_share_one_socket_and_reconnect_together() {
    timeout(WAIT, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/fleet/test", listener.local_addr().unwrap());
        let fleet = Fleet::default();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                let mut opened = BTreeMap::new();
                for route in 1..=40_u32 {
                    let message = ws.next().await.unwrap().unwrap();
                    let open: serde_json::Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                    assert_eq!(open["_tag"], "Open");
                    assert_eq!(open["route"], route);
                    let ticket = open["ticket"].as_str().unwrap().parse::<u8>().unwrap();
                    assert_eq!(open["machine"], format!("machine-{}", ticket / 2));
                    opened.insert(route, ticket);
                }
                for (&route, &ticket) in opened.iter().rev() {
                    ws.send(control_packet(route, &ServerFrame::Challenge { nonce: ticket.to_string() })).await.unwrap();
                }
                for _ in 0..40 {
                    let message = ws.next().await.unwrap().unwrap();
                    let bytes = message.into_data();
                    let route = u32::from_be_bytes(bytes[..4].try_into().unwrap());
                    let frame = Frame::decode(&bytes[4..]).unwrap();
                    assert_eq!(frame.payload, [opened[&route]]);
                    ws.send(Message::Binary(bytes)).await.unwrap();
                }
                ws.send(Message::Text(r#"{"_tag":"Closed","route":1,"code":4002}"#.into())).await.unwrap();
                for route in 2..=40 {
                    ws.send(control_packet(route, &ServerFrame::Ready {
                        role: RelayRole::Client,
                        forge_online: true,
                        quota_remaining_bytes: 1000,
                        hop: crate::RelayHop::Hosted,
                    })).await.unwrap();
                }
                ws.close(None).await.unwrap();
            }
        });
        for _ in 0..2 {
            let mut sockets = try_join_all((0..40_u8).map(|ticket| {
                let fleet = &fleet;
                let url = &url;
                async move {
                    fleet.open(url, &format!("machine-{}", ticket / 2), &ticket.to_string(), CancellationToken::new(), RedialGate::default()).await
                }
            })).await.unwrap();
            for (ticket, socket) in (0..40_u8).zip(&mut sockets) {
                assert!(matches!(socket.recv().await.unwrap(), Inbound::Challenge { nonce } if nonce == ticket.to_string()));
                socket.send_frame(&Frame {
                    kind: FrameKind::Noise,
                    channel: ChannelId::new(7).unwrap(),
                    payload: vec![ticket],
                }).unwrap();
            }
            let mut revoked = 0;
            for (ticket, socket) in (0..40_u8).zip(&mut sockets) {
                assert!(matches!(socket.recv().await.unwrap(), Inbound::Frame(frame) if frame.payload == [ticket]));
                match socket.recv().await {
                    Err(SocketError::Closed(RelayClose::Revoked)) => revoked += 1,
                    Ok(Inbound::Ready { .. }) => {
                        assert!(matches!(socket.recv().await, Err(SocketError::Fleet(error)) if matches!(error.as_ref(), SocketError::PeerClosed)));
                    }
                    other => panic!("unexpected route reply {other:?}"),
                }
            }
            assert_eq!(revoked, 1);
        }
        server.await.unwrap();
    }).await.expect("two fleet connections complete forty exchanges each");
}

#[tokio::test]
async fn dropping_one_subscription_leaves_its_sibling_live_until_sign_out() {
    timeout(WAIT, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/fleet/test", listener.local_addr().unwrap());
        let fleet = Fleet::default();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            for _ in 0..2 {
                assert!(ws.next().await.unwrap().unwrap().is_text());
            }
            let closed = ws.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(closed.to_text().unwrap()).unwrap(),
                serde_json::json!({"_tag":"Close","route":1})
            );
            ws.send(control_packet(
                2,
                &ServerFrame::Challenge {
                    nonce: "two".into(),
                },
            ))
            .await
            .unwrap();
            while let Some(Ok(message)) = ws.next().await {
                assert!(message.is_text());
            }
        });
        let token = CancellationToken::new();
        let first = fleet
            .open(
                &url,
                "first",
                "ticket-one",
                token.child_token(),
                RedialGate::default(),
            )
            .await
            .unwrap();
        let mut second = fleet
            .open(
                &url,
                "second",
                "ticket-two",
                token.child_token(),
                RedialGate::default(),
            )
            .await
            .unwrap();
        drop(first);
        assert!(
            matches!(second.recv().await.unwrap(), Inbound::Challenge { nonce } if nonce == "two")
        );
        token.cancel();
        second.recv().await.unwrap_err();
        server.await.unwrap();
    })
    .await
    .expect("sign-out closes the shared socket while the client handle still exists");
}

#[tokio::test]
async fn a_sleeping_forge_holds_only_a_presence_subscription_until_it_returns() {
    use crate::relay_client::{
        Carrier, ConnectRelayError, InitialTicket, OpenChannelError, RelayClient, TicketIssuer,
    };
    timeout(WAIT, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (resume, resumed) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let message = ws.next().await.unwrap().unwrap();
            let open: serde_json::Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
            assert_eq!(open["_tag"], "Open");
            ws.send(control_packet(1, &ServerFrame::Ready {
                role: RelayRole::Client,
                hop: crate::RelayHop::Hosted,
                forge_online: false,
                quota_remaining_bytes: 1024,
            })).await.unwrap();
            tokio::select! {
                () = async { resumed.await.unwrap() } => {}
                frame = ws.next() => panic!("an offline Forge should receive no handshake or retry: {frame:?}"),
            }
            ws.send(control_packet(1, &ServerFrame::Presence { forge_online: true })).await.unwrap();
            drop(ws.next().await);
        });
        let mut client = RelayClient::prepare(
            Carrier::Relay { base_url: url },
            "acct_00000000000000000000000000",
            "mch_11111111111111111111111111",
            crate::network::EnrolledKeys {
                ed25519_x: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                ml_dsa: None,
            },
            TicketIssuer::Editor {
                core: crate::CoreSessionClient::new("http://127.0.0.1:1").unwrap(),
                session: crate::SessionToken::new("test".into()),
                fleet: Fleet::default(),
            }
        ).unwrap();
        let failure = client.establish(InitialTicket::Issued { ticket: "test", cnf_secret: &[1; 32] }).await.unwrap_err();
        assert!(matches!(failure, ConnectRelayError::Open(OpenChannelError { failure: OpenFailure::Socket(SocketError::Offline), .. })));
        let watching = client.take_presence().unwrap();
        resume.send(()).unwrap();
        watching.online().await.unwrap();
        server.await.unwrap();
    }).await.expect("an offline machine can announce it is back on its parked route");
}

#[tokio::test]
async fn a_missing_pong_releases_every_route_on_a_half_open_connection() {
    use crate::relay_client::{PING_INTERVAL, RELAY_PING};
    timeout(PING_INTERVAL * 2 + WAIT, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/fleet/test", listener.local_addr().unwrap());
        let fleet = Fleet::default();
        let (sockets, accepted) = tokio::join!(
            try_join_all(["one", "two"].into_iter().map(|machine| fleet.open(&url, machine, "ticket", CancellationToken::new(), RedialGate::default()))),
            async { tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await }
        );
        let mut ws = accepted.unwrap();
        let sockets = sockets.unwrap();
        for _ in 0..2 {
            assert!(ws.next().await.unwrap().unwrap().is_text());
        }
        tokio::time::pause();
        tokio::time::advance(PING_INTERVAL + Duration::from_millis(1)).await;
        tokio::time::resume();
        let ping = timeout(WAIT, ws.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(ping.to_text().unwrap(), RELAY_PING);
        tokio::time::pause();
        tokio::time::advance(PING_INTERVAL + Duration::from_millis(1)).await;
        tokio::time::resume();
        for mut socket in sockets {
            assert!(matches!(socket.recv().await, Err(SocketError::Fleet(failure)) if matches!(*failure, SocketError::NoPong { .. })));
        }
    }).await.expect("a silent connection should not leave any Forge waiting");
}

#[tokio::test]
async fn a_network_switch_releases_a_stuck_handshake_and_shares_one_new_socket() {
    timeout(WAIT, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/fleet/test", listener.local_addr().unwrap());
        let fleet = Fleet::default();
        let opening = {
            let fleet = fleet.clone();
            let url = url.clone();
            tokio::spawn(async move { fleet.open(&url, "stale", "initial", CancellationToken::new(), RedialGate::default()).await })
        };
        let (_hung, _) = listener.accept().await.unwrap();
        fleet.suspend();
        assert!(matches!(opening.await.unwrap(), Err(OpenFailure::Socket(SocketError::Ended))));
        assert!(matches!(fleet.open(&url, "asleep", "background", CancellationToken::new(), RedialGate::default()).await, Err(OpenFailure::Socket(SocketError::Ended))));
        fleet.resume();
        let worker = tokio::spawn(async move {
            for _ in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                for route in 1..=20 {
                    let open = ws.next().await.unwrap().unwrap();
                    let request: serde_json::Value = serde_json::from_str(open.to_text().unwrap()).unwrap();
                    assert_eq!(request["route"], route);
                    ws.send(control_packet(route, &ServerFrame::Challenge { nonce: "online".into() })).await.unwrap();
                }
                assert!(matches!(ws.next().await, None | Some(Ok(Message::Close(_)) | Err(_))));
            }
        });
        for _ in 0..2 {
            fleet.resume();
            let mut sockets = try_join_all((0..20).map(|machine| {
                let url = &url;
                let fleet = &fleet;
                async move { fleet.open(url, &machine.to_string(), "fresh", CancellationToken::new(), RedialGate::default()).await }
            })).await.unwrap();
            for socket in &mut sockets {
                assert!(matches!(socket.recv().await.unwrap(), Inbound::Challenge { nonce } if nonce == "online"));
            }
            fleet.suspend();
            fleet.resume();
            for socket in &mut sockets {
                socket.recv().await.unwrap_err();
            }
        }
        worker.await.unwrap();
    }).await.expect("switching networks cancels the old handshake and every old reader");
}

#[tokio::test]
async fn a_socket_survives_subscription_replacement_and_retires_on_pause_or_idle() {
    enum Release {
        Pause,
        Idle,
    }
    for release_after in [Release::Pause, Release::Idle] {
        timeout(
            WAIT,
            Box::pin(async {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("ws://{}", listener.local_addr().unwrap());
                let fleet = Fleet::default();
                let session = CancellationToken::new();
                let (started, accepted) = tokio::join!(
                    fleet.open(
                        &url,
                        "mini",
                        "state",
                        session.child_token(),
                        RedialGate::default()
                    ),
                    async {
                        tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
                            .await
                            .unwrap()
                    }
                );
                let mut server = accepted;
                drop(listener);
                let next = async |server: &mut tokio_tungstenite::WebSocketStream<
                    tokio::net::TcpStream,
                >| {
                    let received = server.next().await.unwrap().unwrap();
                    serde_json::from_str::<serde_json::Value>(received.to_text().unwrap()).unwrap()
                };
                let first = next(&mut server).await;
                assert_eq!(first["ticket"], "state");
                drop(started.unwrap());
                let release = next(&mut server).await;
                assert_eq!(release["_tag"], "Close");
                assert_eq!(release["route"], first["route"]);
                let stream = fleet
                    .open(
                        &url,
                        "mini",
                        "events",
                        session.child_token(),
                        RedialGate::default(),
                    )
                    .await
                    .unwrap();
                let subscribed = next(&mut server).await;
                assert_eq!(subscribed["ticket"], "events");
                assert_ne!(subscribed["route"], first["route"]);
                drop(stream);
                assert_eq!(next(&mut server).await["_tag"], "Close");
                match release_after {
                    Release::Pause => fleet.suspend(),
                    Release::Idle => {
                        tokio::time::pause();
                        tokio::time::advance(Duration::from_millis(2100)).await;
                        tokio::time::resume();
                    }
                }
                assert!(!matches!(
                    timeout(Duration::from_secs(1), server.next())
                        .await
                        .expect("socket should close after pause or idle timeout"),
                    Some(Ok(Message::Text(_) | Message::Binary(_)))
                ));
            }),
        )
        .await
        .expect("the socket survives a change of request and closes once idle");
    }
}

#[tokio::test]
async fn an_overloaded_reader_releases_only_its_route_and_the_foreground_keeps_receiving() {
    timeout(WAIT, Box::pin(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/fleet/test", listener.local_addr().unwrap());
        let fleet = Fleet::default();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            drop(listener);
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            for _ in 0..2 {
                assert!(ws.next().await.unwrap().unwrap().is_text());
            }
            let flood = control_packet(1, &ServerFrame::Presence { forge_online: true });
            for _ in 0..=crate::relay_client::INBOX {
                ws.feed(flood.clone()).await.unwrap();
            }
            ws.flush().await.unwrap();
            let closed = ws.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(closed.to_text().unwrap()).unwrap(),
                serde_json::json!({"_tag":"Close","route":1})
            );
            ws.send(control_packet(2, &ServerFrame::Challenge { nonce: "foreground".to_owned() }))
                .await.unwrap();
            ws
        });
        let parent = CancellationToken::new();
        let stopped = fleet.open(&url, "idle", "first", parent.child_token(), RedialGate::default()).await.unwrap();
        let mut active = fleet.open(&url, "active", "second", parent.child_token(), RedialGate::default()).await.unwrap();
        let server = server.await.unwrap();
        assert!(stopped.token.is_cancelled());
        assert!(!active.token.is_cancelled());
        assert!(matches!(active.recv().await.unwrap(), Inbound::Challenge { nonce } if nonce == "foreground"));
        parent.cancel();
        drop(server);
    })).await.expect("an idle computer cannot stall a busy sibling or force it to redial");
}

#[tokio::test]
async fn a_refusal_on_the_shared_socket_blocks_only_its_own_machine_before_anyone_reads_it() {
    timeout(WAIT, async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/fleet/test", listener.local_addr().unwrap());
        let fleet = Fleet::default();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            for _ in 0..2 {
                assert!(ws.next().await.unwrap().unwrap().is_text());
            }
            ws.send(Message::Text(
                r#"{"_tag":"Closed","route":1,"code":4002}"#.into(),
            ))
            .await
            .unwrap();
            drop(ws.next().await);
        });
        let removed = RedialGate::default();
        let kept = RedialGate::default();
        let token = CancellationToken::new();
        let first = fleet
            .open(&url, "removed", "one", token.child_token(), removed.clone())
            .await
            .unwrap();
        let second = fleet
            .open(&url, "kept", "two", token.child_token(), kept.clone())
            .await
            .unwrap();
        first.token.cancelled().await;
        assert_eq!(removed.blocked(), Some(RelayClose::Revoked));
        assert_eq!(kept.blocked(), None);
        drop((first, second));
        token.cancel();
        server.await.unwrap();
    })
    .await
    .expect("the Relay refuses one machine while the other keeps its route");
}
