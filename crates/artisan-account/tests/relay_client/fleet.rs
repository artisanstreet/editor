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
                    fleet.open(url, &format!("machine-{}", ticket / 2), &ticket.to_string(), CancellationToken::new()).await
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
                    Ok(Inbound::Ready { .. }) => {socket.recv().await.unwrap_err();},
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
            .open(&url, "first", "ticket-one", token.child_token())
            .await
            .unwrap();
        let mut second = fleet
            .open(&url, "second", "ticket-two", token.child_token())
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
