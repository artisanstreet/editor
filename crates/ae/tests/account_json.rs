use artisan_paths::App;
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{Method, StatusCode, Uri, header},
    response::IntoResponse,
};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use test_support::{
    http::StubServer,
    sandbox::{artisan_street, isolate},
};

const ENROLLMENT_ID: &str = "enr_test00000000000000000001";
const CODE: &str = "TESTCODE-ABCDEFGH";
const MACHINE_ID: &str = "mch_test00000000000000000001";
const ACCOUNT_ID: &str = "acct_test00000000000000000000";
const EMAIL: &str = "op@example.invalid";

fn ae() -> Command {
    Command::new(test_support::built_binary!("ae"))
}

pub(crate) fn isolated(command: &mut Command, home: &std::path::Path) -> std::io::Result<()> {
    isolate(command, home);
    let forge = App::Forge.dir_under(&artisan_street(home));
    std::fs::create_dir_all(&forge)?;
    std::fs::write(forge.join(App::Forge.binary_name()), [])
}

pub(crate) fn forge_data_dir(home: &std::path::Path) -> std::path::PathBuf {
    App::Forge.dir_under(&artisan_street(home)).join("data")
}

pub(crate) fn account_file(home: &std::path::Path) -> std::path::PathBuf {
    forge_data_dir(home).join("ast_account.json")
}

async fn fake_core() -> StubServer {
    StubServer::serve(
        Router::new()
            .fallback(answer)
            .with_state(Arc::new(AtomicUsize::new(0))),
    )
    .await
}

async fn answer(
    State(polls): State<Arc<AtomicUsize>>,
    method: Method,
    uri: Uri,
    _body: Bytes,
) -> impl IntoResponse {
    let path = uri
        .path_and_query()
        .map_or_else(|| uri.path(), |value| value.as_str());
    let (code, body) = route(method.as_str(), path, &polls);
    (code, [(header::CONNECTION, "close")], Json(body))
}

fn route(method: &str, path: &str, polls: &AtomicUsize) -> (StatusCode, serde_json::Value) {
    if method == "POST" && path == "/v1/machines/enrollments" {
        (
            StatusCode::CREATED,
            serde_json::json!({
                "enrollment_id": ENROLLMENT_ID,
                "code": CODE,
                "expires_at": "2030-01-01T00:00:00.000Z",
                "key_fingerprint": "test-fingerprint",
            }),
        )
    } else if method == "GET"
        && path.starts_with("/v1/machines/enrollments/")
        && path.ends_with("/status")
    {
        if polls.fetch_add(1, Ordering::SeqCst) == 0 {
            (
                StatusCode::OK,
                serde_json::json!({
                    "enrollment_id": ENROLLMENT_ID,
                    "status": "pending",
                    "expires_at": "2030-01-01T00:00:00.000Z",
                }),
            )
        } else {
            (
                StatusCode::OK,
                serde_json::json!({
                    "enrollment_id": ENROLLMENT_ID,
                    "status": "claimed",
                    "account_id": ACCOUNT_ID,
                    "email": EMAIL,
                    "display_name": "Op",
                    "expires_at": "2030-01-01T00:00:00.000Z",
                }),
            )
        }
    } else if method == "GET" && path == "/v1/machines" {
        let entry = |id: &str, label: &str, revoked: Option<&str>| {
            serde_json::json!({
                "id": id, "label": label,
                "created_at": "2026-06-01T00:00:00Z", "revoked_at": revoked,
                "public_key": {"kty": "OKP", "crv": "Ed25519", "x": "not-for-display"}
            })
        };
        (
            StatusCode::OK,
            serde_json::json!({"machines": [
                entry("mch_test00000000000000000003", "Old", Some("2026-11-07T00:00:00Z")),
                entry("mch_test00000000000000000002", "Studio\nMac", None),
                entry(MACHINE_ID, "Laptop", None)
            ]}),
        )
    } else if method == "GET" && path == "/v1/config/bundles/latest" {
        (StatusCode::OK, serde_json::json!({ "bundle": null }))
    } else if method == "POST" && path == "/v1/machines/enrollments/confirm" {
        (
            StatusCode::OK,
            serde_json::json!({
                "machine_id": MACHINE_ID,
                "account_id": ACCOUNT_ID,
            }),
        )
    } else {
        (
            StatusCode::NOT_FOUND,
            serde_json::json!({"error":"not found"}),
        )
    }
}

pub(crate) fn run(home: &std::path::Path, args: &[&str]) -> std::io::Result<Output> {
    let mut command = ae();
    command.args(args);
    isolated(&mut command, home)?;
    command.output()
}

pub(crate) fn stdout_json(output: &Output) -> serde_json::Result<serde_json::Value> {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[expect(
    clippy::too_many_lines,
    reason = "one account enrollment lifecycle is exercised against a shared server"
)]
async fn enroll_status_confirm_json_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_owned();
    let fake = fake_core().await;
    let core = fake.url();

    let null = stdout_json(&run(&home, &["account", "status", "--json"]).unwrap()).unwrap();
    assert_eq!(
        null,
        serde_json::json!({
            "enrolled":false,"enrollment_id":null,"status":"none",
            "account_id":null,"email":null,"display_name":null
        })
    );

    let enrolled = stdout_json(
        &run(
            &home,
            &[
                "account",
                "--core",
                core,
                "enroll",
                "--json",
                "--label",
                "test-forge",
            ],
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        enrolled,
        serde_json::json!({
            "code":CODE,"enrollment_id":ENROLLMENT_ID,
            "expires_at":"2030-01-01T00:00:00.000Z","key_fingerprint":"test-fingerprint"
        })
    );
    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(account_file(&home)).unwrap()).unwrap();
    let secret = file["secret_b64u"].as_str().unwrap().to_owned();
    let public = file["public_b64u"].as_str().unwrap().to_owned();
    let stdout = serde_json::to_string(&enrolled).unwrap();
    assert!(
        !stdout.contains(&secret),
        "stdout must not carry the secret"
    );
    assert!(!stdout.contains(&public), "stdout must not carry the key");

    let pending =
        stdout_json(&run(&home, &["account", "--core", core, "status", "--json"]).unwrap())
            .unwrap();
    assert_eq!(
        pending,
        serde_json::json!({
            "enrolled":false,"enrollment_id":ENROLLMENT_ID,"status":"pending",
            "account_id":null,"email":null,"display_name":null
        })
    );

    let claimed =
        stdout_json(&run(&home, &["account", "--core", core, "status", "--json"]).unwrap())
            .unwrap();
    assert_eq!(
        claimed,
        serde_json::json!({
            "enrolled":false,"enrollment_id":ENROLLMENT_ID,"status":"claimed",
            "account_id":ACCOUNT_ID,"email":EMAIL,"display_name":"Op"
        })
    );

    let confirmed = run(
        &home,
        &[
            "account",
            "--core",
            core,
            "confirm",
            "--json",
            "--yes",
            "--account-id",
            ACCOUNT_ID,
        ],
    )
    .unwrap();
    assert!(
        confirmed.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&confirmed.stderr)
    );
    let bound = stdout_json(&run(&home, &["account", "status", "--json"]).unwrap()).unwrap();
    assert_eq!(stdout_json(&confirmed).unwrap(), bound);
    assert_eq!(
        bound,
        serde_json::json!({
            "enrolled":true,"machine_id":MACHINE_ID,"account_id":ACCOUNT_ID
        })
    );

    let human = run(&home, &["account", "--core", core, "status"]).unwrap();
    assert!(human.status.success());
    assert!(
        String::from_utf8_lossy(&human.stdout).contains(MACHINE_ID),
        "human status names the machine"
    );

    let refused = run(&home, &["account", "--core", core, "enroll", "--json"]).unwrap();
    assert!(!refused.status.success(), "replacement must be explicit");
    let rejection: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(rejection["error"]["code"], "enroll");
    let replaced = stdout_json(
        &run(
            &home,
            &["account", "--core", core, "enroll", "--json", "--replace"],
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(replaced["code"], CODE);
    let replacement: serde_json::Value =
        serde_json::from_slice(&std::fs::read(account_file(&home)).unwrap()).unwrap();
    assert_ne!(
        replacement["secret_b64u"], secret,
        "revoked keys cannot be reused"
    );
    assert_ne!(
        replacement["public_b64u"], public,
        "the machine key must rotate"
    );
    assert!(
        replacement.get("machine_id").is_none(),
        "old binding must clear"
    );
    assert!(
        replacement.get("account_id").is_none(),
        "old account must clear"
    );
    let confirmed = run(
        &home,
        &[
            "account",
            "--core",
            core,
            "confirm",
            "--yes",
            "--account-id",
            ACCOUNT_ID,
        ],
    )
    .unwrap();
    assert!(
        confirmed.status.success(),
        "replacement must confirm: {}",
        String::from_utf8_lossy(&confirmed.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn syncing_with_forge_stopped_reaches_core_instead_of_crashing() {
    let home = tempfile::tempdir().unwrap();
    let core = fake_core().await;
    pair(home.path());

    let output = run(home.path(), &["account", "--core", core.url(), "sync"]).unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("Core has no config bundle yet"),
        "stderr: {stderr}"
    );
}

fn pair(home: &std::path::Path) {
    use base64::Engine as _;
    let key = artisan_account::MachineKeypair::generate().expect("generate test machine key");
    let account = serde_json::json!({
        "secret_b64u": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.secret()),
        "public_b64u": key.public_b64u(),
        "machine_id": MACHINE_ID,
        "account_id": ACCOUNT_ID,
    });
    let path = account_file(home);
    std::fs::create_dir_all(path.parent().expect("account directory"))
        .expect("create account directory");
    std::fs::write(&path, account.to_string()).expect("write test account");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn account_computers_distinguishes_this_machine_and_omits_revoked_entries_and_keys() {
    let home = tempfile::tempdir().unwrap();
    let core = fake_core().await;
    let command = ["account", "--core", core.url(), "computers", "--json"];
    let unpaired = run(home.path(), &command).unwrap();
    assert!(!unpaired.status.success());
    let error: serde_json::Value = serde_json::from_slice(&unpaired.stdout).unwrap();
    assert_eq!(error["error"]["code"], "computers");
    pair(home.path());
    let list = stdout_json(&run(home.path(), &command).unwrap()).unwrap();
    assert_eq!(
        list,
        serde_json::json!([
            {"id": MACHINE_ID, "label": "Laptop", "current": true},
            {"id": "mch_test00000000000000000002", "label": "Studio\nMac", "current": false}
        ])
    );
    let output = run(home.path(), &command[..4]).unwrap();
    assert!(output.status.success());
    let table = String::from_utf8(output.stdout).unwrap();
    assert!(table.contains("Laptop"));
    assert!(table.contains("Studio Mac"));
    assert!(!table.contains("not-for-display"));
    assert!(!table.contains("Old"));
}

#[test]
fn standalone_pairing_refuses_a_forge_listening_on_every_interface() {
    for listen in ["0.0.0.0:47900", "[::]:47900"] {
        let dir = tempfile::tempdir().unwrap();
        let data = forge_data_dir(dir.path());
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("config.json"),
            serde_json::json!({ "listen": listen }).to_string(),
        )
        .unwrap();
        for flag in ["--standalone=verify", "--standalone"] {
            let output = run(dir.path(), &["pair", "--local", flag]).unwrap();
            assert!(!output.status.success(), "{listen} {flag}");
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr).contains("loopback"));
        }
    }
}
