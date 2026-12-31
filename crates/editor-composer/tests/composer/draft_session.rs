use super::{
    DraftHome, DraftSession, KeptDraft, PostMessageError, Posting, Resumption, Submission,
};
use crate::composer::controller::SendRefusal;
use crate::composer::draft_body::DraftBody;
use artisan_api::{EngineConfig, EngineId, ItemId, ProjectId, SendMessage, Steer, ThreadId};
use editor_core::HostId;

fn text(text: &str) -> DraftBody {
    DraftBody {
        text: text.into(),
        ..DraftBody::default()
    }
}

fn host(id: &str) -> HostId {
    HostId(id.into())
}

fn submission(message: &str, words: &str) -> Submission {
    let thread = ThreadId::new();
    Submission {
        message: SendMessage {
            id: ItemId(message.into()),
            text: words.into(),
            images: Vec::new(),
            config: None,
            draft: None,
            steer: Steer::Queue,
        },
        create: Some(artisan_api::CreateThread {
            id: thread.clone(),
            project_id: ProjectId::from("project"),
            config: EngineConfig::new(EngineId::Codex),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        }),
        thread,
    }
}

fn refused(session: &DraftSession) -> PostMessageError {
    PostMessageError::Send {
        thread: ThreadId("thread".into()),
        message: session.in_flight_message().unwrap().1,
        source: test_support::editor::forge::inconsistent("/messages", "refused"),
    }
}

fn sending(words: &str) -> DraftSession {
    let mut session = DraftSession::new(DraftHome::NewThread, 0);
    assert!(session.queue(text(words), 0, 1));
    session
        .submit(host("wsl"), submission("first", words))
        .unwrap();
    session
}

fn reopened(session: &DraftSession) -> DraftSession {
    let kept = serde_json::to_string(&session.kept().unwrap()).unwrap();
    DraftSession::recovered(serde_json::from_str::<KeptDraft>(&kept).unwrap())
}

#[test]
fn a_failed_send_comes_back_first_and_what_was_typed_meanwhile_follows_it() {
    let mut session = sending("a long prompt");
    session.queue(text("and another thing"), session.epoch(), 2);
    let failure = refused(&session);
    session.posted(Err(failure));

    assert_eq!(session.body().text, "a long prompt");
    assert_eq!(session.body().follow_ups, [text("and another thing")]);
    assert!(session.error().is_some());

    session
        .submit(host("wsl"), submission("second", "a long prompt"))
        .unwrap();
    assert_eq!(
        session.in_flight_message().unwrap().1,
        ItemId("first".into()),
        "sending the same message again to the same computer cannot post it twice"
    );
    session.posted(Ok(()));
    assert_eq!(*session.body(), text("and another thing"));
}

#[test]
fn a_failed_send_retried_on_another_computer_is_a_new_message() {
    let mut session = sending("move me");
    let failure = refused(&session);
    session.posted(Err(failure));
    session
        .submit(host("mac"), submission("second", "move me"))
        .unwrap();
    assert_eq!(
        session.in_flight_message().unwrap().1,
        ItemId("second".into())
    );
}

#[test]
fn an_edit_from_before_a_hand_back_keeps_both_texts() {
    let mut session = sending("sent");
    let seen = session.epoch();
    let failure = refused(&session);
    session.posted(Err(failure));
    session.queue(text("typed before noticing"), seen, 3);
    assert_eq!(session.body().text, "sent");
    assert_eq!(session.body().follow_ups, [text("typed before noticing")]);
}

#[test]
fn an_accepted_message_leaves_nothing_to_keep() {
    let mut session = sending("done");
    assert!(!session.unfinished(), "a message on its way is no draft");
    session.posted(Ok(()));
    assert_eq!(session.kept(), None);
    assert!(matches!(session.posting(), Posting::Accepted(_)));
}

#[test]
fn a_send_cut_off_by_closing_resumes_only_on_its_own_computer() {
    let session = sending("cut off");
    let mut same = reopened(&session);
    assert!(same.unfinished(), "it is listed until it is sent");
    let Resumption::Post(resumed) = same.resume(&host("wsl")) else {
        panic!("the message goes out again");
    };
    assert_eq!(resumed.message.id, ItemId("first".into()));
    assert_eq!(
        same.submit(host("wsl"), submission("second", "cut off")),
        Err(SendRefusal::AlreadySending)
    );

    let mut elsewhere = reopened(&session);
    assert_eq!(elsewhere.resume(&host("mac")), Resumption::HandedBack);
    assert_eq!(elsewhere.shown().unwrap().text, "cut off");
    assert!(elsewhere.send_failed());
}

#[test]
fn a_concurrent_image_merge_cannot_leave_the_draft_too_large_to_send() {
    use artisan_api::MAX_MESSAGE_IMAGES;
    for size in [MAX_MESSAGE_IMAGES - 2, MAX_MESSAGE_IMAGES - 1] {
        let image = |index: usize| BlobHash(format!("{index:064x}"));
        let mut base = typed("Review");
        base.images = (0..size).map(image).collect();
        let mut state = loaded(1, &base);
        let mut local = base.clone();
        local.add_image(image(size));
        type_in(&mut state, local.clone());
        write(&mut state);
        let mut remote = base;
        remote.add_image(image(size + 1));
        refused_write(&mut state, 2, &remote);
        if size + 2 == MAX_MESSAGE_IMAGES {
            assert_eq!(write(&mut state).1.images.len(), MAX_MESSAGE_IMAGES);
        } else {
            assert!(state.conflict());
            assert_eq!(state.body(), &local);
            assert!(state.next_operation().is_none());
            state.use_remote();
            assert_eq!(state.body(), &remote);
        }
    }
}
