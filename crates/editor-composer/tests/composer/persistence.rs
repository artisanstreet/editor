use super::{
    DraftHandle, DraftSessions, ShutdownLimits, ShutdownOutcome, Submission, drain_pending,
};
use crate::composer::attachment::PendingUpload;
use crate::composer::draft_body::DraftBody;
use crate::composer::draft_session::{DraftHome, DraftSession};
use crate::composer::shelf::DraftKeeper;
use artisan_api::{DraftSnapshot, DraftWriteResult, Failure, RunFailure, ThreadId};
use editor_core::runtime::runtime;
use serde_json::json;
use std::path::Path;
use test_support::editor::core::StubbedHost;
use test_support::wait::{LIVENESS, wait_until};

fn forge() -> StubbedHost {
    StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    )
}

fn open(directory: &Path) -> DraftSessions {
    DraftSessions::open(directory, DraftKeeper::ThisComputer)
}

fn text(words: &str) -> DraftBody {
    DraftBody {
        text: words.into(),
        ..DraftBody::default()
    }
}

fn png() -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 20, 20, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn type_into(draft: &DraftHandle, body: DraftBody) {
    draft.queue(body, draft.read(DraftSession::epoch));
}

fn saved(draft: &DraftHandle) {
    assert!(runtime().block_on(draft.save()).unwrap());
}

fn settled(draft: &DraftHandle) {
    wait_until("the draft to finish its work", LIVENESS, || {
        !draft.read(DraftSession::working)
    });
}

fn summaries(sessions: &DraftSessions) -> Vec<String> {
    sessions
        .unfinished(None)
        .into_iter()
        .map(|draft| draft.summary)
        .collect()
}

fn thread(forge: &StubbedHost, id: &str) -> DraftHome {
    DraftHome::Thread {
        host: forge.host.clone(),
        thread: ThreadId(id.into()),
    }
}

#[test]
fn stashing_stacks_drafts_and_opening_one_swaps_it_with_the_draft_in_progress() {
    let directory = tempfile::tempdir().unwrap();
    let forge = forge();
    let mut sessions = open(directory.path());
    let first = sessions.lease(DraftHome::NewThread, forge.host());
    type_into(&first, text("first idea"));
    assert!(sessions.stash(first.id()));
    let second = sessions.lease(DraftHome::NewThread, forge.host());
    assert!(second.read(|state| state.body().is_empty()));
    type_into(&second, text("second idea"));

    sessions.resume(first.id(), DraftHome::NewThread);
    let shown = sessions.lease(DraftHome::NewThread, forge.host());
    assert_eq!(shown.id(), first.id());
    saved(&first);
    saved(&second);

    let mut reopened = open(directory.path());
    let shown = reopened.lease(DraftHome::NewThread, forge.host());
    assert_eq!(shown.read(|state| state.body().text.clone()), "first idea");
    assert_eq!(
        reopened
            .unfinished(Some(shown.id()))
            .iter()
            .map(|draft| draft.summary.as_str())
            .collect::<Vec<_>>(),
        ["second idea"]
    );
}

#[test]
fn a_discarded_draft_stays_gone_after_reopening() {
    let directory = tempfile::tempdir().unwrap();
    let forge = forge();
    let mut sessions = open(directory.path());
    let draft = sessions.lease(thread(&forge, "chat"), forge.host());
    type_into(&draft, text("never mind"));
    saved(&draft);
    let handle = DraftHandle::clone(&draft);
    drop(draft);
    sessions.discard(&handle.id().clone());
    saved(&handle);
    assert!(summaries(&open(directory.path())).is_empty());
}

#[test]
fn a_draft_and_the_image_still_converting_at_closing_are_both_kept() {
    let directory = tempfile::tempdir().unwrap();
    let forge = forge();
    let mut sessions = open(directory.path());
    let draft = sessions.lease(thread(&forge, "chat"), forge.host());
    type_into(&draft, text("look at this"));
    draft.adopt_images(vec![PendingUpload::kept(png())]);
    drop(draft);
    drop(sessions);
    let outcome = runtime().block_on(drain_pending(ShutdownLimits {
        sending: LIVENESS,
        device: LIVENESS,
    }));
    assert_eq!(outcome, ShutdownOutcome::Saved);

    let reopened = open(directory.path());
    let draft = reopened.drafts.values().next().unwrap();
    let images = draft.read(|state| state.body().images.clone());
    assert_eq!(images.len(), 1);
    assert!(reopened.shelf().image(&images[0]).unwrap().is_some());
    assert_eq!(summaries(&reopened), ["look at this"]);
}

#[test]
fn sending_supplies_an_image_the_chosen_computer_never_received() {
    let directory = tempfile::tempdir().unwrap();
    let mut forge = forge();
    let mut sessions = open(directory.path());
    let draft = sessions.lease(thread(&forge, "chat"), forge.host());
    let webp = crate::composer::encode::to_webp(&png()).unwrap();
    let hash = sessions.shelf().keep_image(&webp).unwrap();
    type_into(
        &draft,
        DraftBody {
            images: vec![hash.clone()],
            ..text("see image")
        },
    );
    let submission = Submission {
        message: artisan_api::SendMessage {
            id: artisan_api::ItemId("message".into()),
            text: "see image".into(),
            images: vec![hash.clone()],
            config: None,
            draft: None,
            steer: artisan_api::Steer::Queue,
        },
        create: None,
        thread: ThreadId("chat".into()),
        timing: crate::composer::draft_session::Timing::Now,
    };
    draft
        .submit(
            forge.host.clone(),
            forge.host().client.clone(),
            submission,
            None,
        )
        .unwrap();
    forge.take("POST", "/threads/chat/messages").respond_with(
        axum::http::StatusCode::BAD_REQUEST,
        artisan_api::ApiError::new(
            Failure::Run(RunFailure::ImageMissing { blob: hash.clone() }),
            "missing".to_owned(),
        ),
    );
    forge
        .take("PUT", "/blobs")
        .respond(json!({"hash": hash, "bytes": webp.len()}));
    forge
        .take("POST", "/threads/chat/messages")
        .respond(test_support::items::item(
            "message",
            "chat",
            1,
            test_support::items::user_message("see image"),
        ));
    settled(&draft);
    assert!(draft.read(|state| state.body().is_empty() && state.error().is_none()));
}

#[test]
fn a_draft_an_older_editor_left_in_forge_moves_here_beside_the_one_being_written() {
    let directory = tempfile::tempdir().unwrap();
    let mut forge = forge();
    let mut sessions = open(directory.path());
    let home = thread(&forge, "chat");
    let draft = sessions.lease(home.clone(), forge.host());
    type_into(&draft, text("written here"));
    sessions.import_from(forge.host(), &home);
    forge
        .take("GET", "/drafts/thread:chat")
        .respond(DraftSnapshot {
            revision: 7,
            body: json!({"text": "written on the old Editor"}),
        });
    wait_until("the old draft to arrive", LIVENESS, || {
        sessions.drain();
        summaries(&sessions).len() == 2
    });
    assert_eq!(
        draft.read(|state| state.body().text.clone()),
        "written here"
    );
    let cleared = forge.take("PUT", "/drafts/thread:chat");
    assert_eq!(cleared.json::<serde_json::Value>()["expected_revision"], 7);
    cleared.respond(DraftWriteResult {
        saved: true,
        current: DraftSnapshot {
            revision: 8,
            body: serde_json::Value::Null,
        },
    });
    assert_eq!(
        summaries(&open(directory.path())),
        ["written on the old Editor"],
        "Forge only forgets the draft once this device has it"
    );
}

#[test]
fn a_draft_an_older_editor_spooled_on_this_device_is_taken_over_once() {
    let directory = tempfile::tempdir().unwrap();
    let unit = directory.path().join("drafts/wsl-new_3aproject/record.3");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(unit.join("one.image"), png()).unwrap();
    std::fs::write(
        unit.join("record.json"),
        json!({
            "host": "wsl",
            "scope": "new:project",
            "body": {"text": "typed offline"},
            "images": ["one"],
        })
        .to_string(),
    )
    .unwrap();

    let sessions = open(directory.path());
    wait_until("the old copy to be removed", LIVENESS, || !unit.exists());
    let draft = sessions.drafts.values().next().unwrap();
    assert_eq!(draft.read(|state| state.body().images.len()), 1);
    drop(sessions);
    let reopened = open(directory.path());
    let drafts = reopened.unfinished(None);
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].summary, "typed offline");
    assert_eq!(
        drafts[0].project,
        Some(artisan_api::ProjectId::from("project"))
    );
}

#[test]
fn a_draft_this_device_refuses_is_reported_and_kept_by_trying_again() {
    let directory = tempfile::tempdir().unwrap();
    let forge = forge();
    let mut sessions = open(directory.path());
    let draft = sessions.lease(DraftHome::NewThread, forge.host());
    let blocked = directory.path().join("kept-drafts");
    std::fs::write(&blocked, b"not a folder").unwrap();
    type_into(&draft, text("only copy"));
    assert!(!runtime().block_on(draft.save()).unwrap());
    assert_eq!(sessions.unkept().unwrap().count, 1);

    std::fs::remove_file(&blocked).unwrap();
    assert_eq!(sessions.keep_unkept(), None);
    saved(&draft);
    assert_eq!(summaries(&open(directory.path())), ["only copy"]);
}
