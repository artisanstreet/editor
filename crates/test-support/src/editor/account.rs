use super::forge::HeldRequest;
use artisan_account::network::fleet::{Fleet, Preferences, Update};
use artisan_account::network::{
    AccountProfile, CoreSessionClient, Jwk, MachineEntry, SessionToken,
};
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use editor_core::client::RelayClientError;
use editor_core::{AeError, DialRelay, ForgeClient, RelayDialRequest, RunAe};
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

struct Session {
    profile: AccountProfile,
    clients: HashMap<String, ForgeClient>,
    next_ticket_refusal: Option<TicketRefusal>,
    refused_dials: HashMap<String, u32>,
    sync: SyncReply,
    pairing: Pairing,
    fleet: Fleet,
    fleet_writes: Vec<Vec<String>>,
    refused_fleet_keys: Vec<String>,
    failing_fleet_writes: Option<(StatusCode, u32)>,
}

#[derive(Clone)]
enum SyncReply {
    Answer,
    Fail(StatusCode),
    Hold(std::sync::Arc<std::sync::mpsc::SyncSender<HeldRequest>>),
}

struct Accounts {
    url: String,
    sessions: Mutex<HashMap<String, Session>>,
}

static ACCOUNTS: LazyLock<Accounts> = LazyLock::new(|| {
    let listener =
        std::net::TcpListener::bind("127.0.0.1:0").expect("bind the stub account service");
    listener
        .set_nonblocking(true)
        .expect("make the stub account service's socket non-blocking");
    let url = format!(
        "http://{}",
        listener
            .local_addr()
            .expect("read the stub account service's address")
    );
    let router = axum::Router::new()
        .route("/v1/me", get(me))
        .route("/v1/machines", get(list_machines))
        .route("/v1/machines/enrollments/claim", post(claim_computer))
        .route("/v1/machines/{machine}/rename", post(rename_computer))
        .route("/v1/config/fleet", get(read_fleet).post(write_fleet))
        .route("/v1/relay/quota", get(relay_quota))
        .route("/v1/relay/ticket", post(relay_ticket))
        .route("/v1/auth/magic/request", post(magic_request))
        .route("/v1/auth/magic/status", post(magic_status))
        .route("/v1/auth/magic/finalize", post(magic_finalize));
    editor_core::runtime::runtime().spawn(async move {
        let listener = tokio::net::TcpListener::from_std(listener)
            .expect("hand the stub account socket to tokio");
        axum::serve(listener, router)
            .await
            .expect("the stub account service stopped serving");
    });
    Accounts {
        url,
        sessions: Mutex::new(HashMap::new()),
    }
});

static NEXT_ACCOUNT: AtomicU64 = AtomicU64::new(1);

fn sessions() -> MutexGuard<'static, HashMap<String, Session>> {
    ACCOUNTS
        .sessions
        .lock()
        .expect("invariant: the stub account lock is never poisoned")
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::to_owned)
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Pairing {
    #[default]
    Idle,
    Requested,
    Claimed,
    Confirmed,
}

async fn claim_computer(
    headers: HeaderMap,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> Response {
    let Some(token) = bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let mut accounts = sessions();
    let Some(session) = accounts.get_mut(&token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if session.pairing != Pairing::Requested || body["code"] != "STUDIO22" {
        return StatusCode::CONFLICT.into_response();
    }
    session.pairing = Pairing::Claimed;
    axum::Json(serde_json::json!({"enrollment_id":"studio"})).into_response()
}

pub(super) fn upgrade_account(machine_id: &str) -> (String, &'static str, editor_core::Ae) {
    let account = open_account(Vec::new());
    let machine_id = machine_id.to_owned();
    let enrolled = enrolled_ae(account.account_id.clone(), machine_id.clone());
    let account_id = account.account_id;
    let ae = editor_core::Ae::new(ScriptedAe::new(move |args| {
        let phase = session(&account_id, |s| s.pairing);
        match args {
            ["pair", "--local", "--standalone=verify"] if phase == Pairing::Idle => Ok(String::new()),
            ["account", .., "status", "--json"] => match phase {
                Pairing::Idle => unenrolled_ae(args),
                Pairing::Requested => Ok(r#"{"enrolled":false,"status":"pending"}"#.to_owned()),
                Pairing::Claimed => Ok(serde_json::json!({"enrolled":false,"status":"claimed","account_id":account_id}).to_string()),
                Pairing::Confirmed => enrolled(args),
            },
            ["account", "--core", _, "enroll", "--json", ..] if phase == Pairing::Idle => {
                session(&account_id, |s| s.pairing = Pairing::Requested);
                Ok(r#"{"code":"Studio-22"}"#.to_owned())
            }
            ["account", .., "confirm", "--yes", "--account-id", id] if phase == Pairing::Claimed && *id == account_id => {
                session(&account_id, |s| {
                    s.pairing = Pairing::Confirmed;
                    s.profile.machines.push(machine(&machine_id, "Studio"));
                });
                Ok(String::new())
            }
            _ => Err(AeError::Failed {
                command: args.join(" "),
                detail: "unexpected step while upgrading a Local account".to_owned(),
            })
        }
    }));
    (account.email, account_url(), ae)
}

async fn read_fleet(headers: HeaderMap) -> Response {
    let Some(token) = bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    match sessions().get(&token) {
        Some(session) => axum::Json(&session.fleet).into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

async fn write_fleet(
    headers: HeaderMap,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> Response {
    let Some(token) = bearer(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let mut sessions = sessions();
    let Some(session) = sessions.get_mut(&token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let keys: Vec<String> = body["preferences"]
        .as_object()
        .expect("the Editor writes fleet preferences as an object")
        .keys()
        .cloned()
        .collect();
    session.fleet_writes.push(keys.clone());
    if let Some((status, remaining)) = &mut session.failing_fleet_writes
        && *remaining > 0
    {
        *remaining -= 1;
        return status.into_response();
    }
    if keys
        .iter()
        .any(|key| session.refused_fleet_keys.contains(key))
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({"error": {
                "code": "bad_request",
                "message": "invalid request",
                "request_id": "stub",
            }})),
        )
            .into_response();
    }
    let update: Update =
        serde_json::from_value(body).expect("the Editor writes a fleet update Core can read");
    if !update.initialize || session.fleet.revision == 0 {
        session.fleet.preferences.extend(update.preferences);
        session.fleet.revision += 1;
    }
    axum::Json(&session.fleet).into_response()
}

async fn me(headers: HeaderMap) -> Response {
    let session = bearer(&headers).and_then(|token| {
        sessions()
            .get(&token)
            .map(|session| (session.profile.clone(), session.sync.clone()))
    });
    match session {
        None => StatusCode::UNAUTHORIZED.into_response(),
        Some((profile, SyncReply::Answer)) => axum::Json(profile).into_response(),
        Some((_, SyncReply::Fail(status))) => {
            let code = match status {
                StatusCode::UNAUTHORIZED => "unauthorized",
                StatusCode::GONE => "gone",
                _ => "internal",
            };
            (
                status,
                axum::Json(serde_json::json!({"error": {"code": code, "message": "stub failure", "request_id": "stub"}})),
            )
                .into_response()
        }
        Some((_, SyncReply::Hold(held))) => {
            let (request, answer) =
                HeldRequest::hold(axum::http::Method::GET, "/v1/me".to_owned(), Bytes::new());
            assert!(
                held.send(request).is_ok(),
                "the test stopped holding account syncs"
            );
            match answer.await {
                Ok(response) => response,
                Err(_) => std::future::pending::<Response>().await,
            }
        }
    }
}

async fn rename_computer(
    headers: HeaderMap,
    axum::extract::Path(machine): axum::extract::Path<String>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> Response {
    let (Some(account), Some(label)) = (bearer(&headers), body["label"].as_str()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if rename_machine(&account, &machine, label) {
        axum::Json(serde_json::json!({ "label": label })).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "error": { "code": "not_found", "message": "That computer is no longer on your account." }
            })),
        )
            .into_response()
    }
}

pub fn rename_machine(account: &str, machine: &str, label: &str) -> bool {
    let mut sessions = sessions();
    let entry = sessions.get_mut(account).and_then(|session| {
        session
            .profile
            .machines
            .iter_mut()
            .find(|entry| entry.id == machine)
    });
    match entry {
        Some(entry) => {
            label.clone_into(&mut entry.label);
            true
        }
        None => false,
    }
}

pub fn forget_machine(account: &str, machine: &str) {
    sessions()
        .get_mut(account)
        .unwrap_or_else(|| panic!("invariant: account {account} was opened by the fixture"))
        .profile
        .machines
        .retain(|entry| entry.id != machine);
}

async fn list_machines(headers: HeaderMap) -> Response {
    let machines = bearer(&headers).and_then(|token| {
        sessions()
            .get(&token)
            .map(|session| session.profile.machines.clone())
    });
    match machines {
        Some(machines) => axum::Json(serde_json::json!({ "machines": machines })).into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

fn account_of_email(email: &str) -> Option<String> {
    email
        .trim()
        .strip_suffix("@example.invalid")
        .filter(|account| sessions().contains_key(*account))
        .map(str::to_owned)
}

async fn magic_request(axum::Json(body): axum::Json<serde_json::Value>) -> Response {
    match body["email"].as_str().and_then(account_of_email) {
        Some(account) => axum::Json(serde_json::json!({
            "request_id": account,
            "request_secret": "stub-secret",
            "expires_at": "2099-01-01T00:00:00.000Z",
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn magic_status(axum::Json(body): axum::Json<serde_json::Value>) -> Response {
    let Some(account) = body["requestId"].as_str().map(str::to_owned) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    axum::Json(serde_json::json!({
        "request_id": account,
        "status": "email_approved",
        "totp_required": false,
        "email": email_of(&account),
        "expires_at": "2099-01-01T00:00:00.000Z",
    }))
    .into_response()
}

async fn magic_finalize(axum::Json(body): axum::Json<serde_json::Value>) -> Response {
    let Some(account) = body["requestId"].as_str().map(str::to_owned) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    (
        [(
            header::SET_COOKIE,
            format!("ast_session={account}; Path=/; HttpOnly"),
        )],
        axum::Json(serde_json::json!({
            "session_id": account,
            "account_id": account,
            "expires_at": "2099-01-01T00:00:00.000Z",
            "totp_verified": false,
        })),
    )
        .into_response()
}

#[must_use]
pub fn email_of(account_id: &str) -> String {
    format!("{account_id}@example.invalid")
}

fn session<R>(account_id: &str, change: impl FnOnce(&mut Session) -> R) -> R {
    let mut sessions = sessions();
    let session = sessions
        .get_mut(account_id)
        .unwrap_or_else(|| panic!("invariant: account {account_id} was opened by the fixture"));
    change(session)
}

pub fn refuse_fleet_key(account_id: &str, key: &str) {
    session(account_id, |session| {
        session.refused_fleet_keys.push(key.to_owned());
    });
}

pub fn fail_fleet_writes(account_id: &str, status: StatusCode, times: u32) {
    session(account_id, |session| {
        session.failing_fleet_writes = Some((status, times));
    });
}

#[must_use]
pub fn fleet_writes(account_id: &str) -> Vec<Vec<String>> {
    session(account_id, |session| session.fleet_writes.clone())
}

pub fn fail_syncs(account_id: &str, status: StatusCode) {
    session(account_id, |session| session.sync = SyncReply::Fail(status));
}

pub fn hold_syncs(account_id: &str) -> HeldSyncs {
    let (sender, receiver) = std::sync::mpsc::sync_channel(64);
    session(account_id, |session| {
        session.sync = SyncReply::Hold(std::sync::Arc::new(sender));
    });
    HeldSyncs(receiver)
}

#[derive(Debug)]
pub struct HeldSyncs(std::sync::mpsc::Receiver<HeldRequest>);

impl HeldSyncs {
    #[track_caller]
    pub fn take(&self) -> HeldRequest {
        self.0
            .recv_timeout(crate::wait::LIVENESS)
            .expect("the Editor never synced the account")
    }

    pub fn wait(&self, limit: std::time::Duration) -> Option<HeldRequest> {
        self.0.recv_timeout(limit).ok()
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TicketRefusal {
    Quota,
    Forbidden,
}

pub fn refuse_next_ticket(account_id: &str, refusal: TicketRefusal) {
    session(account_id, |session| {
        session.next_ticket_refusal = Some(refusal);
    });
}

async fn relay_ticket(headers: HeaderMap) -> Response {
    let mut accounts = sessions();
    let Some(account) = bearer(&headers).and_then(|token| accounts.get_mut(&token)) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let (status, code) = match account.next_ticket_refusal.take() {
        Some(TicketRefusal::Quota) => (StatusCode::TOO_MANY_REQUESTS, "quota_exceeded"),
        Some(TicketRefusal::Forbidden) => (StatusCode::FORBIDDEN, "forbidden"),
        None => return axum::Json(serde_json::json!({"ticket": "rtk_stub"})).into_response(),
    };
    (
        status,
        axum::Json(serde_json::json!({
            "error": {"code": code, "message": "ticket refused", "request_id": "ticket"}
        })),
    )
        .into_response()
}

async fn relay_quota(headers: HeaderMap) -> Response {
    match bearer(&headers).filter(|token| sessions().contains_key(token)) {
        Some(_) => axum::Json(serde_json::json!({
            "plan": "free",
            "period": "2026-11",
            "bytes_used": 1_288_490_189_u64,
            "bytes_limit": 10_737_418_240_u64,
            "bytes_remaining": 9_448_928_051_u64,
            "resets_at": "2026-12-01T00:00:00.000Z",
        }))
        .into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

#[must_use]
pub(crate) fn account_url() -> &'static str {
    &ACCOUNTS.url
}

#[must_use]
pub(crate) fn machine(id: &str, label: &str) -> MachineEntry {
    MachineEntry {
        id: id.to_owned(),
        label: label.to_owned(),
        public_key: Jwk {
            kty: "OKP".to_owned(),
            crv: "Ed25519".to_owned(),
            x: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        },
        created_at: "2026-01-01T00:00:00.000Z".to_owned(),
        revoked_at: None,
        last_seen_at: None,
        endpoints: Vec::new(),
    }
}

#[must_use]
pub(crate) fn open_account(machines: Vec<MachineEntry>) -> AccountProfile {
    let account_id = format!(
        "acct_test{:020}",
        NEXT_ACCOUNT.fetch_add(1, Ordering::Relaxed)
    );
    let profile = AccountProfile {
        account_id: account_id.clone(),
        email: email_of(&account_id),
        display_name: "Test".to_owned(),
        username: None,
        avatar_url: None,
        totp_enrolled: false,
        machines,
        latest_config_version: None,
        country: None,
    };
    sessions().insert(
        account_id,
        Session {
            profile: profile.clone(),
            clients: HashMap::new(),
            next_ticket_refusal: None,
            refused_dials: HashMap::new(),
            sync: SyncReply::Answer,
            pairing: Pairing::default(),
            fleet: Fleet {
                revision: 0,
                preferences: Preferences::default(),
            },
            fleet_writes: Vec::new(),
            refused_fleet_keys: Vec::new(),
            failing_fleet_writes: None,
        },
    );
    profile
}

pub(crate) fn present_machine_key(account_id: &str, machine_id: &str, key: &str) {
    let mut sessions = sessions();
    let machine = sessions
        .get_mut(account_id)
        .and_then(|session| {
            session
                .profile
                .machines
                .iter_mut()
                .find(|machine| machine.id == machine_id)
        })
        .unwrap_or_else(|| {
            panic!("invariant: the fixture listed machine {machine_id} for account {account_id}")
        });
    key.clone_into(&mut machine.public_key.x);
}

pub(crate) fn add_machine(account_id: &str, entry: MachineEntry, client: ForgeClient) {
    let mut sessions = sessions();
    let session = sessions
        .get_mut(account_id)
        .unwrap_or_else(|| panic!("invariant: account {account_id} was opened by the fixture"));
    session
        .profile
        .machines
        .retain(|known| known.id != entry.id);
    session.clients.insert(entry.id.clone(), client);
    session.profile.machines.push(entry);
}

pub fn refuse_relay_dials(account_id: &str, machine_id: &str, times: u32) {
    sessions()
        .get_mut(account_id)
        .unwrap_or_else(|| panic!("invariant: account {account_id} was opened by the fixture"))
        .refused_dials
        .insert(machine_id.to_owned(), times);
}

#[derive(Debug, Clone, Copy)]
pub struct StubRelay;

impl DialRelay for StubRelay {
    fn dial(
        &self,
        request: RelayDialRequest,
        _core: CoreSessionClient,
        session: SessionToken,
    ) -> BoxFuture<'static, Result<ForgeClient, RelayClientError>> {
        let mut sessions = sessions();
        let known = sessions.get_mut(session.as_str());
        if let Some(refused) =
            known.and_then(|known| known.refused_dials.get_mut(request.machine_id()))
            && *refused > 0
        {
            *refused -= 1;
            return Box::pin(std::future::ready(Err(RelayClientError::Connect(
                artisan_account::connector::Unreached {
                    machine: request.machine_id().to_owned(),
                    failures: Vec::new(),
                },
            ))));
        }
        let client = sessions
            .get(session.as_str())
            .and_then(|known| known.clients.get(request.machine_id()).cloned())
            .unwrap_or_else(|| {
                panic!(
                    "invariant: the fixture registered a Forge for machine {}",
                    request.machine_id()
                )
            });
        Box::pin(std::future::ready(Ok(client)))
    }
}

pub struct ScriptedAe<F>(pub(crate) F);

impl<F> ScriptedAe<F>
where
    F: Fn(&[&str]) -> Result<String, AeError> + Send + Sync,
{
    pub const fn new(script: F) -> Self {
        Self(script)
    }
}

impl<F> std::fmt::Debug for ScriptedAe<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScriptedAe")
    }
}

impl<F> RunAe for ScriptedAe<F>
where
    F: Fn(&[&str]) -> Result<String, AeError> + Send + Sync,
{
    fn run(&self, args: Vec<String>) -> BoxFuture<'static, Result<String, AeError>> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Box::pin(std::future::ready((self.0)(&args)))
    }
    fn detach(&self, args: Vec<String>) -> Result<(), AeError> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        (self.0)(&args).map(drop)
    }
}

pub(crate) fn unenrolled_ae(args: &[&str]) -> Result<String, AeError> {
    match args {
        ["account", .., "status", "--json"] => {
            Ok(r#"{"enrolled":false,"status":"none"}"#.to_owned())
        }
        _ => Err(AeError::Failed {
            command: args.join(" "),
            detail: "component tests have no `ae`".to_owned(),
        }),
    }
}

pub(crate) fn enrolled_ae(
    account_id: String,
    machine_id: String,
) -> impl Fn(&[&str]) -> Result<String, AeError> + Send + Sync {
    move |args| match args {
        ["account", .., "status", "--json"] => Ok(serde_json::json!({
            "enrolled": true,
            "machine_id": machine_id,
            "account_id": account_id,
        })
        .to_string()),
        _ => Err(AeError::Failed {
            command: args.join(" "),
            detail: "component tests have no `ae`".to_owned(),
        }),
    }
}
