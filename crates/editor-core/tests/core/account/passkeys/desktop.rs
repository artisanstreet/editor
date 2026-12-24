use artisan_account::network::passkeys::{
    Assertion, Bytes, CreationChallenge, Registration, SignInChallenge,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use editor_core::account::passkeys::{PromptError, PromptPasskeys, desktop::Desktop};
use reqwest::{Client, StatusCode, Url, header, redirect::Policy};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;

fn browser() -> (Desktop, mpsc::UnboundedReceiver<Url>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    (
        Desktop::new(move |url| {
            sender
                .send(Url::parse(url).expect("the browser launch URL parses"))
                .expect("the test browser remains open");
            Ok(())
        }),
        receiver,
    )
}

fn client() -> Client {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(4))
        .build()
        .expect("create the loopback client")
}

async fn take_offer(
    client: &Client,
    requests: &mut mpsc::UnboundedReceiver<Url>,
) -> (String, Value) {
    let entry = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .expect("launch the browser within the deadline")
        .expect("the prompt sent an entry URL");
    let origin = entry.origin().ascii_serialization();
    assert_eq!(entry.host_str(), Some("127.0.0.1"), "loopback only");
    assert!(
        entry.query().is_none() && entry.fragment().is_none(),
        "no challenge in the launch URL"
    );
    let response = client
        .get(entry.clone())
        .header(header::HOST, "other.test")
        .send()
        .await
        .expect("reject a request with the wrong host");
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "no foreign host");
    let response = client
        .get(
            entry
                .join("wrong-state")
                .expect("join the invalid token path"),
        )
        .send()
        .await
        .expect("request the unknown entry");
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "no state guessing"
    );
    let response = client
        .get(entry.clone())
        .send()
        .await
        .expect("follow the local entry");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "launch the website"
    );
    let destination = Url::parse(
        response.headers()[header::LOCATION]
            .to_str()
            .expect("the prompt destination is ASCII"),
    )
    .expect("the browser receives a URL");
    assert_eq!(
        destination.origin().ascii_serialization(),
        "https://artisan.st",
        "use the Artisan origin"
    );
    assert_eq!(
        destination.path(),
        "/auth/desktop/passkey",
        "use the confirmation page"
    );
    let offer: Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(
                destination
                    .fragment()
                    .expect("the challenge is in the fragment"),
            )
            .expect("the fragment is unpadded base64url"),
    )
    .expect("the offer is JSON");
    assert!(
        offer.get("request_id").is_none(),
        "request ID stays in the Editor"
    );
    assert_eq!(
        offer["port"],
        entry.port().expect("the browser opened a local port"),
        "return to the same listener"
    );
    let token = offer["state"].as_str().expect("the offer carries state");
    assert_eq!(
        URL_SAFE_NO_PAD
            .decode(token)
            .expect("state has a valid encoding")
            .len(),
        32,
        "use a full random state"
    );
    assert!(
        entry.path().ends_with(token),
        "bind launch and reply to one request"
    );
    (origin, offer)
}

fn sign_request() -> SignInChallenge {
    serde_json::from_value(
        json!({"request_id":"private-request","challenge":Bytes(vec![42;32]),"rp_id":"artisan.st"}),
    )
    .expect("the sign-in challenge fixture decodes")
}

#[tokio::test]
async fn only_a_matching_assertion_from_the_local_return_page_finishes_sign_in() {
    let client = client();
    let (desktop, mut requests) = browser();
    let prompt = tokio::spawn(desktop.sign(&sign_request()));
    let (origin, offer) = take_offer(&client, &mut requests).await;
    assert_eq!(offer["_tag"], "Sign");
    assert_eq!(offer["challenge"], URL_SAFE_NO_PAD.encode([42; 32]));
    let finish = format!("{origin}/passkey/finish");
    let assertion = Assertion {
        id: Bytes(vec![128, 255]),
        client_data_json: Bytes(vec![1]),
        authenticator_data: Bytes(vec![2]),
        signature: Bytes(vec![3]),
        user_handle: Bytes(vec![4]),
    };
    let encode = |answer| URL_SAFE_NO_PAD.encode(serde_json::to_vec(&answer).unwrap());
    let signed = encode(json!({"_tag":"Signed","state":offer["state"],"credential":assertion}));
    for (sender, body, expected) in [
        (
            "https://another.test",
            signed.clone(),
            StatusCode::FORBIDDEN,
        ),
        (
            origin.as_str(),
            "invalid%".to_owned(),
            StatusCode::BAD_REQUEST,
        ),
        (
            origin.as_str(),
            URL_SAFE_NO_PAD.encode([1, 2, 3]),
            StatusCode::BAD_REQUEST,
        ),
        (
            origin.as_str(),
            "a".repeat(131_073),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        (
            origin.as_str(),
            encode(json!({"_tag":"Dismissed","state":"foreign-request"})),
            StatusCode::FORBIDDEN,
        ),
        (
            origin.as_str(),
            encode(
                json!({"_tag":"Created","state":offer["state"],"credential":{"id":"QQ","client_data_json":"Qg","attestation_object":"Qw"}}),
            ),
            StatusCode::FORBIDDEN,
        ),
        (origin.as_str(), signed, StatusCode::NO_CONTENT),
    ] {
        let response = client
            .post(&finish)
            .header(header::ORIGIN, sender)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    let result = tokio::time::timeout(Duration::from_secs(4), prompt)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result, assertion);
    assert!(client.get(&finish).send().await.unwrap_err().is_connect());
}

#[tokio::test]
async fn creation_keeps_the_request_id_in_the_app_and_preserves_the_exclusions_and_user() {
    let client = client();
    let (desktop, mut requests) = browser();
    let challenge: CreationChallenge = serde_json::from_value(json!({
        "request_id":"private-request", "challenge":Bytes(vec![13;32]),"rp_id":"artisan.st",
        "user":{"id":Bytes(vec![245;32]),"name":"casey@example.test","display_name":"José"},
        "exclude":[Bytes(vec![252,251,250]),Bytes(vec![12,14,16])]
    }))
    .unwrap();
    let prompt = tokio::spawn(desktop.create(&challenge));
    let (origin, offer) = take_offer(&client, &mut requests).await;
    assert_eq!(offer["_tag"], "Create");
    assert_eq!(offer["exclude"], json!(challenge.exclude));
    assert_eq!(offer["user"], json!(challenge.user));
    let credential = Registration {
        id: Bytes(vec![12, 34, 56]),
        client_data_json: Bytes(vec![22]),
        attestation_object: Bytes(vec![0, 1, 2, 3, 4]),
    };
    let answer = json!({"_tag":"Created","state":offer["state"],"credential":credential});
    let response = client
        .post(format!("{origin}/passkey/finish"))
        .header(header::ORIGIN, &origin)
        .body(URL_SAFE_NO_PAD.encode(answer.to_string()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let result = tokio::time::timeout(Duration::from_secs(4), prompt)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result, credential);
}

#[tokio::test]
async fn a_browser_dismissal_is_distinct_from_a_failure_to_open_the_browser() {
    let client = client();
    let (desktop, mut requests) = browser();
    let prompt = tokio::spawn(desktop.sign(&sign_request()));
    let (origin, offer) = take_offer(&client, &mut requests).await;
    let answer = json!({"_tag":"Dismissed","state":offer["state"]});
    let response = client
        .post(format!("{origin}/passkey/finish"))
        .header(header::ORIGIN, &origin)
        .body(URL_SAFE_NO_PAD.encode(answer.to_string()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let result = tokio::time::timeout(Duration::from_secs(4), prompt)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(PromptError::Dismissed)));
    let offline = Desktop::new(|_| Err(aqua::prelude::OpenError::InvalidUrl));
    assert!(matches!(
        offline.sign(&sign_request()).await,
        Err(PromptError::System(_))
    ));
}

#[tokio::test]
async fn closing_the_app_prompt_shuts_down_the_listener_even_when_the_tab_is_open() {
    let client = client();
    let (desktop, mut requests) = browser();
    let prompt = tokio::spawn(desktop.sign(&sign_request()));
    let (origin, offer) = take_offer(&client, &mut requests).await;
    prompt.abort();
    let cancelled = tokio::time::timeout(Duration::from_secs(4), prompt)
        .await
        .unwrap()
        .unwrap_err();
    assert!(cancelled.is_cancelled());
    let reply = json!({"_tag":"Dismissed","state":offer["state"]});
    let late = client
        .post(format!("{origin}/passkey/finish"))
        .header(header::ORIGIN, &origin)
        .body(URL_SAFE_NO_PAD.encode(reply.to_string()))
        .send()
        .await
        .unwrap_err();
    assert!(late.is_connect());
}
