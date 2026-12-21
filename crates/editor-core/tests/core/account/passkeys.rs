#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "passkeys/desktop.rs"]
mod desktop;
use artisan_account::network::{
    passkeys::{Assertion, Bytes, CreationChallenge, Registration, SignInChallenge},
    settings::{Change, Method},
};
use axum::{
    Router,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use editor_core::{
    Ae, Clock, Core, EditorFiles, RelayRoute, Services, Wsl,
    account::{
        AccountPhase,
        passkeys::{PasskeyPrompt, PromptError, PromptPasskeys},
    },
    runtime::{BoxFuture, runtime},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering};
use test_support::{
    editor::{account::ScriptedAe, wsl::RecordedWsl},
    http::StubServer,
    wait::{LIVENESS, wait_until},
};

#[derive(Clone, Default)]
struct Prompt {
    dismiss: Arc<AtomicBool>,
}

impl Prompt {
    fn answer<T: Send + 'static>(&self, answer: T) -> BoxFuture<'static, Result<T, PromptError>> {
        let dismissed = self.dismiss.load(Ordering::SeqCst);
        Box::pin(async move {
            if dismissed {
                Err(PromptError::Dismissed)
            } else {
                Ok(answer)
            }
        })
    }
}

impl PromptPasskeys for Prompt {
    fn create(
        &self,
        challenge: &CreationChallenge,
    ) -> BoxFuture<'static, Result<Registration, PromptError>> {
        assert_eq!(
            challenge.user.id,
            Bytes(vec![251, 255]),
            "the user handle must survive base64url"
        );
        self.answer(Registration {
            id: Bytes(vec![1]),
            client_data_json: challenge.challenge.clone(),
            attestation_object: Bytes(vec![2]),
        })
    }

    fn sign(
        &self,
        challenge: &SignInChallenge,
    ) -> BoxFuture<'static, Result<Assertion, PromptError>> {
        self.answer(Assertion {
            id: Bytes(vec![1]),
            client_data_json: challenge.challenge.clone(),
            authenticator_data: Bytes(vec![3]),
            signature: Bytes(vec![4]),
            user_handle: Bytes(vec![5]),
        })
    }
}

fn open(core_url: &str, prompt: Prompt, dir: &std::path::Path) -> Core {
    Core::with_services(
        EditorFiles {
            dir: dir.to_owned(),
        },
        Services::new(
            core_url,
            Ae::new(ScriptedAe::new(|args| {
                Err(editor_core::AeError::Failed {
                    command: args.join(" "),
                    detail: "no ae".to_owned(),
                })
            })),
            RelayRoute::Off,
            Clock::system(),
            Wsl::new(RecordedWsl),
        )
        .with_passkeys(PasskeyPrompt::available(prompt)),
    )
    .expect("open the editor core")
}

fn sign_in_server() -> Router {
    Router::new()
        .route(
            "/v1/auth/passkey/options",
            post(|| async {
                json!({"request_id": "sign", "challenge": "-_8", "rp_id": "example.test"})
                    .to_string()
            }),
        )
        .route(
            "/v1/auth/passkey/finish",
            post(|body: String| async move {
                let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
                assert_eq!(
                    body,
                    json!({
                        "request_id": "sign",
                        "credential": {
                            "id": "AQ", "client_data_json": "-_8", "authenticator_data": "Aw",
                            "signature": "BA", "user_handle": "BQ"
                        }
                    }),
                    "Core needs every part of the signed answer"
                );
                (
                    [(header::SET_COOKIE, "ast_session=fresh; HttpOnly; Path=/")],
                    json!({
                        "session_id": "ses", "account_id": "acc",
                        "expires_at": "2099-01-01T00:00:00Z", "totp_verified": true
                    })
                    .to_string(),
                )
            }),
        )
        .route(
            "/v1/me",
            get(|headers: HeaderMap| async move {
                if headers[header::AUTHORIZATION] != "Bearer fresh" {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                json!({
                    "account_id": "acc", "email": "user@example.test",
                    "display_name": "User", "totp_enrolled": false
                })
                .to_string()
                .into_response()
            }),
        )
}

fn account_server(added: Arc<Mutex<Vec<Value>>>) -> Router {
    let listed = Arc::clone(&added);
    let removed = Arc::clone(&added);
    sign_in_server()
        .route(
            "/v1/account/passkeys/options",
            post(|body: String| async move {
                assert_eq!(
                    body, r#"{"totp_code":"012345"}"#,
                    "a protected account sends its code along"
                );
                json!({
                    "request_id": "create", "challenge": "-_8", "rp_id": "example.test",
                    "rp_name": "Example",
                    "user": {"id": "-_8", "name": "user@example.test", "display_name": "User"},
                    "exclude": ["AQ"]
                })
                .to_string()
            }),
        )
        .route(
            "/v1/account/passkeys",
            post(move |body: String| async move {
                added
                    .lock()
                    .expect("nobody panics holding the list")
                    .push(serde_json::from_str(&body).expect("the passkey is JSON"));
                "{}"
            })
            .get(move || async move {
                let passkeys: Vec<Value> = listed
                    .lock()
                    .expect("nobody panics holding the list")
                    .iter()
                    .map(|added| {
                        json!({
                            "id": "key", "name": added["name"],
                            "created_at": "2026-12-01T00:00:00.5Z", "last_used_at": null
                        })
                    })
                    .collect();
                json!({ "passkeys": passkeys }).to_string()
            }),
        )
        .route(
            "/v1/account/passkeys/key/revoke",
            post(move || async move {
                removed
                    .lock()
                    .expect("nobody panics holding the list")
                    .clear();
                "{}"
            }),
        )
        .route("/v1/account/profile", get(|| async { r#"{"phone":null}"# }))
        .route(
            "/v1/account/sign-in-methods",
            get(|| async { r#"{"methods":[]}"# }),
        )
        .route("/v1/sessions", get(|| async { r#"{"sessions":[]}"# }))
        .route(
            "/v1/account/deletion",
            get(|| async { r#"{"status":"none"}"# }),
        )
}

#[test]
fn a_passkey_signs_in_and_can_be_added_and_removed_from_the_account() {
    let added = Arc::default();
    let server = runtime().block_on(StubServer::serve(account_server(Arc::clone(&added))));
    let directory = tempfile::tempdir().unwrap();
    let mut core = open(server.url(), Prompt::default(), directory.path());
    core.account_mut().sign_in_with_passkey();
    wait_until("the passkey signs the account in", LIVENESS, || {
        core.drain();
        core.account().profile().is_some()
    });

    core.account_mut()
        .add_passkey("Phone".to_owned(), Some("012345".to_owned()));
    let passkeys = |core: &Core| {
        core.account()
            .management()
            .settings()
            .and_then(|settings| settings.passkeys.clone())
    };
    wait_until("the new passkey is listed", LIVENESS, || {
        core.drain();
        passkeys(&core).is_some_and(|list| !list.is_empty())
    });
    assert_eq!(
        added.lock().unwrap()[0],
        json!({
            "request_id": "create", "name": "Phone",
            "credential": {"id": "AQ", "client_data_json": "-_8", "attestation_object": "Ag"}
        })
    );

    let listed = passkeys(&core).unwrap();
    assert_eq!(listed[0].name, "Phone");
    core.account_mut()
        .manage(Change::RemovePasskey(listed[0].id.clone(), None));
    wait_until("the removed passkey leaves the list", LIVENESS, || {
        core.drain();
        passkeys(&core).is_some_and(|list| list.is_empty())
    });
}

#[test]
fn dismissing_the_prompt_returns_to_the_sign_in_form_without_an_error() {
    let server = runtime().block_on(StubServer::serve(account_server(Arc::default())));
    let directory = tempfile::tempdir().unwrap();
    let prompt = Prompt::default();
    prompt.dismiss.store(true, Ordering::SeqCst);
    let mut core = open(server.url(), prompt, directory.path());
    core.account_mut().sign_in_with_passkey();
    assert!(matches!(core.account().phase(), AccountPhase::Passkey));
    wait_until("the dismissed prompt closes", LIVENESS, || {
        core.drain();
        !matches!(core.account().phase(), AccountPhase::Passkey)
    });
    assert!(matches!(
        core.account().phase(),
        AccountPhase::SignedOut { ended: None }
    ));
}

#[test]
fn an_unknown_passkey_says_how_to_sign_in_instead() {
    let refused = Router::new()
        .route(
            "/v1/auth/passkey/options",
            post(|| async {
                json!({"request_id": "sign", "challenge": "-_8", "rp_id": "example.test"})
                    .to_string()
            }),
        )
        .route(
            "/v1/auth/passkey/finish",
            post(|| async {
                (
                    StatusCode::NOT_FOUND,
                    json!({"error": {"code": "not_found", "message": "no", "request_id": "r"}})
                        .to_string(),
                )
            }),
        );
    let server = runtime().block_on(StubServer::serve(refused));
    let directory = tempfile::tempdir().unwrap();
    let mut core = open(server.url(), Prompt::default(), directory.path());
    core.account_mut().sign_in_with_passkey();
    wait_until("the refusal arrives", LIVENESS, || {
        core.drain();
        !matches!(core.account().phase(), AccountPhase::Passkey)
    });
    assert!(matches!(
        core.account().phase(),
        AccountPhase::Error { message } if message.contains("Sign in another way")
    ));
}

fn refused(status: StatusCode, code: &'static str) -> impl IntoResponse {
    (
        status,
        json!({"error": {"code": code, "message": "no", "request_id": "r"}}).to_string(),
    )
}

fn signed_in(server: &StubServer, directory: &std::path::Path) -> Core {
    let mut core = open(server.url(), Prompt::default(), directory);
    core.account_mut().sign_in_with_passkey();
    wait_until("the passkey signs the account in", LIVENESS, || {
        core.drain();
        core.account().profile().is_some()
    });
    core
}

#[test]
fn an_expired_passkey_request_and_a_deletion_nobody_scheduled_keep_the_session() {
    let gone = || async { refused(StatusCode::GONE, "gone") };
    let server = runtime().block_on(StubServer::serve(
        sign_in_server()
            .route("/v1/account/passkeys/options", post(gone))
            .route("/v1/account/deletion/cancel", post(gone)),
    ));
    let directory = tempfile::tempdir().unwrap();
    let mut core = signed_in(&server, directory.path());
    let shown = |core: &mut Core| {
        wait_until("the refusal shows", LIVENESS, || {
            core.drain();
            core.account().management().problem().is_some() || core.account().profile().is_none()
        });
        assert!(
            core.account().profile().is_some(),
            "the account stays signed in"
        );
        core.account()
            .management()
            .problem()
            .map(|problem| problem.headline().to_owned())
    };
    core.account_mut().add_passkey("Phone".to_owned(), None);
    let passkey = shown(&mut core);
    core.account_mut().manage(Change::CancelDeletion);
    let deletion = shown(&mut core);
    assert_ne!(passkey, deletion, "each refusal has its own message");
}

#[test]
fn the_same_refusal_reads_differently_for_each_change() {
    let conflict = || async { refused(StatusCode::CONFLICT, "conflict") };
    let forbidden = || async { refused(StatusCode::FORBIDDEN, "forbidden") };
    let server = runtime().block_on(StubServer::serve(
        sign_in_server()
            .route("/v1/account/profile/username", post(conflict))
            .route("/v1/account/sign-in-methods/email/remove", post(conflict))
            .route("/v1/account/deletion/request", post(forbidden)),
    ));
    let directory = tempfile::tempdir().unwrap();
    let mut core = signed_in(&server, directory.path());
    let mut headline = |change| {
        core.account_mut().manage(change);
        wait_until("the refusal shows", LIVENESS, || {
            core.drain();
            core.account().management().problem().is_some()
        });
        core.account()
            .management()
            .problem()
            .expect("a refused change shows why")
            .headline()
            .to_owned()
    };
    let username = headline(Change::Username("sander".to_owned()));
    let unlink = headline(Change::Unlink(Method::Email, None));
    let wrong_code = headline(Change::Delete(Some("012345".to_owned())));
    let no_code = headline(Change::Delete(None));
    assert!(username.contains("username"), "{username}");
    assert!(unlink.contains("sign in"), "{unlink}");
    assert!(wrong_code.contains("code"), "{wrong_code}");
    assert!(!no_code.contains("code"), "{no_code}");
}
