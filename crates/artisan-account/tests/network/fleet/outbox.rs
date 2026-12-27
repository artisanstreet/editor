use artisan_account::network::fleet::{FleetSync, Preferences, outbox::Outbox};
use artisan_account::network::{CoreSessionClient, SessionToken};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_support::http::StubServer;

#[derive(Default)]
struct Core {
    revision: u64,
    preferences: Map<String, Value>,
    refuses: Option<&'static str>,
    failing: Vec<StatusCode>,
    writes: Vec<Vec<String>>,
}

impl Core {
    fn state(&self) -> Response {
        axum::Json(json!({"revision": self.revision, "preferences": self.preferences}))
            .into_response()
    }

    fn write(&mut self, update: &Value) -> Response {
        let sent = update["preferences"].as_object().unwrap();
        self.writes.push(sent.keys().cloned().collect());
        if !self.failing.is_empty() {
            return self.failing.remove(0).into_response();
        }
        if self.refuses.is_some_and(|key| sent.contains_key(key)) {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({"error": {
                    "code": "bad_request",
                    "message": "invalid request",
                    "request_id": "request",
                }})),
            )
                .into_response();
        }
        if self.revision == 0 || !update["initialize"].as_bool().unwrap() {
            self.preferences.extend(sent.clone());
            self.revision += 1;
        }
        self.state()
    }

    fn writes_carrying(&self, key: &str) -> usize {
        self.writes
            .iter()
            .filter(|keys| keys.iter().any(|sent| sent == key))
            .count()
    }
}

struct Account {
    core: Arc<Mutex<Core>>,
    client: CoreSessionClient,
    _server: StubServer,
}

impl Account {
    async fn open(core: Core) -> Self {
        let core = Arc::new(Mutex::new(core));
        let (reads, writes) = (Arc::clone(&core), Arc::clone(&core));
        let router = axum::Router::new().route(
            "/v1/config/fleet",
            axum::routing::get(move || async move { reads.lock().unwrap().state() }).post(
                move |axum::Json(update): axum::Json<Value>| async move {
                    writes.lock().unwrap().write(&update)
                },
            ),
        );
        let server = StubServer::serve(router).await;
        Self {
            core,
            client: CoreSessionClient::new(server.url()).unwrap(),
            _server: server,
        }
    }

    async fn sync(&self, outbox: &mut Outbox) -> Duration {
        let session = SessionToken::new("session".into());
        for _ in 0..32 {
            let update = outbox.next_write();
            let sync = update.as_ref().map_or(FleetSync::Read, FleetSync::Write);
            let answer = self.client.fleet(&session, sync).await;
            let wait = outbox.settle(update.as_ref(), &answer);
            if !wait.is_zero() {
                return wait;
            }
        }
        panic!("the outbox never stopped asking for an immediate request");
    }

    fn core(&self) -> std::sync::MutexGuard<'_, Core> {
        self.core.lock().unwrap()
    }
}

fn preferences(entries: &[(&str, Value)]) -> Preferences {
    let mut preferences = Preferences::default();
    for (key, value) in entries {
        preferences.record(key, value);
    }
    preferences
}

#[test]
fn comparing_an_edit_honours_pending_and_local_values_before_the_account_copy() {
    let fleet = artisan_account::network::fleet::Fleet {
        revision: 4,
        preferences: preferences(&[
            ("theme", json!("light")),
            ("notifications", json!(true)),
            ("suggestions", json!(true)),
        ]),
    };
    let mut outbox: Outbox = serde_json::from_value(json!({
        "refused": preferences(&[("notifications", json!(false))])
    }))
    .unwrap();
    outbox.queue(preferences(&[("theme", json!("dark"))]), false);
    assert!(outbox.matches(None, "theme", &json!("dark")));
    assert!(!outbox.matches(Some(&fleet), "theme", &json!("light")));
    assert!(outbox.matches(Some(&fleet), "notifications", &json!(false)));
    assert!(!outbox.matches(Some(&fleet), "notifications", &json!(true)));
    assert!(outbox.matches(Some(&fleet), "suggestions", &json!(true)));
    assert!(!outbox.matches(None, "suggestions", &json!(true)));
    let mut edits = preferences(&[
        ("theme", json!("dark")),
        ("notifications", json!(true)),
        ("suggestions", json!(true)),
        ("lower_refresh_rate", json!(true)),
    ]);
    outbox.retain_changes(Some(&fleet), &mut edits);
    assert_eq!(
        edits,
        preferences(&[
            ("notifications", json!(true)),
            ("lower_refresh_rate", json!(true)),
        ])
    );
}

#[test]
fn editor_delivery_preserves_overlay_order_and_rejects_unshareable_overrides() {
    let fleet = artisan_account::network::fleet::Fleet {
        revision: 9,
        preferences: preferences(&[
            ("theme", json!("light")),
            ("notifications", json!(true)),
            ("suggestions", json!(true)),
            ("codex_enabled", json!(true)),
        ]),
    };
    let mut outbox: Outbox = serde_json::from_value(json!({
        "refused": {
            "notifications": "false",
            "suggestions": "\"invalid\"",
            "microphone": "\"remote\""
        }
    }))
    .unwrap();
    outbox.queue(
        preferences(&[
            ("theme", json!("dark")),
            ("lower_refresh_rate", json!(true)),
        ]),
        false,
    );
    let mut expected = fleet.preferences.clone();
    outbox.overlay(&mut expected);
    assert_eq!(
        outbox.editor_values(&fleet),
        expected
            .values(artisan_api::SettingOwner::Editor)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn core_refusing_one_setting_still_receives_the_others_and_is_not_asked_again() {
    let account = Account::open(Core {
        refuses: Some("theme"),
        ..Core::default()
    })
    .await;
    let mut outbox = Outbox::default();
    outbox.queue(
        preferences(&[
            ("theme", json!("dark")),
            ("suggestions", json!(false)),
            ("notifications", json!(false)),
        ]),
        false,
    );
    account.sync(&mut outbox).await;
    assert!(!outbox.publishing());
    assert_eq!(account.core().preferences["suggestions"], "false");
    assert_eq!(account.core().preferences["notifications"], "false");
    assert!(!account.core().preferences.contains_key("theme"));
    assert_eq!(account.core().writes_carrying("theme"), 2);

    let mut outbox: Outbox =
        serde_json::from_value(serde_json::to_value(&outbox).unwrap()).unwrap();
    outbox.queue(
        preferences(&[
            ("theme", json!("dark")),
            ("lower_refresh_rate", json!(true)),
        ]),
        false,
    );
    account.sync(&mut outbox).await;
    assert!(!outbox.publishing());
    assert_eq!(account.core().preferences["lower_refresh_rate"], "true");
    assert_eq!(account.core().writes_carrying("theme"), 2);
    let mut effective = Preferences::default();
    outbox.overlay(&mut effective);
    assert!(effective.matches("theme", &json!("dark")));

    outbox.queue(preferences(&[("theme", json!("light"))]), false);
    account.sync(&mut outbox).await;
    assert!(!outbox.publishing());
    assert_eq!(account.core().writes_carrying("theme"), 3);
}

#[tokio::test]
async fn a_core_that_is_down_busy_or_rejects_the_session_gets_the_whole_change_again_later() {
    let account = Account::open(Core {
        failing: vec![
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::UNAUTHORIZED,
        ],
        ..Core::default()
    })
    .await;
    let mut outbox = Outbox::default();
    outbox.queue(
        preferences(&[("theme", json!("dark")), ("suggestions", json!(false))]),
        false,
    );
    let down = account.sync(&mut outbox).await;
    assert!(outbox.publishing());
    let busy = account.sync(&mut outbox).await;
    assert!(outbox.publishing());
    assert!(busy > down);
    account.sync(&mut outbox).await;
    assert!(outbox.publishing());
    account.sync(&mut outbox).await;
    assert!(!outbox.publishing());
    assert_eq!(account.core().preferences["theme"], "\"dark\"");
    assert_eq!(account.core().preferences["suggestions"], "false");
    assert_eq!(
        account.core().writes,
        vec![vec!["suggestions".to_owned(), "theme".to_owned()]; 4]
    );
}

#[tokio::test]
async fn a_first_setup_with_a_refused_setting_still_sets_the_account_up() {
    let account = Account::open(Core {
        refuses: Some("theme"),
        ..Core::default()
    })
    .await;
    let mut outbox = Outbox::default();
    outbox.queue(
        preferences(&[
            ("theme", json!("dark")),
            ("suggestions", json!(false)),
            ("notifications", json!(false)),
        ]),
        true,
    );
    account.sync(&mut outbox).await;
    assert!(!outbox.publishing());
    assert_eq!(account.core().preferences["suggestions"], "false");
    assert_eq!(account.core().preferences["notifications"], "false");
    assert!(!account.core().preferences.contains_key("theme"));
}

#[tokio::test]
async fn a_split_first_setup_does_not_overwrite_the_setup_another_computer_finished() {
    let account = Account::open(Core {
        revision: 3,
        preferences: Map::from_iter([("suggestions".to_owned(), json!("true"))]),
        refuses: Some("theme"),
        ..Core::default()
    })
    .await;
    let mut outbox = Outbox::default();
    outbox.queue(
        preferences(&[
            ("theme", json!("dark")),
            ("suggestions", json!(false)),
            ("notifications", json!(false)),
        ]),
        true,
    );
    account.sync(&mut outbox).await;
    assert!(!outbox.publishing());
    assert_eq!(account.core().revision, 3);
    assert_eq!(account.core().preferences["suggestions"], "true");
    assert!(!account.core().preferences.contains_key("notifications"));
}
