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

async fn login(engines: &Engines, slot: &Slot) -> Option<Login> {
    engines
        .credential(slot)
        .await
        .expect("read the engine login")
        .login()
        .cloned()
}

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
async fn the_next_sync_uses_the_new_enrollment_on_the_same_server() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = StubServer::serve(Router::new().route(
        "/v1/editor/credentials/list",
        post({
            let seen = Arc::clone(&seen);
            move |headers: HeaderMap| async move {
                seen.lock().unwrap().push(headers["x-ast-machine"].clone());
                Json(json!({"account_id":"alice","entries":[]}))
            }
        }),
    ))
    .await;
    let data = tempfile::tempdir().unwrap();
    let mut endpoint = Endpoint::new(server.url());
    let mut observed = Observed::default();
    let mut reports = Reports::default();
    for id in [1, 2] {
        let engines = enrolled(data.path(), id);
        synchronize(
            data.path(),
            &engines,
            Some(&mut observed),
            &mut reports,
            &mut endpoint,
        )
        .await
        .unwrap();
    }
    assert_eq!(seen.lock().unwrap().as_slice(), ["machine-1", "machine-2"]);
}

#[tokio::test]
async fn a_separate_process_consuming_a_removal_updates_the_running_editors_status() {
    let server = core().await;
    let data = tempfile::tempdir().unwrap();
    let service = signed_in(data.path());
    let mut observed = Observed::default();
    synchronize(
        data.path(),
        &service,
        Some(&mut observed),
        &mut Reports::default(),
        &mut Endpoint::new(server.url()),
    )
    .await
    .unwrap();
    let state = || service.sign_in_state(EngineId::Codex);
    assert!(matches!(state(), SignInState::SignedIn { .. }));
    let removed = StubServer::serve(Router::new().route("/v1/editor/credentials/list", post(|| async {
        Json(json!({"account_id":"alice","entries":[{"engine":"codex","seat":"primary","revision":2,"available":false}]}))
    }))).await;
    let mut replacement = Endpoint::new(removed.url());
    let cli = Engines::new(data.path());
    synchronize(
        data.path(),
        &cli,
        None,
        &mut Reports::default(),
        &mut replacement,
    )
    .await
    .unwrap();
    assert!(matches!(state(), SignInState::SignedIn { .. }));
    assert!(login(&cli, &Slot::primary(EngineId::Codex)).await.is_none());
    synchronize(
        data.path(),
        &service,
        Some(&mut observed),
        &mut Reports::default(),
        &mut replacement,
    )
    .await
    .unwrap();
    assert_eq!(state(), SignInState::SignedOut);
}

#[tokio::test]
async fn revocation_clears_imports_but_outages_preserve_them() {
    let core = core().await;
    let mut endpoint = Endpoint::new(core.url());
    let first = tempfile::tempdir().unwrap();
    let source = signed_in(first.path());
    let slot = Slot::primary(EngineId::Codex);
    let original = login(&source, &slot).await.unwrap();
    synchronize(
        first.path(),
        &source,
        None,
        &mut Reports::default(),
        &mut endpoint,
    )
    .await
    .unwrap();
    drop(source);
    let second = tempfile::tempdir().unwrap();
    let replacement = enrolled(second.path(), 2);
    assert!(login(&replacement, &slot).await.is_none());
    synchronize(
        second.path(),
        &replacement,
        None,
        &mut Reports::default(),
        &mut endpoint,
    )
    .await
    .unwrap();
    assert_eq!(login(&replacement, &slot).await.as_ref(), Some(&original));
    let state = fs::read_to_string(second.path().join("engine-logins/codex-primary.json")).unwrap();
    assert!(!state.contains("synthetic-login"));
    for (status, retained) in [
        (StatusCode::SERVICE_UNAVAILABLE, true),
        (StatusCode::UNAUTHORIZED, false),
    ] {
        let deny = StubServer::serve(Router::new().fallback(move || async move { status })).await;
        let mut rejected = Endpoint::new(deny.url());
        let result = synchronize(
            second.path(),
            &replacement,
            None,
            &mut Reports::default(),
            &mut rejected,
        )
        .await;
        assert!(
            matches!(result, Err(SyncError::Remote(RequestError::Refused { status: actual })) if actual == status)
        );
        assert_eq!(login(&replacement, &slot).await.is_some(), retained);
        let source = Engines::new(first.path());
        synchronize(
            first.path(),
            &source,
            None,
            &mut Reports::default(),
            &mut rejected,
        )
        .await
        .unwrap_err();
        assert_eq!(login(&source, &slot).await.as_ref(), Some(&original));
    }
    synchronize(
        second.path(),
        &replacement,
        None,
        &mut Reports::default(),
        &mut endpoint,
    )
    .await
    .unwrap();
    assert_eq!(login(&replacement, &slot).await, Some(original));
    fs::remove_file(second.path().join("ast_account.json")).unwrap();
    synchronize(
        second.path(),
        &replacement,
        None,
        &mut Reports::default(),
        &mut endpoint,
    )
    .await
    .unwrap();
    assert!(login(&replacement, &slot).await.is_none());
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

    let first = tempfile::tempdir().unwrap();
    let mut endpoint = Endpoint::new(server.url());
    let source = claude_computer(first.path(), 1);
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
    let original = login(&source, &slot).await.unwrap();
    synchronize(
        first.path(),
        &source,
        None,
        &mut Reports::default(),
        &mut endpoint,
    )
    .await
    .unwrap();

    let second = tempfile::tempdir().unwrap();
    let joined = claude_computer(second.path(), 2);
    assert!(login(&joined, &slot).await.is_none());
    synchronize(
        second.path(),
        &joined,
        None,
        &mut Reports::default(),
        &mut endpoint,
    )
    .await
    .unwrap();
    assert_eq!(login(&joined, &slot).await.as_ref(), Some(&original));
    assert!(matches!(
        joined.sign_in_state(EngineId::Claude),
        SignInState::SignedIn {
            account: Some(ref email),
            ..
        } if email == "alice@example.test"
    ));
}

type Address = (String, String);
type Held = (u32, Option<String>, Option<String>);

#[derive(Default)]
struct Slots {
    entries: std::collections::BTreeMap<Address, Held>,
}

type Fleet = Arc<Mutex<Slots>>;

fn address(body: &Value) -> Address {
    (
        body["engine"].as_str().expect("an engine").to_owned(),
        body["seat"].as_str().expect("a seat").to_owned(),
    )
}

async fn fleet_list(State(fleet): State<Fleet>) -> Json<Value> {
    let slots = fleet.lock().expect("read the test fleet");
    let entries: Vec<Value> = slots
        .entries
        .iter()
        .map(|((engine, seat), (revision, sealed, _))| {
            json!({"engine": engine, "seat": seat, "revision": revision, "available": sealed.is_some()})
        })
        .collect();
    Json(json!({"account_id": "alice", "entries": entries}))
}

async fn fleet_read(State(fleet): State<Fleet>, Json(body): Json<Value>) -> Json<Value> {
    let slots = fleet.lock().expect("read the test fleet");
    let (revision, sealed, _) = &slots.entries[&address(&body)];
    assert_eq!(body["revision"], *revision, "read a stale revision");
    Json(json!({"credential": sealed.as_ref().expect("an available login")}))
}

async fn fleet_write(
    State(fleet): State<Fleet>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let mut slots = fleet.lock().expect("write the test fleet");
    let entry = slots
        .entries
        .entry(address(&body))
        .or_insert((0, None, None));
    if body["previous"] != entry.0 {
        return Err(StatusCode::CONFLICT);
    }
    *entry = (
        entry.0 + 1,
        body["credential"].as_str().map(str::to_owned),
        None,
    );
    Ok(Json(json!({"revision": entry.0})))
}

async fn fleet_renew(
    State(fleet): State<Fleet>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    let machine = headers["x-ast-machine"]
        .to_str()
        .expect("ASCII machine id")
        .to_owned();
    let mut slots = fleet.lock().expect("write the test fleet");
    let granted = slots.entries.get_mut(&address(&body)).is_some_and(|entry| {
        let free = entry.2.as_ref().is_none_or(|holder| *holder == machine);
        let current = body["revision"] == entry.0 && entry.1.is_some();
        if free && current {
            entry.2 = Some(machine);
        }
        free && current
    });
    Json(json!({"granted": granted}))
}

async fn fleet() -> (StubServer, Fleet) {
    let state = Fleet::default();
    let router = Router::new()
        .route("/v1/editor/credentials/list", post(fleet_list))
        .route("/v1/editor/credentials/key", post(key))
        .route("/v1/editor/credentials/write", post(fleet_write))
        .route("/v1/editor/credentials/read", post(fleet_read))
        .route("/v1/editor/credentials/renew", post(fleet_renew))
        .with_state(Arc::clone(&state));
    (StubServer::serve(router).await, state)
}

const RENEWING_CLAUDE: &str = r#"#!/bin/sh
login="$CLAUDE_CONFIG_DIR/.credentials.json"
if [ "$1" = "-p" ]; then
  if grep -Eq '"expiresAt":1[,}]' "$login"; then
    printf '%s' '{"claudeAiOauth":{"accessToken":"oat-renewed","refreshToken":"ort-renewed","expiresAt":4102444800000}}' > "$login"
  fi
  echo '{"result":""}'
elif [ -f "$login" ] && grep -q '"accessToken":"[^"]' "$login"; then
  echo '{"loggedIn":true,"email":"alice@example.test","subscriptionType":"max"}'
else
  echo '{"loggedIn":false}'
fi
"#;

fn claude_computer(data: &Path, id: u8) -> Engines {
    let engine = EngineId::Claude;
    let claude = data.join("engines/claude");
    let binary = claude
        .join("versions/1.0.0")
        .join(forge_engines::host_entry(engine).expect("Claude binary for this host"));
    fs::create_dir_all(binary.parent().expect("binary folder"))
        .expect("create the test installation");
    fs::write(&binary, RENEWING_CLAUDE).expect("install the test Claude");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))
        .expect("make Claude executable");
    fs::write(claude.join("current"), "1.0.0").expect("select the test installation");
    let identity = MachineAccount::Enrolled {
        key: MachineKeypair::from_secret([id; 32]).expect("test computer key"),
        machine_id: format!("machine-{id}"),
        account_id: "alice".to_owned(),
        email: None,
    };
    fs::write(data.join("ast_account.json"), identity.encode()).expect("enroll the computer");
    Engines::new(data)
}

fn sign_in_claude(engines: &Engines, access: &str, expires_at: i64) {
    let folder = engines.home(EngineId::Claude).join(".claude");
    fs::create_dir_all(&folder).expect("create the Claude folder");
    fs::write(
        folder.join(".credentials.json"),
        json!({"claudeAiOauth": {"accessToken": access, "refreshToken": format!("ort-{access}"), "expiresAt": expires_at}}).to_string(),
    )
    .expect("save the Claude login");
    fs::write(
        folder.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"alice@example.test","accountUuid":"acc-alice"}}"#,
    )
    .expect("save the Claude account");
}

fn access_token(engines: &Engines) -> String {
    let text = fs::read_to_string(
        engines
            .home(EngineId::Claude)
            .join(".claude/.credentials.json"),
    )
    .expect("read the Claude login");
    let login: Value = serde_json::from_str(&text).expect("decode the Claude login");
    login["claudeAiOauth"]["accessToken"]
        .as_str()
        .expect("an access token")
        .to_owned()
}

async fn sync(data: &Path, engines: &Engines, reports: &mut Reports, url: &str) {
    synchronize(data, engines, None, reports, &mut Endpoint::new(url))
        .await
        .expect("sync engine sign-ins");
}

#[tokio::test]
async fn one_computer_renews_a_shared_login_before_it_expires_and_the_others_restore_it() {
    let (core, fleet) = fleet().await;
    let soon = artisan_api::now() + 10 * 60 * 1000;
    let (desk, mini) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let desktop = claude_computer(desk.path(), 1);
    sign_in_claude(&desktop, "oat-shared", soon);
    let mut reports = Reports::default();
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    let laptop = claude_computer(mini.path(), 2);
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(access_token(&laptop), "oat-shared");

    let slot = ("claude".to_owned(), "primary".to_owned());
    fleet.lock().unwrap().entries.get_mut(&slot).unwrap().2 = Some("machine-1".to_owned());
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(
        access_token(&laptop),
        "oat-shared",
        "renewed without the reservation"
    );
    assert_eq!(fleet.lock().unwrap().entries[&slot].0, 1);

    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    assert_eq!(access_token(&desktop), "oat-renewed");
    assert_eq!(fleet.lock().unwrap().entries[&slot].0, 2);
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(access_token(&laptop), "oat-renewed");
    assert!(reports.open.is_empty(), "{:?}", reports.open);
}

#[tokio::test]
async fn a_login_the_provider_revoked_is_replaced_by_the_synced_one_and_otherwise_reported() {
    let (core, _fleet) = fleet().await;
    let later = artisan_api::now() + 6 * 60 * 60 * 1000;
    let (desk, mini) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let desktop = claude_computer(desk.path(), 1);
    sign_in_claude(&desktop, "oat-first", later);
    let laptop = claude_computer(mini.path(), 2);
    let mut reports = Reports::default();
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    sync(mini.path(), &laptop, &mut reports, core.url()).await;

    let blank = |engines: &Engines| {
        fs::write(
            engines
                .home(EngineId::Claude)
                .join(".claude/.credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}"#,
        )
        .unwrap();
    };
    sign_in_claude(&desktop, "oat-second", later + 1);
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    blank(&laptop);
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(access_token(&laptop), "oat-second");
    assert!(matches!(
        laptop.sign_in_state(EngineId::Claude),
        SignInState::SignedIn { .. }
    ));

    blank(&laptop);
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(access_token(&laptop), "");
    let slot = Subject::Slot(Slot::primary(EngineId::Claude));
    assert!(
        reports.open[&slot].contains("sign in again"),
        "{:?}",
        reports.open
    );
    blank(&desktop);
    sign_in_claude(&desktop, "oat-third", later + 2);
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(access_token(&laptop), "oat-third");
    assert!(!reports.open.contains_key(&slot));
}

#[tokio::test]
async fn copies_of_one_account_that_rotated_apart_settle_on_the_newest() {
    let (core, fleet) = fleet().await;
    let later = artisan_api::now() + 6 * 60 * 60 * 1000;
    let (desk, mini) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let desktop = claude_computer(desk.path(), 1);
    sign_in_claude(&desktop, "oat-shared", later);
    let laptop = claude_computer(mini.path(), 2);
    let mut reports = Reports::default();
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    sync(mini.path(), &laptop, &mut reports, core.url()).await;

    sign_in_claude(&desktop, "oat-newer", later + 2_000);
    sign_in_claude(&laptop, "oat-older", later + 1_000);
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    sync(mini.path(), &laptop, &mut reports, core.url()).await;
    assert_eq!(access_token(&desktop), "oat-newer");
    assert_eq!(access_token(&laptop), "oat-newer");
    assert_eq!(
        fleet.lock().unwrap().entries[&("claude".to_owned(), "primary".to_owned())].0,
        3
    );
    let record =
        |data: &Path| fs::read_to_string(data.join("engine-logins/claude-primary.json")).unwrap();
    assert!(record(desk.path()).contains("Bound"));
    assert!(record(mini.path()).contains("Bound"));
}

fn save_account(home: &Path, access: &str, expires_at: i64, organization: &str) {
    let folder = home.join(".claude");
    fs::create_dir_all(&folder).expect("create the Claude folder");
    fs::write(
        folder.join(".credentials.json"),
        json!({"claudeAiOauth": {"accessToken": access, "refreshToken": access, "expiresAt": expires_at, "accountUuid": "acc-alice", "organizationUuid": organization}}).to_string(),
    )
    .expect("save the Claude login");
    fs::write(folder.join(".claude.json"), "{}").expect("save the Claude settings");
}

#[tokio::test]
async fn signing_in_to_the_same_account_again_leaves_one_account_with_the_newest_login() {
    let (core, fleet) = fleet().await;
    let later = artisan_api::now() + 6 * 60 * 60 * 1000;
    let (desk, mini) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let pool = desk.path().join("engines/claude/accounts");
    save_account(
        &pool.join("aaaaaaaaaaaa"),
        "oat-again",
        later + 1_000,
        "org-1",
    );
    save_account(&pool.join("bbbbbbbbbbbb"), "oat-work", later, "org-2");
    let desktop = claude_computer(desk.path(), 1);
    save_account(&desktop.home(EngineId::Claude), "oat-first", later, "org-1");
    let mut reports = Reports::default();
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    let laptop = claude_computer(mini.path(), 2);
    let mut seen = Observed::default();
    synchronize(
        mini.path(),
        &laptop,
        Some(&mut seen),
        &mut reports,
        &mut Endpoint::new(core.url()),
    )
    .await
    .unwrap();
    assert_eq!(laptop.pooled_account_ids(EngineId::Claude).len(), 2);

    merge_duplicates(desk.path(), &desktop).await;
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    synchronize(
        mini.path(),
        &laptop,
        Some(&mut seen),
        &mut reports,
        &mut Endpoint::new(core.url()),
    )
    .await
    .unwrap();
    for computer in [&desktop, &laptop] {
        assert_eq!(access_token(computer), "oat-again");
        let left = computer.pooled_account_ids(EngineId::Claude);
        assert_eq!(
            left.iter()
                .map(artisan_api::AccountId::as_str)
                .collect::<Vec<_>>(),
            ["bbbbbbbbbbbb"],
            "the same person's other organization keeps its own account"
        );
    }
    let slot = ("claude".to_owned(), "aaaaaaaaaaaa".to_owned());
    assert!(fleet.lock().unwrap().entries[&slot].1.is_none());
    merge_duplicates(desk.path(), &desktop).await;
    assert!(reports.open.is_empty(), "{:?}", reports.open);
}

#[tokio::test]
async fn a_renewed_login_is_shared_while_claude_is_still_busy_reading_usage() {
    let (core, fleet) = fleet().await;
    let desk = tempfile::tempdir().unwrap();
    let desktop = claude_computer(desk.path(), 1);
    let binary = desk
        .path()
        .join("engines/claude/versions/1.0.0")
        .join(forge_engines::host_entry(EngineId::Claude).unwrap());
    let lingering = RENEWING_CLAUDE.replace("  echo '{\"result\":\"\"}'", "  exec sleep 50");
    assert_ne!(lingering, RENEWING_CLAUDE);
    fs::write(&binary, lingering).unwrap();
    sign_in_claude(&desktop, "oat-shared", artisan_api::now() + 10 * 60 * 1000);
    let mut reports = Reports::default();
    sync(desk.path(), &desktop, &mut reports, core.url()).await;
    tokio::time::timeout(
        Duration::from_secs(30),
        sync(desk.path(), &desktop, &mut reports, core.url()),
    )
    .await
    .expect("the renewed login waited for the usage report");
    let slot = ("claude".to_owned(), "primary".to_owned());
    assert_eq!(fleet.lock().unwrap().entries[&slot].0, 2);
    assert_eq!(access_token(&desktop), "oat-renewed");
}

#[tokio::test(start_paused = true)]
async fn a_revoked_login_is_looked_up_often_at_first_and_then_at_the_normal_pace() {
    let mut reports = Reports::default();
    let slot = Subject::Slot(Slot::primary(EngineId::Claude));
    let pace = |reports: &Reports| reports.interval(tokio::time::Instant::now());
    assert_eq!(pace(&reports), INTERVAL);
    let revoked = SyncError::Revoked {
        engine: EngineId::Claude,
    };
    reports.failed(slot.clone(), &revoked);
    assert_eq!(pace(&reports), REVOKED_INTERVAL);
    tokio::time::advance(REVOKED_PATIENCE).await;
    reports.failed(slot.clone(), &revoked);
    assert_eq!(pace(&reports), INTERVAL);
    reports.succeeded(&slot);
    reports.failed(slot, &revoked);
    assert_eq!(pace(&reports), REVOKED_INTERVAL);
}
