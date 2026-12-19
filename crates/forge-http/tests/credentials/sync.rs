use super::*;
use artisan_account::{MachineAccount, MachineKeypair};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use test_support::http::StubServer;

type Cloud = Arc<Mutex<Option<String>>>;

async fn list(State(cloud): State<Cloud>, headers: HeaderMap) -> Json<Value> {
    assert!(
        headers.contains_key("x-ast-machine"),
        "missing enrolled computer"
    );
    assert!(
        headers.contains_key("x-ast-nonce"),
        "missing replay protection"
    );
    assert!(
        headers["authorization"]
            .to_str()
            .expect("ASCII authorization header")
            .starts_with("AST-Machine "),
        "expected a signed machine request"
    );
    let entries = match &*cloud.lock().expect("read the test credential store") {
        Some(_) => json!([{"engine":"codex","seat":"primary","revision":1,"available":true}]),
        None => json!([]),
    };
    Json(json!({"account_id":"alice","entries":entries}))
}

async fn key() -> Json<Value> {
    Json(json!({"account_id":"alice","key":URL_SAFE_NO_PAD.encode([3_u8; 32])}))
}

async fn write(State(cloud): State<Cloud>, Json(body): Json<Value>) -> Json<Value> {
    assert_eq!(body["previous"], 0, "the first login creates a new slot");
    assert!(
        body.get("account_id").is_none(),
        "only Core chooses the account"
    );
    let envelope = body["credential"].as_str().expect("a sealed login");
    let sealed = URL_SAFE_NO_PAD
        .decode(envelope)
        .expect("base64url envelope");
    assert!(
        !String::from_utf8_lossy(&sealed).contains("synthetic-login"),
        "the login leaked in plaintext"
    );
    assert!(
        cloud
            .lock()
            .expect("read the test credential store")
            .replace(envelope.to_owned())
            .is_none(),
        "a restored login must not upload again"
    );
    Json(json!({"revision":1}))
}

async fn read(State(cloud): State<Cloud>) -> Json<Value> {
    Json(
        json!({"credential":cloud.lock().expect("read the test credential store").as_ref().expect("first computer uploaded its login")}),
    )
}

fn enrolled(data: &Path, id: u8) -> Engines {
    let engine = EngineId::Codex;
    let codex = data.join("engines/codex");
    let binary = codex
        .join("versions/1.0.0")
        .join(forge_engines::host_entry(engine).expect("ChatGPT binary for this host"));
    fs::create_dir_all(binary.parent().expect("binary folder"))
        .expect("create the test installation");
    fs::write(&binary, r#"#!/bin/sh
if [ -f "$CODEX_HOME/auth.json" ]; then echo "Logged in using an API key"; else echo "Not logged in"; exit 1; fi
"#).expect("install the test sign-in probe");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))
        .expect("make the probe executable");
    fs::write(codex.join("current"), "1.0.0").expect("select the test installation");
    let identity = MachineAccount::Enrolled {
        key: MachineKeypair::from_secret([id; 32]).expect("test computer key"),
        machine_id: format!("machine-{id}"),
        account_id: "alice".to_owned(),
        email: None,
    };
    fs::write(data.join("ast_account.json"), identity.encode()).expect("enroll the computer");
    Engines::new(data)
}

async fn core() -> StubServer {
    let router = Router::new()
        .route("/v1/editor/credentials/list", post(list))
        .route("/v1/editor/credentials/key", post(key))
        .route("/v1/editor/credentials/write", post(write))
        .route("/v1/editor/credentials/read", post(read))
        .with_state(Cloud::default());
    StubServer::serve(router).await
}

fn signed_in(data: &Path) -> Engines {
    let source = enrolled(data, 1);
    let home = source.home(EngineId::Codex).join(".codex");
    fs::create_dir_all(&home).expect("create a managed ChatGPT home");
    fs::write(
        home.join("auth.json"),
        r#"{"OPENAI_API_KEY":"synthetic-login"}"#,
    )
    .expect("save the local test login");
    source
}

#[tokio::test]
async fn a_separate_process_consuming_a_removal_updates_the_running_editors_status() {
    let server = core().await;
    let data = tempfile::tempdir().unwrap();
    let service = signed_in(data.path());
    let mut observed = Observed::default();
    synchronize(data.path(), &service, Some(&mut observed), server.url())
        .await
        .unwrap();
    let state = || service.sign_in_state(EngineId::Codex);
    assert!(matches!(state(), SignInState::SignedIn { .. }));
    let removed = StubServer::serve(Router::new().route("/v1/editor/credentials/list", post(|| async {
        Json(json!({"account_id":"alice","entries":[{"engine":"codex","seat":"primary","revision":2,"available":false}]}))
    }))).await;
    let cli = Engines::new(data.path());
    synchronize(data.path(), &cli, None, removed.url())
        .await
        .unwrap();
    assert!(matches!(state(), SignInState::SignedIn { .. }));
    assert!(
        cli.credential(&Slot::primary(EngineId::Codex))
            .await
            .unwrap()
            .is_none()
    );
    synchronize(data.path(), &service, Some(&mut observed), removed.url())
        .await
        .unwrap();
    assert_eq!(state(), SignInState::SignedOut);
}

#[tokio::test]
async fn revocation_clears_imports_but_outages_preserve_them() {
    let core = core().await;
    let first = tempfile::tempdir().unwrap();
    let source = signed_in(first.path());
    let slot = Slot::primary(EngineId::Codex);
    let original = source.credential(&slot).await.unwrap().unwrap();
    synchronize(first.path(), &source, None, core.url())
        .await
        .unwrap();
    drop(source);
    let second = tempfile::tempdir().unwrap();
    let replacement = enrolled(second.path(), 2);
    assert!(replacement.credential(&slot).await.unwrap().is_none());
    synchronize(second.path(), &replacement, None, core.url())
        .await
        .unwrap();
    assert_eq!(
        replacement.credential(&slot).await.unwrap().as_ref(),
        Some(&original)
    );
    let state = fs::read_to_string(second.path().join("engine-logins/codex-primary.json")).unwrap();
    assert!(!state.contains("synthetic-login"));
    for (status, retained) in [
        (StatusCode::SERVICE_UNAVAILABLE, true),
        (StatusCode::UNAUTHORIZED, false),
    ] {
        let deny = StubServer::serve(Router::new().fallback(move || async move { status })).await;
        let result = synchronize(second.path(), &replacement, None, deny.url()).await;
        assert!(
            matches!(result, Err(SyncError::Remote(RequestError::Refused { status: actual })) if actual == status)
        );
        assert_eq!(
            replacement.credential(&slot).await.unwrap().is_some(),
            retained
        );
        let source = Engines::new(first.path());
        synchronize(first.path(), &source, None, deny.url())
            .await
            .unwrap_err();
        assert_eq!(
            source.credential(&slot).await.unwrap().as_ref(),
            Some(&original)
        );
    }
    synchronize(second.path(), &replacement, None, core.url())
        .await
        .unwrap();
    assert_eq!(replacement.credential(&slot).await.unwrap(), Some(original));
    fs::remove_file(second.path().join("ast_account.json")).unwrap();
    synchronize(second.path(), &replacement, None, core.url())
        .await
        .unwrap();
    assert!(replacement.credential(&slot).await.unwrap().is_none());
}

#[tokio::test]
async fn claude_oauth_session_replicates_to_a_newly_enrolled_computer() {
    let cloud = Cloud::default();
    let server = StubServer::serve(
        Router::new()
            .route(
                "/v1/editor/credentials/list",
                post({
                    let cloud = Arc::clone(&cloud);
                    move || {
                        let cloud = Arc::clone(&cloud);
                        async move {
                            let entries = match &*cloud.lock().expect("read test store") {
                                Some(_) => json!([{"engine":"claude","seat":"primary","revision":1,"available":true}]),
                                None => json!([]),
                            };
                            Json(json!({"account_id":"alice","entries":entries}))
                        }
                    }
                }),
            )
            .route("/v1/editor/credentials/key", post(key))
            .route("/v1/editor/credentials/write", post(write))
            .route("/v1/editor/credentials/read", post(read))
            .with_state(cloud),
    )
    .await;

    let install_claude = |data: &Path, id: u8| {
        let engine = EngineId::Claude;
        let claude = data.join("engines/claude");
        let binary = claude
            .join("versions/1.0.0")
            .join(forge_engines::host_entry(engine).expect("Claude binary for this host"));
        fs::create_dir_all(binary.parent().expect("binary folder"))
            .expect("create the test installation");
        fs::write(
            &binary,
            r#"#!/bin/sh
if [ -f "$CLAUDE_CONFIG_DIR/.credentials.json" ] && grep -q claudeAiOauth "$CLAUDE_CONFIG_DIR/.credentials.json"; then
  echo '{"loggedIn":true,"email":"alice@example.test","subscriptionType":"max"}'
else
  echo '{"loggedIn":false}'
fi
"#,
        )
        .expect("install the test sign-in probe");
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))
            .expect("make the probe executable");
        fs::write(claude.join("current"), "1.0.0").expect("select the test installation");
        let identity = MachineAccount::Enrolled {
            key: MachineKeypair::from_secret([id; 32]).expect("test computer key"),
            machine_id: format!("machine-{id}"),
            account_id: "alice".to_owned(),
            email: None,
        };
        fs::write(data.join("ast_account.json"), identity.encode()).expect("enroll the computer");
        Engines::new(data)
    };

    let first = tempfile::tempdir().unwrap();
    let source = install_claude(first.path(), 1);
    let claude_dir = source.home(EngineId::Claude).join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::write(
        claude_dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"synthetic-login","refreshToken":"synthetic-refresh"}}"#,
    )
    .unwrap();
    fs::write(
        claude_dir.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"alice@example.test"}}"#,
    )
    .unwrap();

    let slot = Slot::primary(EngineId::Claude);
    let original = source.credential(&slot).await.unwrap().unwrap();
    synchronize(first.path(), &source, None, server.url())
        .await
        .unwrap();

    let second = tempfile::tempdir().unwrap();
    let joined = install_claude(second.path(), 2);
    assert!(joined.credential(&slot).await.unwrap().is_none());
    synchronize(second.path(), &joined, None, server.url())
        .await
        .unwrap();
    assert_eq!(
        joined.credential(&slot).await.unwrap().as_ref(),
        Some(&original)
    );
    assert!(matches!(
        joined.sign_in_state(EngineId::Claude),
        SignInState::SignedIn {
            account: Some(ref email),
            ..
        } if email == "alice@example.test"
    ));
}
