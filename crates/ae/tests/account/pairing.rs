use crate::account_json::{account_file, command, forge_data_dir, run, stdout_json};
use artisan_account::{MachineAccount, MachineKeypair};
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse as _, Response};
use serde_json::json;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};

const ACCOUNT: &str = "acct_test00000000000000000001";
const OTHER_ACCOUNT: &str = "acct_test00000000000000000002";
const PAIRED: &str = "mch_test00000000000000000001";
const ADDED: &str = "mch_test00000000000000000002";
const EMAIL: &str = "op@example.invalid";
const CODE: &str = "TESTCODE";
const SESSION: &str = "session-secret";

#[derive(Default)]
struct Account {
    machines: Vec<&'static str>,
    calls: Vec<String>,
}

type Shared = Arc<Mutex<Account>>;

struct Core {
    url: String,
    account: Shared,
    _runtime: tokio::runtime::Runtime,
}

#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
impl Core {
    fn with_machines(machines: &[&'static str]) -> Self {
        let account = Arc::new(Mutex::new(Account {
            machines: machines.to_vec(),
            calls: Vec::new(),
        }));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .fallback(answer)
            .with_state(Arc::clone(&account));
        runtime.spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            url,
            account,
            _runtime: runtime,
        }
    }

    fn calls(&self, path: &str) -> usize {
        let account = self.account.lock().unwrap();
        account.calls.iter().filter(|call| *call == path).count()
    }

    fn machines(&self) -> Vec<&'static str> {
        self.account.lock().unwrap().machines.clone()
    }

    fn ae(&self, home: &Path, args: &[&str]) -> Output {
        let mut all = vec!["account", "--core", &self.url];
        all.extend(args);
        run(home, &all).unwrap()
    }

    fn login(&self, home: &Path) -> String {
        let output = self.ae(
            home,
            &["login", "--email", EMAIL, "--label", "server", "--yes"],
        );
        let said = said(&output);
        assert!(output.status.success(), "{said}");
        said
    }
}

fn refused(status: StatusCode, code: &str) -> Response {
    let body = json!({"error": {"code": code, "message": code, "request_id": "req_1"}});
    (status, axum::Json(body)).into_response()
}

#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
async fn answer(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let mut account = shared.lock().unwrap();
    let path = uri.path().to_owned();
    account.calls.push(path.clone());
    let signed_in = headers
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value == format!("Bearer {SESSION}").as_str());
    let machine = headers
        .get("x-ast-machine")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = match (method.as_str(), path.as_str()) {
        ("POST", "/v1/auth/magic/request") => json!({
            "request_id": "mlr_1", "request_secret": "s", "expires_at": "2030-01-01T00:00:00.000Z",
        }),
        ("POST", "/v1/auth/magic/status") => json!({
            "request_id": "mlr_1", "status": "email_approved", "totp_required": false,
            "email": EMAIL, "expires_at": "2030-01-01T00:00:00.000Z",
        }),
        ("POST", "/v1/auth/magic/finalize" | "/v1/auth/desktop/redeem") => {
            let body = json!({
                "session_id": "ses_1", "account_id": ACCOUNT,
                "expires_at": "2030-01-01T00:00:00.000Z", "totp_verified": false,
            });
            let cookie = format!("ast_session={SESSION}; HttpOnly");
            return ([(header::SET_COOKIE, cookie)], axum::Json(body)).into_response();
        }
        ("GET", "/v1/me") if signed_in => {
            let machines: Vec<_> = account.machines.iter().map(|id| listed(id)).collect();
            json!({
                "account_id": ACCOUNT, "email": EMAIL, "display_name": "Op",
                "totp_enrolled": false, "machines": machines,
            })
        }
        ("GET", "/v1/machines") => {
            if !account
                .machines
                .iter()
                .any(|id| Some(*id) == machine.as_deref())
            {
                return refused(StatusCode::UNAUTHORIZED, "unauthorized");
            }
            let machines: Vec<_> = account.machines.iter().map(|id| listed(id)).collect();
            json!({"machines": machines})
        }
        ("POST", "/v1/machines/enrollments") => json!({
            "enrollment_id": "enr_1", "code": CODE,
            "expires_at": "2030-01-01T00:00:00.000Z", "key_fingerprint": "f",
        }),
        ("POST", "/v1/machines/enrollments/claim") if signed_in => {
            json!({"enrollment_id": "enr_1", "status": "claimed"})
        }
        ("POST", "/v1/machines/enrollments/confirm") => {
            account.machines.push(ADDED);
            json!({"machine_id": ADDED, "account_id": ACCOUNT})
        }
        ("POST", "/v1/machines/self/revoke") => {
            let known = account.machines.len();
            account
                .machines
                .retain(|id| Some(*id) != machine.as_deref());
            if account.machines.len() == known {
                return refused(StatusCode::UNAUTHORIZED, "unauthorized");
            }
            json!({"revoked": true})
        }
        ("POST", "/v1/sessions/current/revoke") if signed_in => json!({"revoked": true}),
        _ => return refused(StatusCode::NOT_FOUND, "not_found"),
    };
    axum::Json(body).into_response()
}

fn listed(id: &str) -> serde_json::Value {
    json!({
        "id": id, "label": "server", "created_at": "2029-01-01T00:00:00.000Z",
        "public_key": {"kty": "OKP", "crv": "Ed25519", "x": "x"},
    })
}

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
fn paired_on(home: &Path, account_id: &str) -> Vec<u8> {
    let saved = MachineAccount::Enrolled {
        key: MachineKeypair::generate().unwrap(),
        machine_id: PAIRED.to_owned(),
        account_id: account_id.to_owned(),
        email: None,
    }
    .encode();
    let path = account_file(home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, &saved).unwrap();
    saved
}

#[expect(
    clippy::unwrap_used,
    reason = "a test fixture; a failure fails the test"
)]
fn bound(home: &Path) -> serde_json::Value {
    stdout_json(&run(home, &["account", "status", "--json"]).unwrap()).unwrap()
}

#[test]
fn signing_in_pairs_this_computer_and_leaves_no_session_behind() {
    let home = tempfile::tempdir().unwrap();
    let core = Core::with_machines(&[PAIRED]);

    let told = core.login(home.path());

    assert!(!told.contains(CODE), "nobody needs the code: {told}");
    assert_eq!(bound(home.path())["machine_id"], ADDED);
    assert_eq!(core.machines(), [PAIRED, ADDED]);
    assert_eq!(core.calls("/v1/sessions/current/revoke"), 1);
    let saved = std::fs::read_to_string(account_file(home.path())).unwrap();
    assert!(
        !saved.contains(SESSION),
        "a server keeps no account session"
    );

    let shown = said(&core.ae(home.path(), &[]));
    assert!(
        shown.contains("server is paired with op@example.invalid"),
        "{shown}"
    );
    for flag in ["--standalone=verify", "--standalone"] {
        let denied = run(home.path(), &["pair", "--local", flag]).unwrap();
        assert!(!denied.status.success());
        assert!(said(&denied).contains("Artisan Cloud"));
    }
}

#[test]
fn signing_in_through_the_browser_pairs_without_sending_an_email() {
    let home = tempfile::tempdir().unwrap();
    let core = Core::with_machines(&[]);
    let mut command = command(
        home.path(),
        &[
            "account", "--core", &core.url, "login", "--with", "github", "--label", "server",
            "--yes",
        ],
    )
    .unwrap();
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut told = BufReader::new(child.stderr.take().unwrap()).lines();
    let link = told
        .by_ref()
        .map(Result::unwrap)
        .find(|line| line.contains("/desktop?"))
        .unwrap();
    let field = |name: &str| {
        link.split(['?', '&'])
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
            .unwrap()
    };
    assert_eq!(field("provider"), "github");

    let mut browser = TcpStream::connect(format!("127.0.0.1:{}", field("port"))).unwrap();
    write!(
        browser,
        "GET /callback?code=granted&state={} HTTP/1.1\r\n\r\n",
        field("state")
    )
    .unwrap();
    let rest: Vec<String> = told.map(Result::unwrap).collect();

    assert!(child.wait().unwrap().success(), "{rest:?}");
    assert_eq!(bound(home.path())["machine_id"], ADDED);
    assert_eq!(core.calls("/v1/auth/desktop/redeem"), 1);
    assert_eq!(core.calls("/v1/auth/magic/request"), 0);
    assert_eq!(core.calls("/v1/sessions/current/revoke"), 1);
}

#[test]
fn signing_in_on_a_paired_computer_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let saved = paired_on(home.path(), ACCOUNT);
    let core = Core::with_machines(&[PAIRED]);

    let told = core.login(home.path());

    assert!(told.contains("already paired"), "{told}");
    assert_eq!(std::fs::read(account_file(home.path())).unwrap(), saved);
    assert_eq!(core.calls("/v1/machines/enrollments"), 0);
    assert_eq!(core.calls("/v1/sessions/current/revoke"), 1);
}

#[test]
fn a_computer_removed_from_the_account_pairs_again() {
    let home = tempfile::tempdir().unwrap();
    paired_on(home.path(), ACCOUNT);
    let core = Core::with_machines(&[]);
    let shown = said(&core.ae(home.path(), &[]));
    assert!(shown.contains("was removed from its account"), "{shown}");

    core.login(home.path());

    assert_eq!(bound(home.path())["machine_id"], ADDED);
    assert_eq!(core.machines(), [ADDED]);
}

#[test]
fn moving_to_another_account_leaves_the_old_one() {
    let home = tempfile::tempdir().unwrap();
    paired_on(home.path(), OTHER_ACCOUNT);
    let core = Core::with_machines(&[PAIRED]);

    core.login(home.path());

    assert_eq!(bound(home.path())["account_id"], ACCOUNT);
    assert_eq!(core.machines(), [ADDED]);
}

#[test]
fn signing_in_without_a_terminal_needs_yes_before_any_email_is_sent() {
    let home = tempfile::tempdir().unwrap();
    let core = Core::with_machines(&[]);

    let refused = core.ae(home.path(), &["login", "--email", EMAIL]);

    assert!(!refused.status.success());
    assert!(said(&refused).contains("--yes"));
    assert_eq!(core.calls("/v1/auth/magic/request"), 0);
    assert!(!account_file(home.path()).exists());
}

#[test]
fn signing_out_takes_this_computer_off_the_account() {
    let home = tempfile::tempdir().unwrap();
    paired_on(home.path(), ACCOUNT);
    let core = Core::with_machines(&[PAIRED, ADDED]);

    let output = core.ae(home.path(), &["logout", "--yes"]);

    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(core.machines(), [ADDED]);
    assert!(!account_file(home.path()).exists());
    assert!(forge_data_dir(home.path()).is_dir());
}

#[test]
fn signing_out_of_an_account_that_already_removed_this_computer_succeeds() {
    let home = tempfile::tempdir().unwrap();
    paired_on(home.path(), ACCOUNT);
    let core = Core::with_machines(&[]);

    let output = core.ae(home.path(), &["logout", "--yes"]);

    assert!(output.status.success(), "{}", said(&output));
    assert!(!account_file(home.path()).exists());
}

#[test]
fn signing_out_while_core_is_unreachable_stays_paired() {
    let home = tempfile::tempdir().unwrap();
    let saved = paired_on(home.path(), ACCOUNT);

    let output = run(
        home.path(),
        &["account", "--core", "http://127.0.0.1:1", "logout", "--yes"],
    )
    .unwrap();

    assert!(!output.status.success());
    assert!(said(&output).contains("still paired"));
    assert_eq!(std::fs::read(account_file(home.path())).unwrap(), saved);
}
