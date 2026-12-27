#![cfg(unix)]

use artisan_api::{EditorCall, EditorReply, Event};
use axum::extract::{Path, State};
use editor_core::Clock;
use serde_json::json;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;

type Replies = Arc<Mutex<Vec<(String, EditorReply)>>>;

async fn reply(
    State(replies): State<Replies>,
    Path(id): Path<String>,
    axum::Json(reply): axum::Json<EditorReply>,
) {
    replies.lock().expect("replies").push((id, reply));
}

struct Forge {
    stubbed: StubbedHost,
    replies: Replies,
}

fn forge() -> Forge {
    let replies = Replies::default();
    let router = axum::Router::new()
        .route("/editor/calls/{id}", axum::routing::post(reply))
        .with_state(Arc::clone(&replies));
    let directory = tempfile::tempdir().expect("temporary directory");
    std::fs::write(
        directory.path().join("settings.json"),
        b"{\"dark_mode\": false}",
    )
    .expect("seed settings.json");
    Forge {
        stubbed: StubbedHost::start_in(directory, empty_state(), router, Clock::system()),
        replies,
    }
}

impl Forge {
    fn call(&mut self, id: &str, call: EditorCall) -> EditorReply {
        self.stubbed.forge.publish(Event::EditorCall {
            id: id.to_owned(),
            call,
        });
        let replies = Arc::clone(&self.replies);
        let mut answered = None;
        self.stubbed
            .settle(&format!("the Editor to answer call {id}"), |_, _| {
                answered = replies
                    .lock()
                    .expect("replies")
                    .iter()
                    .find(|(answered, _)| answered == id)
                    .map(|(_, reply)| reply.clone());
                answered.is_some()
            });
        answered.expect("the call was answered")
    }

    fn stored(&self) -> serde_json::Value {
        serde_json::from_slice(
            &std::fs::read(self.stubbed.directory.path().join("settings.json"))
                .expect("settings.json"),
        )
        .expect("settings.json is json")
    }
}

#[test]
fn an_agent_hears_that_a_setting_could_not_be_saved() {
    let mut forge = forge();
    let writable = std::fs::metadata(forge.stubbed.directory.path())
        .expect("folder metadata")
        .permissions();
    std::fs::set_permissions(
        forge.stubbed.directory.path(),
        std::fs::Permissions::from_mode(0o555),
    )
    .expect("make the settings folder read-only");

    let reply = forge.call(
        "set-dark-mode",
        EditorCall::SettingSet {
            key: "dark_mode".into(),
            value: json!(true),
        },
    );
    std::fs::set_permissions(forge.stubbed.directory.path(), writable).expect("restore the folder");

    assert!(
        matches!(&reply, EditorReply::Error(error) if error.starts_with("save dark_mode")),
        "the agent is told the save failed, not that it succeeded: {reply:?}"
    );
    assert_eq!(forge.stored(), json!({"dark_mode": false}));
}

#[test]
fn an_agent_hears_success_only_once_the_setting_is_on_disk() {
    let mut forge = forge();

    let reply = forge.call(
        "set-dark-mode",
        EditorCall::SettingSet {
            key: "dark_mode".into(),
            value: json!(true),
        },
    );

    assert_eq!(
        reply,
        EditorReply::Ok(json!({"key": "dark_mode", "value": true}))
    );
    assert_eq!(forge.stored(), json!({"dark_mode": true}));
}

fn read_model_choices(forge: &mut Forge, stage: &str) -> [EditorReply; 3] {
    [
        "curated_models",
        "show_all_models",
        "hide_bad_model_options",
    ]
    .map(|key| {
        forge.call(
            &format!("{stage}-{key}"),
            EditorCall::SettingGet {
                key: key.to_owned(),
                also: Vec::new(),
            },
        )
    })
}

#[test]
fn a_list_of_settings_returns_the_same_choices_until_the_first_failed_read() {
    let mut forge = forge();
    let choices = read_model_choices(&mut forge, "individual");
    let reply = forge.call(
        "together",
        EditorCall::SettingGet {
            key: "curated_models".into(),
            also: [
                "show_all_models",
                "hide_bad_model_options",
                "suggestions",
                "theme",
            ]
            .map(String::from)
            .into(),
        },
    );
    let EditorReply::Ok(values) = reply else {
        panic!("expected the successful settings before the Forge key");
    };
    let replies: Vec<EditorReply> = serde_json::from_value(values).unwrap();
    assert_eq!(&replies[..3], &choices);
    assert!(
        matches!(&replies[3..], [EditorReply::Error(message)] if message.contains("suggestions"))
    );
}

#[test]
fn an_agent_sees_the_same_model_choices_as_the_picker_across_switch_changes() {
    let mut forge = forge();
    for key in ["show_all_models", "hide_bad_model_options"] {
        forge
            .stubbed
            .core
            .set_setting(key, json!(true))
            .expect("save the original choices");
    }
    let expected = |flags: [bool; 3]| flags.map(|flag| EditorReply::Ok(json!(flag)));
    assert_eq!(
        read_model_choices(&mut forge, "mixed"),
        expected([false, true, true]),
        "older settings can show all models but filter their options"
    );
    for (stage, value, choices) in [
        ("recommended", json!(true), expected([true, false, true])),
        ("everything", json!(false), expected([false, true, false])),
        ("restore", json!(null), expected([false, true, true])),
    ] {
        let reply = forge.call(
            stage,
            EditorCall::SettingSet {
                key: "curated_models".into(),
                value: value.clone(),
            },
        );
        assert_eq!(
            reply,
            EditorReply::Ok(json!({"key": "curated_models", "value": value})),
            "setting {stage} must be saved"
        );
        assert_eq!(
            read_model_choices(&mut forge, stage),
            choices,
            "the Editor and agent must agree after {stage}"
        );
    }
    let stored = forge.stored();
    assert_eq!(
        stored["show_all_models"], true,
        "restoring the individual choices keeps the original model list"
    );
    assert_eq!(
        stored["hide_bad_model_options"], true,
        "restoring the individual choices keeps the original option filter"
    );
    let saved = forge.call(
        "hide-older-models",
        EditorCall::SettingSet {
            key: "show_all_models".into(),
            value: json!(false),
        },
    );
    assert_eq!(
        saved,
        EditorReply::Ok(json!({"key": "show_all_models", "value": false})),
        "the individual choices become writable again"
    );
    let visible = forge.call(
        "read-switch",
        EditorCall::SettingGet {
            key: "curated_models".into(),
            also: Vec::new(),
        },
    );
    assert_eq!(
        visible,
        EditorReply::Ok(json!(true)),
        "the Settings switch follows the individual choices again"
    );
}

#[test]
fn an_agent_cannot_silently_overwrite_choices_masked_by_the_models_switch() {
    let mut forge = forge();
    let saved = forge.call(
        "set-switch",
        EditorCall::SettingSet {
            key: "curated_models".into(),
            value: json!(true),
        },
    );
    assert!(
        matches!(saved, EditorReply::Ok(_)),
        "the switch should be persisted first: {saved:?}"
    );
    let stored = forge.stored();
    for (key, value) in [("show_all_models", true), ("hide_bad_model_options", false)] {
        let reply = forge.call(
            key,
            EditorCall::SettingSet {
                key: key.into(),
                value: json!(value),
            },
        );
        assert!(
            matches!(&reply, EditorReply::Error(message) if message.contains(key) && message.contains("curated_models") && message.contains("null")),
            "the agent needs a way to change {key} again: {reply:?}"
        );
        assert_eq!(
            forge.stored(),
            stored,
            "a refused write to {key} must leave the user's choices intact"
        );
    }
}
