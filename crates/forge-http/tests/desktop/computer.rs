use super::{Computers, NamesWindows};
use crate::{
    desktop::place::WindowsComputer,
    relay::tests::test_app,
    routes::{App, Client, router},
};
use axum::{body::Body, http::StatusCode};
use forge_computer::{CALLS_PATH, WAIT_PATH, WITHDRAW_PATH};
use forge_mcp::machines::Machines;
use forge_store::DeviceCertificate;
use futures::future::BoxFuture;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Notify, time::timeout};
use tower::ServiceExt as _;

const SECRET: &str = "00112233445566778899aabbccddeeff";

pub(crate) fn office() -> Computers {
    Computers::in_wsl(
        Arc::new(WindowsComputer::named("Office")),
        Machines::Unenrolled,
    )
}

#[derive(Default)]
struct Endless(Notify);

impl NamesWindows for Endless {
    fn name(&self) -> BoxFuture<'_, String> {
        self.0.notify_one();
        Box::pin(std::future::pending())
    }
}

fn call() -> Value {
    json!({
        "secret":SECRET,"computer":"Laptop","thread":"t1","name":"Plan",
        "command":{"command":"windows","app":null}
    })
}

async fn send(
    app: &App,
    client: Option<&DeviceCertificate>,
    path: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    if let Some(certificate) = client {
        request.extensions_mut().insert(Client {
            certificate: certificate.clone(),
            peer: std::net::Ipv4Addr::LOCALHOST.into(),
        });
    }
    let response = router(app.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn a_client_that_never_paired_can_neither_start_read_nor_stop_a_call() {
    let (_dir, app) = test_app();
    let stranger = DeviceCertificate::from_der(b"stranger");
    for client in [None, Some(&stranger)] {
        for (path, body) in [
            (CALLS_PATH, call()),
            (WAIT_PATH, json!({"secret":SECRET})),
            (WITHDRAW_PATH, json!({"secret":SECRET})),
        ] {
            let (status, _) = send(&app, client, path, &body).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }
}

#[tokio::test]
async fn removing_a_paired_client_ends_the_call_it_is_in() {
    let endless = Arc::new(Endless::default());
    let windows: Arc<dyn NamesWindows> = Arc::<Endless>::clone(&endless);
    let (_dir, app) = test_app();
    let app = App {
        computers: Computers::in_wsl(windows, Machines::Unenrolled),
        ..app
    };
    let certificate = DeviceCertificate::from_der(b"laptop");
    let device = app
        .hub
        .store()
        .add_device("Laptop".into(), certificate.clone())
        .await
        .unwrap();
    let calling = tokio::spawn({
        let (app, certificate) = (app.clone(), certificate.clone());
        async move { send(&app, Some(&certificate), CALLS_PATH, &call()).await }
    });
    endless.0.notified().await;
    app.hub.store().revoke_device(&device).await.unwrap();
    let (_, answer) = timeout(Duration::from_secs(10), calling)
        .await
        .expect("the call ended when its client was removed")
        .unwrap();
    assert_eq!(answer, json!({"state":"unknown"}));
    let (status, _) = send(
        &app,
        Some(&certificate),
        WAIT_PATH,
        &json!({"secret":SECRET}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
