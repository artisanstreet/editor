use artisan_api::Event;
use axum::http::StatusCode;
use axum::routing::put;
use editor_core::Clock;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use test_support::editor::core::{StubbedHost, connect, stub_host};
use test_support::editor::forge::{StubForge, empty_state};

struct Upgrade {
    stubbed: StubbedHost,
    sent: Arc<Mutex<Vec<Value>>>,
}

impl Upgrade {
    fn from(stored: &Value, forge: Option<bool>, answer: StatusCode) -> Self {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let received = Arc::clone(&sent);
        let router = axum::Router::new().route(
            "/settings/curated_models",
            put(move |axum::Json(value): axum::Json<Value>| async move {
                received.lock().expect("record an offer").push(value);
                answer
            }),
        );
        let directory = tempfile::tempdir().expect("create a test data folder");
        std::fs::write(directory.path().join("settings.json"), stored.to_string())
            .expect("write the older settings");
        let mut state = empty_state();
        if let Some(curated) = forge {
            state
                .settings
                .insert(artisan_api::CURATED_MODELS_KEY.into(), curated.into());
        }
        Self {
            stubbed: StubbedHost::start_in(directory, state, router, Clock::system()),
            sent,
        }
    }

    fn stored(&self) -> Value {
        let path = self.stubbed.directory.path().join("settings.json");
        serde_json::from_slice(&std::fs::read(path).expect("read settings.json"))
            .expect("decode settings.json")
    }

    fn settle_file(&mut self, expected: &Value) {
        let path = self.stubbed.directory.path().join("settings.json");
        self.stubbed.settle("the retired keys to leave", |_, _| {
            std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .as_ref()
                == Some(expected)
        });
    }

    fn wait_for_offer(&mut self) {
        let sent = Arc::clone(&self.sent);
        self.stubbed.settle("the offer to reach Forge", |_, _| {
            !sent.lock().expect("read the offers").is_empty()
        });
    }

    fn sent(&self) -> Vec<Value> {
        self.sent.lock().expect("read the offers").clone()
    }
}

#[test]
fn an_older_choice_to_show_every_model_moves_to_forge_once() {
    for stored in [
        json!({"theme": "dark", "curated_models": false, "hide_bad_model_options": true}),
        json!({"theme": "dark", "show_all_models": true}),
        json!({"theme": "dark", "hide_bad_model_options": false}),
    ] {
        let mut upgrade = Upgrade::from(&stored, None, StatusCode::OK);
        let core = &upgrade.stubbed.core;
        assert!(!core.curated_models(upgrade.stubbed.host()), "{stored}");
        upgrade.wait_for_offer();
        assert_eq!(upgrade.stored(), stored, "kept until Forge confirms it");
        upgrade.stubbed.forge.publish(Event::Setting {
            key: artisan_api::CURATED_MODELS_KEY.into(),
            value: false.into(),
        });
        upgrade.settle_file(&json!({"theme": "dark"}));
        let core = &upgrade.stubbed.core;
        assert!(!core.curated_models(upgrade.stubbed.host()), "{stored}");
        assert_eq!(upgrade.sent(), [json!(false)], "{stored}");
    }
}

#[test]
fn the_choice_forge_already_holds_wins_over_the_one_left_on_this_device() {
    let mut upgrade = Upgrade::from(
        &json!({"theme": "dark", "curated_models": false}),
        Some(true),
        StatusCode::OK,
    );
    assert!(upgrade.stubbed.core.curated_models(upgrade.stubbed.host()));
    upgrade.settle_file(&json!({"theme": "dark"}));
    assert_eq!(upgrade.sent(), <[Value; 0]>::default());
}

#[test]
fn a_forge_that_does_not_know_the_setting_leaves_the_choice_on_this_device() {
    let stored = json!({"curated_models": false});
    let mut upgrade = Upgrade::from(&stored, None, StatusCode::BAD_REQUEST);
    upgrade.wait_for_offer();
    upgrade.stubbed.apply_published();
    assert!(!upgrade.stubbed.core.curated_models(upgrade.stubbed.host()));
    assert_eq!(upgrade.stored(), stored);
    assert_eq!(upgrade.sent(), [json!(false)]);
}

#[test]
fn the_older_choice_stays_until_every_forge_holds_it() {
    let stored = json!({"curated_models": false});
    let mut upgrade = Upgrade::from(&stored, None, StatusCode::OK);
    let refusing = axum::Router::new().route(
        "/settings/curated_models",
        put(|| async { StatusCode::BAD_REQUEST }),
    );
    let second =
        editor_core::runtime::runtime().block_on(StubForge::serve(empty_state(), refusing));
    let config = stub_host("second-forge", "Second", &second);
    connect(&mut upgrade.stubbed.core, &config);
    upgrade
        .stubbed
        .settle("the second Forge to go live", |core, _| {
            core.host(&config.id)
                .is_some_and(editor_core::HostData::is_live)
        });
    let taken = Event::Setting {
        key: artisan_api::CURATED_MODELS_KEY.into(),
        value: false.into(),
    };
    upgrade.stubbed.forge.publish(taken.clone());
    upgrade.stubbed.apply_published();
    assert_eq!(upgrade.stored(), stored);
    let core = &upgrade.stubbed.core;
    assert!(!core.curated_models(core.host(&config.id).unwrap()));
    second.publish(taken);
    upgrade.settle_file(&json!({}));
}
