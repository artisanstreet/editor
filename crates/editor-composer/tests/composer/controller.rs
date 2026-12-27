use super::{TurnAction, markdown_link, turn_problem};
use artisan_api::{ApiError, ErrorCode, Failure, RunFailure, ThreadFailure, ThreadId};
use editor_core::client::{CallError, CallFailure, ResponseError};

#[test]
fn file_links_escape_markup_in_the_name_and_keep_the_path_one_link() {
    assert_eq!(
        markdown_link("*notes*_[draft].md", "/work/*notes*_[draft].md"),
        r"[\*notes\*\_\[draft\].md](</work/*notes*_[draft].md>)"
    );
    assert_eq!(
        markdown_link("a>b\nc.rs", "/work/a>b\nc.rs"),
        r"[a\>b c.rs](</work/a\>b%0Ac.rs>)"
    );
    assert_eq!(
        markdown_link("main.rs", r"C:\src\main.rs"),
        r"[main.rs](<C:\src\main.rs>)"
    );
    assert_eq!(
        markdown_link("x.rs", r"C:\[x]\x.rs"),
        r"[x.rs](<C:\\[x]\x.rs>)"
    );
}

fn refused(error: ApiError) -> CallError {
    CallError {
        forge: editor_core::client::ForgeName::Unnamed,
        method: reqwest::Method::POST,
        path: "/threads/t1/continue".to_owned(),
        failure: Box::new(CallFailure::Answer(ResponseError::Refused {
            status: reqwest::StatusCode::CONFLICT,
            error,
        })),
    }
}

fn typed(failure: Failure) -> CallError {
    let message = failure.to_string();
    refused(ApiError::new(failure, message))
}

#[test]
fn continuing_a_turn_that_already_finished_or_resumed_is_not_an_error() {
    let thread = ThreadId("t1".into());
    for failure in [
        Failure::Run(RunFailure::NothingToContinue {
            thread: thread.clone(),
        }),
        Failure::Run(RunFailure::AlreadyWorking {
            thread: thread.clone(),
        }),
    ] {
        assert_eq!(
            turn_problem(TurnAction::Continue, &typed(failure.clone())),
            None,
            "{failure:?}"
        );
    }
    assert_eq!(
        turn_problem(
            TurnAction::ClearGoal,
            &typed(Failure::Run(RunFailure::NoGoal { thread }))
        ),
        None
    );
}

#[test]
fn a_refused_turn_action_says_what_failed_and_keeps_forges_words_as_the_detail() {
    let missing = typed(Failure::Thread(ThreadFailure::NotFound {
        thread: ThreadId("t1".into()),
    }));
    let shown = turn_problem(TurnAction::Stop, &missing).expect("a failed stop is shown");
    assert_eq!(
        shown.headline(),
        "Couldn't stop the run. Forge didn't recognise it."
    );
    assert!(
        shown
            .detail()
            .is_some_and(|detail| detail.contains("Thread t1 doesn't exist on this Forge.")),
        "{shown:?}"
    );
    let busy = typed(Failure::Run(RunFailure::AlreadyWorking {
        thread: ThreadId("t1".into()),
    }));
    let shown = turn_problem(TurnAction::ClearGoal, &busy).expect("a refused clear is shown");
    assert_eq!(
        shown.headline(),
        "Couldn't clear the goal. Forge ran into a problem."
    );
    assert!(
        shown
            .detail()
            .is_some_and(|detail| detail.contains("Thread t1 is already working.")),
        "{shown:?}"
    );
    let legacy = refused(ApiError::legacy(
        ErrorCode::Conflict,
        "The thread has no stopped turn to continue.".to_owned(),
    ));
    let shown = turn_problem(TurnAction::Continue, &legacy).expect("a legacy refusal is shown");
    assert!(
        !shown.headline().contains("POST /threads"),
        "the call path never reaches the headline: {shown:?}"
    );
    assert_eq!(
        shown.detail(),
        Some(
            "POST /threads/t1/continue: Forge refused the call: Forge answered 409 Conflict: The thread has no stopped turn to continue."
        ),
        "a legacy refusal keeps the whole cause chain as the detail"
    );
}

fn recovered(composer: &mut super::Composer, core: &editor_core::Core) {
    let session = composer.session.as_ref().unwrap();
    let mut changed = session.subscribe();
    editor_core::runtime::runtime().block_on(async {
        while session.read(crate::composer::draft_session::DraftSession::recovering) {
            changed.changed().await.unwrap();
        }
    });
    composer.sync(core);
}

fn bypassing() -> super::Submission {
    super::Submission {
        message: artisan_api::SendMessage {
            id: artisan_api::ItemId("bypassing".into()),
            text: "another message".into(),
            images: Vec::new(),
            config: None,
            draft: None,
            steer: artisan_api::Steer::Queue,
        },
        create: None,
        thread: ThreadId("thread".into()),
        timing: crate::composer::draft_session::Timing::Now,
    }
}

#[test]
fn a_restored_send_waiting_on_a_choice_asks_for_the_choice_and_refuses_another_send() {
    use super::{Composer, ComposerTarget, SendRefusal};
    use crate::composer::draft_body::DraftBody;
    use crate::composer::draft_session::{DraftSession, KeptDraft};
    use crate::composer::persistence::DraftSessions;
    use crate::composer::spool::tests::Direct as _;
    use crate::composer::spool::{DraftSpool, Holder, LocalDisk, Slot};
    use artisan_api::tls::{Identity, fingerprint};
    use editor_core::{ForgeClient, HostConfig, HostId, HostKind};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let forge = test_support::net::SilentListener::bind();
    let identity = Identity::generate("choosing-draft").unwrap();
    let config = HostConfig {
        id: HostId("choosing".into()),
        name: "Forge".into(),
        address: forge.address().to_string(),
        fingerprint: fingerprint(identity.certificate_der().unwrap().as_ref()),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &config.fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let target = ComposerTarget::NewThread {
        host: config.id.clone(),
        project: None,
    };
    let spool = DraftSpool::new(directory.path(), LocalDisk::shared());
    let kept = |text: &str| KeptDraft {
        body: DraftBody {
            text: text.to_owned(),
            ..DraftBody::default()
        },
        base: None,
        post: None,
        positions: Vec::new(),
        lost: Vec::new(),
        set_aside: Vec::new(),
    };
    spool
        .keep(
            &config.id,
            &target.scope(),
            serde_json::from_value(serde_json::json!({
                "body": {"text": "sent from the record"},
                "post": {
                    "submission": {
                        "message": {"id": "restored", "text": "sent from the record", "images": [], "config": null},
                        "create": null,
                        "thread": "thread"
                    },
                    "sent": {"text": "sent from the record"}
                }
            }))
            .unwrap(),
            &[],
            Holder::Owner(Slot::Record),
        )
        .unwrap();
    spool
        .keep(
            &config.id,
            &target.scope(),
            kept("kept beside the record"),
            &[],
            Holder::Newcomer,
        )
        .unwrap();
    let mut sessions = DraftSessions::with_spool(spool);
    let mut composer = Composer::new(&core, &mut sessions, target);
    recovered(&mut composer, &core);
    composer.config = Some(artisan_api::EngineConfig::new(artisan_api::EngineId::Codex));
    composer.project = Some(artisan_api::ProjectId::from("project"));
    composer.editor.borrow_mut().set_text("another message");
    let host = core.host(&config.id).unwrap();
    let sending = composer
        .session
        .as_ref()
        .unwrap()
        .read(DraftSession::sending);
    assert!(sending);
    assert_eq!(
        composer.blocked(host),
        Some("Choose which draft to keep first."),
        "the restored message waits on the choice, not on Forge"
    );
    assert_eq!(composer.send(host), Err(SendRefusal::ChoosingDraft));
    assert_eq!(
        composer
            .session
            .as_ref()
            .unwrap()
            .submit(bypassing(), None, None)
            .map(drop),
        Err(SendRefusal::ChoosingDraft),
        "the draft itself refuses a send while a choice is open"
    );
}

#[test]
fn sending_while_a_draft_kept_beside_waits_for_a_choice_is_refused_and_keeps_the_message() {
    use super::{Composer, ComposerTarget, SendRefusal};
    use crate::composer::draft_body::DraftBody;
    use crate::composer::draft_session::{DraftSession, KeptDraft};
    use crate::composer::persistence::DraftSessions;
    use crate::composer::spool::tests::Direct as _;
    use crate::composer::spool::{DraftSpool, Holder, LocalDisk, Slot};
    use artisan_api::tls::{Identity, fingerprint};
    use editor_core::{ForgeClient, HostConfig, HostId, HostKind};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let forge = test_support::net::SilentListener::bind();
    let identity = Identity::generate("choosing-draft").unwrap();
    let config = HostConfig {
        id: HostId("choosing".into()),
        name: "Forge".into(),
        address: forge.address().to_string(),
        fingerprint: fingerprint(identity.certificate_der().unwrap().as_ref()),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &config.fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let target = ComposerTarget::NewThread {
        host: config.id.clone(),
        project: None,
    };
    let spool = DraftSpool::new(directory.path(), LocalDisk::shared());
    let kept = |text: &str| KeptDraft {
        body: DraftBody {
            text: text.to_owned(),
            ..DraftBody::default()
        },
        base: None,
        post: None,
        positions: Vec::new(),
        lost: Vec::new(),
        set_aside: Vec::new(),
    };
    spool
        .keep(
            &config.id,
            &target.scope(),
            kept("kept in the record"),
            &[],
            Holder::Owner(Slot::Record),
        )
        .unwrap();
    spool
        .keep(
            &config.id,
            &target.scope(),
            kept("kept beside the record"),
            &[],
            Holder::Newcomer,
        )
        .unwrap();
    let mut sessions = DraftSessions::with_spool(spool);
    let mut composer = Composer::new(&core, &mut sessions, target);
    recovered(&mut composer, &core);
    composer.config = Some(artisan_api::EngineConfig::new(artisan_api::EngineId::Codex));
    composer.project = Some(artisan_api::ProjectId::from("project"));
    composer
        .editor
        .borrow_mut()
        .set_text("sent before choosing");
    let host = core.host(&config.id).unwrap();

    assert_eq!(composer.send(host), Err(SendRefusal::ChoosingDraft));
    assert_eq!(
        composer.editor.borrow().text(),
        "sent before choosing",
        "the refused message stays in the composer"
    );
    let session = composer.session.as_ref().unwrap();
    assert!(!session.read(DraftSession::sending));

    session.keep_local();
    composer.send(host).expect("the message is sent");
    assert!(
        composer
            .session
            .as_ref()
            .unwrap()
            .read(DraftSession::sending),
        "once the user has chosen, the message goes out"
    );
}

#[test]
fn a_draft_kept_on_this_device_shows_once_read_and_the_composer_waits_for_it() {
    use super::{Composer, ComposerTarget, SendRefusal};
    use crate::composer::draft_body::DraftBody;
    use crate::composer::draft_session::{DraftSession, KeptDraft};
    use crate::composer::persistence::DraftSessions;
    use crate::composer::spool::tests::Direct as _;
    use crate::composer::spool::{DraftSpool, Holder, LocalDisk, Slot};
    use artisan_api::tls::{Identity, fingerprint};
    use editor_core::{ForgeClient, HostConfig, HostId, HostKind};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let forge = test_support::net::SilentListener::bind();
    let identity = Identity::generate("recovering-draft").unwrap();
    let config = HostConfig {
        id: HostId("recovering".into()),
        name: "Forge".into(),
        address: forge.address().to_string(),
        fingerprint: fingerprint(identity.certificate_der().unwrap().as_ref()),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &config.fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let target = ComposerTarget::NewThread {
        host: config.id.clone(),
        project: None,
    };
    let scope = target.scope();
    let spool = DraftSpool::new(directory.path(), LocalDisk::shared());
    spool
        .keep(
            &config.id,
            &scope,
            KeptDraft {
                body: DraftBody {
                    text: "kept on this device".to_owned(),
                    ..DraftBody::default()
                },
                base: None,
                post: None,
                positions: Vec::new(),
                lost: Vec::new(),
                set_aside: Vec::new(),
            },
            &[],
            Holder::Owner(Slot::Record),
        )
        .unwrap();
    let busy = spool.turn(&config.id, &scope).wait();
    let mut sessions = DraftSessions::with_spool(spool.clone());

    let mut composer = Composer::new(&core, &mut sessions, target);
    composer.sync(&core);
    assert!(
        composer.editor.borrow().is_disabled(),
        "the composer takes no edits while the kept draft is read"
    );
    composer.config = Some(artisan_api::EngineConfig::new(artisan_api::EngineId::Codex));
    composer.project = Some(artisan_api::ProjectId::from("project"));
    composer.editor.borrow_mut().set_text("typed too early");
    let host = core.host(&config.id).unwrap();
    assert_eq!(composer.send(host), Err(SendRefusal::DraftLoading));
    assert!(
        composer
            .session
            .as_ref()
            .unwrap()
            .read(DraftSession::recovering)
    );
    composer.editor.borrow_mut().set_text("");

    drop(busy);
    drop(spool.turn(&config.id, &scope).wait());
    composer.sync(&core);
    assert_eq!(composer.editor.borrow().text(), "kept on this device");
    assert!(!composer.editor.borrow().is_disabled());
}

struct ThreadComposer {
    forge: test_support::editor::core::StubbedHost,
    composer: super::Composer,
    sessions: crate::composer::persistence::DraftSessions,
    _directory: tempfile::TempDir,
}

fn chat_thread() -> artisan_api::Thread {
    serde_json::from_value(serde_json::json!({
        "id": "chat",
        "project_id": "project",
        "title": "chat",
        "config": {"engine": "claude", "model": "opus"},
        "activity_seq": 3,
        "read_seq": 3,
        "seq": 3,
        "created_at": 0,
        "updated_at": 0,
        "archived": false,
    }))
    .unwrap()
}

fn chat_host() -> (
    test_support::editor::core::StubbedHost,
    crate::composer::persistence::DraftSessions,
    tempfile::TempDir,
) {
    use crate::composer::persistence::DraftSessions;
    use crate::composer::spool::{DraftSpool, LocalDisk};
    use artisan_api::Event;
    let mut forge = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    );
    forge.forge.publish(Event::Thread {
        thread: chat_thread(),
    });
    forge.apply_published();
    let directory = tempfile::tempdir().unwrap();
    let sessions =
        DraftSessions::with_spool(DraftSpool::new(directory.path(), LocalDisk::shared()));
    (forge, sessions, directory)
}

fn chat_target(forge: &test_support::editor::core::StubbedHost) -> super::ComposerTarget {
    super::ComposerTarget::Thread {
        host: forge.host.clone(),
        thread: ThreadId("chat".into()),
    }
}

fn load_chat_draft(
    forge: &mut test_support::editor::core::StubbedHost,
    composer: &mut super::Composer,
) {
    use crate::composer::draft_session::DraftSession;
    use artisan_api::DraftSnapshot;
    recovered(composer, &forge.core);
    forge
        .take("GET", "/drafts/thread:chat")
        .respond(DraftSnapshot {
            revision: 0,
            body: serde_json::Value::Null,
        });
    let session = composer.session.as_ref().unwrap();
    let mut changed = session.subscribe();
    editor_core::runtime::runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !session.read(DraftSession::sendable) {
                changed.changed().await.unwrap();
            }
        })
        .await
        .expect("the draft loads");
    });
    composer.sync(&forge.core);
}

fn thread_composer() -> ThreadComposer {
    let (mut forge, mut sessions, directory) = chat_host();
    let mut composer = super::Composer::new(&forge.core, &mut sessions, chat_target(&forge));
    load_chat_draft(&mut forge, &mut composer);
    ThreadComposer {
        forge,
        composer,
        sessions,
        _directory: directory,
    }
}

fn choose_permissions(setup: &mut ThreadComposer, permissions: artisan_api::Permissions) {
    let mut config = chat_thread().config;
    config.permissions = permissions;
    setup.composer.config = Some(config);
    setup
        .composer
        .apply_permissions(setup.forge.host_mut(), permissions);
}

fn answer_patch(setup: &mut ThreadComposer, seq: u64, permissions: artisan_api::Permissions) {
    let mut reply = chat_thread();
    reply.seq = seq;
    reply.config.permissions = permissions;
    setup.forge.take("PATCH", "/threads/chat").respond(reply);
}

fn drain_draft_writes(forge: &mut test_support::editor::core::StubbedHost) {
    use artisan_api::{DraftSnapshot, DraftWriteResult};
    forge.core.drain_with(|_, _| {});
    if let Some(write) = forge.forge.try_take("PUT", "/drafts/thread:chat") {
        write.respond(DraftWriteResult {
            saved: true,
            current: DraftSnapshot {
                revision: 1,
                body: serde_json::Value::Null,
            },
        });
    }
}

#[test]
fn a_message_sent_while_a_permission_change_is_queued_goes_out_after_it_in_the_chosen_mode() {
    use artisan_api::{Permissions, SendMessage};
    let mut setup = thread_composer();
    choose_permissions(&mut setup, Permissions::Full);
    let full = setup.forge.take("PATCH", "/threads/chat");
    choose_permissions(&mut setup, Permissions::Auto);
    setup.composer.editor.borrow_mut().set_text("hello");
    setup
        .composer
        .send(setup.forge.host())
        .expect("the message is sent");
    for _ in 0..50 {
        drain_draft_writes(&mut setup.forge);
        assert!(
            !setup.forge.forge.asked("POST", "/threads/chat/messages"),
            "the message waits while the wider mode can still land on its run"
        );
        setup.forge.apply_published();
    }
    let mut reply = chat_thread();
    reply.seq = 4;
    reply.config.permissions = Permissions::Full;
    full.respond(reply);
    answer_patch(&mut setup, 5, Permissions::Auto);
    let forge = &mut setup.forge;
    let sent = test_support::wait::wait_for(
        "the message goes out",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(forge);
            forge
                .forge
                .try_take("POST", "/threads/chat/messages")
                .map(|post| post.json::<SendMessage>())
        },
    );
    assert_eq!(
        sent.config.map(|config| config.permissions),
        Some(Permissions::Auto),
        "the run starts in the chosen mode once no older mode can follow it"
    );
}

#[test]
fn a_refused_permission_change_keeps_a_newer_choice_of_the_same_mode() {
    use artisan_api::Permissions;
    use axum::http::StatusCode;
    let mut setup = thread_composer();
    choose_permissions(&mut setup, Permissions::Full);
    let first = setup.forge.take("PATCH", "/threads/chat");
    choose_permissions(&mut setup, Permissions::Auto);
    choose_permissions(&mut setup, Permissions::Full);
    first.fail(StatusCode::INTERNAL_SERVER_ERROR, "internal", "disk full");
    let ThreadComposer {
        forge, composer, ..
    } = &mut setup;
    test_support::wait::wait_until(
        "the refusal reaches the composer",
        std::time::Duration::from_secs(10),
        || {
            forge.core.drain_with(|_, _| {});
            composer.drain_turn_actions(&forge.core);
            composer.notice.is_some()
        },
    );
    assert_eq!(
        composer.config.as_ref().map(|config| config.permissions),
        Some(Permissions::Full),
        "the later Full choice still stands after the first Full is refused"
    );
}

#[test]
fn copying_and_cutting_pasted_images_uses_the_current_attachment_numbers() {
    use crate::composer::attachment::Source;
    use editor_ui::text::editor::Mode;
    use editor_ui::theme::ArtisanTheme;

    let mut setup = thread_composer();
    let composer = &mut setup.composer;
    let field = composer.mount_editor(|_| {});
    composer.editor.borrow_mut().set_text("Café ");
    for index in [1, 2] {
        composer.add_image(
            Source::Bytes(test_support::editor::forge::png(index)),
            "Pasted image".into(),
        );
    }
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(|_| field.element(Mode::Prompt, &ArtisanTheme::resolved(), ""))
        .unwrap();
    app.set_viewport(420.0, 220.0, 1.0);
    app.build_frame().unwrap();
    let node = app
        .tree()
        .traverse()
        .into_iter()
        .find(|node| app.tree().editor_snapshot(*node).is_some())
        .unwrap();
    app.tree_mut().set_focused(Some(node));
    let copy = |app: &mut aqua::UiApp| {
        field.sync(app.tree_mut(), node);
        app.selected_text().unwrap()
    };
    composer.editor.borrow_mut().select_all();
    assert_eq!(copy(&mut app), "Café [Image 1] [Image 2]");
    let original = composer.editor.borrow().text().to_owned();
    let first = "Café ".len();
    let second = original.char_indices().next_back().unwrap().0;
    composer
        .editor
        .borrow_mut()
        .set_selection(second..original.len(), true);
    assert_eq!(copy(&mut app), "[Image 2]");
    composer
        .editor
        .borrow_mut()
        .set_selection(first..second, false);
    assert_eq!(copy(&mut app), "[Image 1]");
    assert_eq!(app.cut_external_selection(), Some(true));
    composer.edited();
    composer.editor.borrow_mut().select_all();
    assert_eq!(copy(&mut app), "Café [Image 1]");
    assert!(composer.editor.borrow_mut().undo());
    composer.edited();
    composer.editor.borrow_mut().select_all();
    assert_eq!(copy(&mut app), "Café [Image 1] [Image 2]");
    assert_eq!(composer.editor.borrow().text(), original);
}

#[test]
fn an_image_pasted_while_the_last_message_is_sending_joins_the_next_one() {
    use crate::composer::attachment::Source;
    use crate::composer::draft_session::DraftSession;
    use crate::composer::view::Primary;
    let mut setup = thread_composer();
    setup.composer.config = Some(chat_thread().config);
    setup.composer.editor.borrow_mut().set_text("hello");
    setup
        .composer
        .send(setup.forge.host())
        .expect("the message is sent");
    let ThreadComposer {
        forge, composer, ..
    } = &mut setup;
    let post = test_support::wait::wait_for(
        "the message is posted",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(forge);
            forge.forge.try_take("POST", "/threads/chat/messages")
        },
    );
    assert!(
        composer
            .session
            .as_ref()
            .unwrap()
            .read(DraftSession::sending)
    );
    assert_eq!(composer.primary(forge.host()), (Primary::Sending, true));
    assert!(composer.session.as_ref().unwrap().read(|draft| {
        draft
            .sending_draft()
            .is_some_and(|sent| sent.text == "hello")
    }));
    composer.add_image(
        Source::Bytes(test_support::editor::forge::png(7)),
        "Pasted image".into(),
    );
    post.respond(test_support::items::item(
        "sent",
        "chat",
        4,
        test_support::items::user_message("hello"),
    ));
    test_support::wait::wait_until(
        "the send is accepted",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(forge);
            composer.sync(&forge.core);
            !composer
                .session
                .as_ref()
                .unwrap()
                .read(DraftSession::sending)
        },
    );
    composer.sync(&forge.core);
    assert_eq!(composer.primary(forge.host()).0, Primary::Send);
    assert_eq!(
        composer
            .attachments
            .as_ref()
            .map(|attachments| attachments.items.len()),
        Some(1),
        "the image pasted during the send is in the composer for the next message"
    );
}

#[test]
fn sending_while_an_image_uploads_sends_the_message_once_the_image_lands() {
    use crate::composer::attachment::Source;
    use crate::composer::view::{ComposerAction, ComposerOwner};
    use artisan_api::{BlobHash, BlobRef, SendMessage};
    let (mut forge, mut sessions, _directory) = chat_host();
    let mut owner = ComposerOwner::new(
        &forge.core,
        &mut sessions,
        chat_target(&forge),
        std::rc::Rc::new(|_| {}),
    );
    load_chat_draft(&mut forge, &mut owner.controller.borrow_mut());
    {
        let mut composer = owner.controller.borrow_mut();
        composer.config = Some(chat_thread().config);
        composer.editor.borrow_mut().set_text("look at this please");
        composer
            .editor
            .borrow_mut()
            .set_selection("look at this".len().."look at this".len(), false);
        composer.add_image(
            Source::Bytes(test_support::editor::forge::png(9)),
            "Pasted image".into(),
        );
    }

    owner.dispatch_with_change(&mut forge.core, ComposerAction::Send, None);

    {
        let composer = owner.controller.borrow();
        assert_eq!(
            composer.refused, None,
            "sending while the image uploads shows no error"
        );
        assert!(
            composer.send_state
                == super::SendState::AwaitingAttachments(
                    crate::composer::draft_session::Timing::Now
                ),
            "the message waits for its image"
        );
        assert!(composer.editor.borrow().text().ends_with(" please"));
    }
    let assets = aqua::images::ImageAssets::default();
    let upload = test_support::wait::wait_for(
        "the image reaches Forge",
        std::time::Duration::from_secs(60),
        || {
            drain_draft_writes(&mut forge);
            owner.drain_async(&mut forge.core, &assets);
            assert!(
                !forge.forge.asked("POST", "/threads/chat/messages"),
                "nothing is sent before the image lands"
            );
            forge.forge.try_take("PUT", "/blobs")
        },
    );
    upload.respond(BlobRef {
        hash: BlobHash("c".repeat(64)),
        bytes: 1,
    });
    let sent = test_support::wait::wait_for(
        "the message goes out by itself once the image lands",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(&mut forge);
            owner.drain_async(&mut forge.core, &assets);
            forge
                .forge
                .try_take("POST", "/threads/chat/messages")
                .map(|post| post.json::<SendMessage>())
        },
    );
    assert_eq!(sent.text, "look at this [Image 1] please");
    assert_eq!(sent.images, vec![BlobHash("c".repeat(64))]);
}

fn shown_images(composer: &super::Composer) -> Vec<artisan_api::BlobHash> {
    composer
        .attachments
        .as_ref()
        .and_then(crate::composer::attachment::Attachments::ready_hashes)
        .expect("every image is ready")
}

#[test]
fn deleting_an_images_mark_takes_the_image_out_until_the_deletion_is_undone() {
    use artisan_api::BlobHash;
    let mut setup = thread_composer();
    let composer = &mut setup.composer;
    let images = ["a", "b"].map(|name| BlobHash(name.repeat(64)));
    composer.restore_body(super::DraftBody {
        text: "Make [Image 2] look like [Image 1]".to_owned(),
        images: images.to_vec(),
        ..super::DraftBody::default()
    });
    assert_eq!(shown_images(composer), images);

    composer.editor.borrow_mut().delete_toward(false, false);
    composer.edited();
    assert_eq!(shown_images(composer), [images[1].clone()]);
    assert_eq!(composer.draft_body().text, "Make [Image 1] look like ");

    assert!(composer.editor.borrow_mut().undo());
    composer.edited();
    assert_eq!(shown_images(composer), images);
    assert_eq!(
        composer.draft_body().text,
        "Make [Image 2] look like [Image 1]"
    );
}

#[test]
fn removing_an_attachment_removes_its_mark_and_leaves_the_caret_in_place() {
    use artisan_api::BlobHash;
    let mut setup = thread_composer();
    let composer = &mut setup.composer;
    composer.restore_body(super::DraftBody {
        text: "[Image 1] before [Image 2] after".to_owned(),
        images: vec![BlobHash("a".repeat(64)), BlobHash("b".repeat(64))],
        ..super::DraftBody::default()
    });
    let key = composer.attachments.as_ref().unwrap().items[0].key;
    composer.remove_image(key);
    assert_eq!(shown_images(composer), [BlobHash("b".repeat(64))]);
    assert_eq!(composer.draft_body().text, " before [Image 1] after");
    let editor = composer.editor.borrow();
    assert_eq!(editor.caret(), Some(editor.text().len()));
}

#[test]
fn a_returned_message_renumbers_its_images_after_the_ones_already_drafted() {
    use artisan_api::BlobHash;
    let mut setup = thread_composer();
    let composer = &mut setup.composer;
    let draft = |text: &str, name: &str| super::DraftBody {
        text: text.to_owned(),
        images: vec![BlobHash(name.repeat(64))],
        ..super::DraftBody::default()
    };
    composer.restore_body(draft("Keep [Image 1]", "a"));
    composer.merge_cancelled_draft(draft("Drop [Image 1]", "b"));
    let body = composer.draft_body();
    assert_eq!(body.text, "Keep [Image 1]\n\nDrop [Image 2]");
    assert_eq!(
        body.images,
        [BlobHash("a".repeat(64)), BlobHash("b".repeat(64))]
    );
}

fn picked_notes() -> crate::composer::file_upload::PickedFile {
    crate::composer::file_upload::PickedFile::File {
        name: "notes.md".into(),
        contents: b"# Notes".to_vec(),
    }
}

#[test]
fn a_message_waits_for_a_picked_file_and_links_it_where_forge_stored_it() {
    use crate::composer::view::{ComposerAction, ComposerOwner};
    use artisan_api::{SendMessage, UploadedFile};
    let (mut forge, mut sessions, _directory) = chat_host();
    let mut owner = ComposerOwner::new(
        &forge.core,
        &mut sessions,
        chat_target(&forge),
        std::rc::Rc::new(|_| {}),
    );
    load_chat_draft(&mut forge, &mut owner.controller.borrow_mut());
    {
        let mut composer = owner.controller.borrow_mut();
        composer.config = Some(chat_thread().config);
        composer.attach(Some(forge.host()), picked_notes());
        composer.editor.borrow_mut().set_text("read this");
    }
    owner.dispatch_with_change(
        &mut forge.core,
        ComposerAction::Editor(editor_ui::text::mount::EditorEvent::Changed),
        None,
    );
    owner.dispatch_with_change(&mut forge.core, ComposerAction::Send, None);
    let assets = aqua::images::ImageAssets::default();
    let upload = forge.take("PUT", "/uploads");
    drain_draft_writes(&mut forge);
    owner.drain_async(&mut forge.core, &assets);
    assert!(
        !forge.forge.asked("POST", "/threads/chat/messages"),
        "nothing is sent before the file lands"
    );
    upload.respond(UploadedFile {
        path: r"C:\forge\uploads\ab\notes.md".into(),
    });
    let sent = test_support::wait::wait_for(
        "the message goes out by itself once the file lands",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(&mut forge);
            owner.drain_async(&mut forge.core, &assets);
            forge
                .forge
                .try_take("POST", "/threads/chat/messages")
                .map(|post| post.json::<SendMessage>())
        },
    );
    assert_eq!(
        sent.text,
        r"read this

[notes.md](<C:\forge\uploads\ab\notes.md>)"
    );
}

#[test]
fn a_file_that_finishes_uploading_in_another_thread_stays_with_its_own() {
    use artisan_api::UploadedFile;
    let mut setup = thread_composer();
    let chat = setup.composer.target.clone();
    setup
        .composer
        .attach(Some(setup.forge.host()), picked_notes());
    let upload = setup.forge.take("PUT", "/uploads");
    let elsewhere = super::ComposerTarget::NewThread {
        host: setup.forge.host.clone(),
        project: None,
    };
    setup
        .composer
        .set_target(&setup.forge.core, &mut setup.sessions, elsewhere);
    assert!(!setup.composer.has_files(), "the other draft has no file");
    upload.respond(UploadedFile {
        path: "/forge/uploads/ab/notes.md".into(),
    });
    setup
        .composer
        .set_target(&setup.forge.core, &mut setup.sessions, chat);
    test_support::wait::wait_until(
        "the file is linked once its thread is open again",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(&mut setup.forge);
            setup.composer.sync(&setup.forge.core);
            setup.composer.drain_uploads();
            setup
                .composer
                .files
                .iter()
                .any(|file| file.path.as_str() == "/forge/uploads/ab/notes.md")
        },
    );
}

#[test]
fn a_forge_too_old_to_receive_files_says_so_and_sends_nothing() {
    let mut setup = thread_composer();
    setup.composer.config = Some(chat_thread().config);
    setup
        .composer
        .attach(Some(setup.forge.host()), picked_notes());
    setup
        .forge
        .take("PUT", "/uploads")
        .respond_with(axum::http::StatusCode::NOT_FOUND, serde_json::Value::Null);
    test_support::wait::wait_until(
        "the refusal is shown",
        std::time::Duration::from_secs(10),
        || {
            setup.composer.drain_uploads();
            setup.composer.notice.is_some()
        },
    );
    let notice = setup.composer.notice.as_ref().unwrap().to_string();
    assert!(notice.contains("too old"), "{notice}");
    assert_eq!(
        setup.composer.send(setup.forge.host()).unwrap_err(),
        super::SendRefusal::FileFailed
    );
}

#[test]
fn typing_after_sending_while_an_image_uploads_keeps_the_message_unsent() {
    use crate::composer::attachment::Source;
    use crate::composer::view::{ComposerAction, ComposerOwner};
    use artisan_api::{BlobHash, BlobRef};
    let (mut forge, mut sessions, _directory) = chat_host();
    let mut owner = ComposerOwner::new(
        &forge.core,
        &mut sessions,
        chat_target(&forge),
        std::rc::Rc::new(|_| {}),
    );
    load_chat_draft(&mut forge, &mut owner.controller.borrow_mut());
    {
        let mut composer = owner.controller.borrow_mut();
        composer.config = Some(chat_thread().config);
        composer.add_image(
            Source::Bytes(test_support::editor::forge::png(9)),
            "Pasted image".into(),
        );
        composer.editor.borrow_mut().set_text("look at");
    }
    owner.dispatch_with_change(&mut forge.core, ComposerAction::Send, None);
    owner
        .controller
        .borrow()
        .editor
        .borrow_mut()
        .set_text("look at this, and");
    owner.dispatch_with_change(
        &mut forge.core,
        ComposerAction::Editor(editor_ui::text::mount::EditorEvent::Changed),
        None,
    );
    let assets = aqua::images::ImageAssets::default();
    let upload = test_support::wait::wait_for(
        "the image reaches Forge",
        std::time::Duration::from_secs(60),
        || {
            drain_draft_writes(&mut forge);
            owner.drain_async(&mut forge.core, &assets);
            forge.forge.try_take("PUT", "/blobs")
        },
    );
    upload.respond(BlobRef {
        hash: BlobHash("c".repeat(64)),
        bytes: 1,
    });
    test_support::wait::wait_until(
        "the image lands",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(&mut forge);
            owner.drain_async(&mut forge.core, &assets);
            owner
                .controller
                .borrow()
                .attachments
                .as_ref()
                .is_some_and(|attachments| attachments.ready_hashes().is_some())
        },
    );
    drain_draft_writes(&mut forge);
    owner.drain_async(&mut forge.core, &assets);
    assert!(
        !forge.forge.asked("POST", "/threads/chat/messages"),
        "a message still being written is not sent out from under the writer"
    );
}

const STOPPED_RUN_CUTOFF: u64 = 5;

fn stopped_run(forge: &mut test_support::editor::core::StubbedHost) {
    forge.forge.publish(artisan_api::Event::Run {
        run: artisan_api::Run {
            config: None,
            id: artisan_api::RunId("run".into()),
            thread_id: ThreadId("chat".into()),
            engine: artisan_api::EngineId::Claude,
            model: None,
            input_cutoff: STOPPED_RUN_CUTOFF,
            state: artisan_api::RunState::Running,
            usage: artisan_api::Usage::default(),
            session_id: None,
            seq: 6,
            started_at: 1,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        },
    });
    forge.apply_published();
}

fn cancelled_user_item(
    id: &str,
    position: u64,
    text: &str,
    images: Vec<artisan_api::BlobHash>,
) -> artisan_api::Item {
    artisan_api::Item {
        id: artisan_api::ItemId(id.to_owned()),
        thread_id: ThreadId("chat".to_owned()),
        run_id: None,
        parent_id: None,
        position,
        status: artisan_api::Status::Cancelled,
        kind: artisan_api::ItemKind::UserMessage {
            text: artisan_api::TextContent::Inline(text.to_owned()),
            images,
            steer: false,
            sender: None,
            from_agent: None,
        },
        seq: 10,
        created_at: 1,
        updated_at: 1,
    }
}

#[test]
fn stop_reclaims_queued_cancelled_messages_and_images_into_empty_composer() {
    use artisan_api::BlobHash;
    let (mut forge, mut sessions, _directory) = chat_host();
    let mut composer = super::Composer::new(&forge.core, &mut sessions, chat_target(&forge));
    load_chat_draft(&mut forge, &mut composer);
    stopped_run(&mut forge);
    let host_id = forge.host.clone();

    let queued = cancelled_user_item(
        "m1",
        STOPPED_RUN_CUTOFF + 1,
        "This should be Add new...",
        vec![BlobHash("a".repeat(64))],
    );
    let host = forge.core.host(&host_id).unwrap();
    assert!(
        !composer.reclaim_cancelled_item(host, &queued),
        "without a stop, cancelled items are not reclaimed"
    );

    assert!(composer.stop(host).is_some());
    let opening = cancelled_user_item("m0", STOPPED_RUN_CUTOFF, "Refactor the parser", vec![]);
    assert!(
        !composer.reclaim_cancelled_item(host, &opening),
        "the stopped run's own input is left for Continue to send again"
    );
    assert!(composer.reclaim_cancelled_item(host, &queued));
    assert_eq!(composer.editor.borrow().text(), "This should be Add new...");
    assert_eq!(
        composer
            .attachments
            .as_ref()
            .and_then(crate::composer::attachment::Attachments::ready_hashes),
        Some(vec![BlobHash("a".repeat(64))])
    );
    assert!(
        !composer.reclaim_cancelled_item(host, &queued),
        "duplicate cancelled item events are ignored"
    );

    let second = cancelled_user_item("m2", STOPPED_RUN_CUTOFF + 2, "also fix spacing", vec![]);
    assert!(composer.reclaim_cancelled_item(host, &second));
    assert_eq!(
        composer.editor.borrow().text(),
        "This should be Add new...\n\nalso fix spacing"
    );
}

#[test]
fn stop_returns_queued_messages_without_overwriting_existing_or_new_draft_text() {
    let (mut forge, mut sessions, _directory) = chat_host();
    let mut composer = super::Composer::new(&forge.core, &mut sessions, chat_target(&forge));
    load_chat_draft(&mut forge, &mut composer);
    stopped_run(&mut forge);
    let host_id = forge.host.clone();
    let host = forge.core.host(&host_id).unwrap();

    composer.editor.borrow_mut().set_text("already typing");
    assert!(composer.stop(host).is_some());
    let item = cancelled_user_item("m1", STOPPED_RUN_CUTOFF + 1, "cancelled text", vec![]);
    assert!(composer.reclaim_cancelled_item(host, &item));
    assert_eq!(
        composer.editor.borrow().text(),
        "already typing\n\ncancelled text"
    );

    composer.editor.borrow_mut().set_text("");
    composer.edited();
    composer.cancelling = false;
    assert!(composer.stop(host).is_some());
    composer
        .editor
        .borrow_mut()
        .set_text("typed while stopping");
    composer.edited();
    let later = cancelled_user_item(
        "m2",
        STOPPED_RUN_CUTOFF + 2,
        "another queued message",
        vec![],
    );
    assert!(composer.reclaim_cancelled_item(host, &later));
    assert_eq!(
        composer.editor.borrow().text(),
        "typed while stopping\n\nanother queued message"
    );
}

#[test]
fn stop_restores_stored_text_and_later_messages_in_queue_order() {
    use artisan_api::{BlobHash, ContentRange, ContentRef, ItemKind, TextContent};

    let (mut forge, mut sessions, _directory) = chat_host();
    let mut composer = super::Composer::new(&forge.core, &mut sessions, chat_target(&forge));
    load_chat_draft(&mut forge, &mut composer);
    stopped_run(&mut forge);
    let host = forge.core.host(&forge.host).unwrap();
    assert!(composer.stop(host).is_some());

    let text = "The first queued message";
    let source = ContentRef::from_text(text);
    let image = BlobHash("b".repeat(64));
    let mut first = cancelled_user_item(
        "stored-message",
        STOPPED_RUN_CUTOFF + 1,
        text,
        vec![image.clone()],
    );
    let ItemKind::UserMessage { text: body, .. } = &mut first.kind else {
        panic!("expected a user message");
    };
    *body = TextContent::Stored(source.clone());
    assert!(!composer.reclaim_cancelled_item(host, &first));
    let second = cancelled_user_item(
        "later-message",
        STOPPED_RUN_CUTOFF + 2,
        "The second queued message",
        vec![],
    );
    assert!(!composer.reclaim_cancelled_item(host, &second));
    assert_eq!(composer.editor.borrow().text(), "");

    forge
        .forge
        .take("GET", &format!("/content/{}", source.id))
        .respond(ContentRange {
            id: source.id,
            start: 0,
            end: source.bytes,
            total: source.bytes,
            text: text.into(),
        });
    test_support::wait::wait_until(
        "the queued messages return to the composer",
        test_support::wait::LIVENESS,
        || {
            drain_draft_writes(&mut forge);
            composer.drain_turn_actions(&forge.core);
            composer.sync(&forge.core);
            !composer.editor.borrow().text().is_empty()
        },
    );
    assert_eq!(
        composer.editor.borrow().text(),
        "The first queued message\n\nThe second queued message"
    );
    assert_eq!(
        composer
            .attachments
            .as_ref()
            .and_then(crate::composer::attachment::Attachments::ready_hashes),
        Some(vec![image]),
    );
}

#[test]
fn stop_only_parks_a_cancelled_image_when_it_would_overflow_the_message() {
    use artisan_api::{BlobHash, MAX_MESSAGE_IMAGES};
    for count in [8, MAX_MESSAGE_IMAGES] {
        let (mut forge, mut sessions, _directory) = chat_host();
        let mut composer = super::Composer::new(&forge.core, &mut sessions, chat_target(&forge));
        load_chat_draft(&mut forge, &mut composer);
        stopped_run(&mut forge);
        let attachments = composer.attachments.as_mut().unwrap();
        let original = BlobHash("a".repeat(64));
        for _ in 0..count {
            attachments.restore(original.clone());
        }
        let host = forge.core.host(&forge.host).unwrap();
        assert!(composer.stop(host).is_some());
        let image = BlobHash("b".repeat(64));
        let queued = cancelled_user_item(
            "queued-image",
            STOPPED_RUN_CUTOFF + 1,
            "Review this image",
            vec![image.clone()],
        );
        assert!(composer.reclaim_cancelled_item(host, &queued));
        let body = composer.draft_body();
        if count < MAX_MESSAGE_IMAGES {
            let mut expected = vec![original; count];
            expected.push(image);
            assert_eq!(body.images, expected);
            assert_eq!(body.text, "Review this image");
            assert!(body.follow_ups.is_empty());
            continue;
        }
        assert_eq!(body.images, vec![original; count]);
        let [follow_up] = body.follow_ups.as_slice() else {
            panic!("expected the cancelled message to be kept as a follow-up");
        };
        assert_eq!(follow_up.text, "Review this image");
        assert_eq!(follow_up.images, [image]);
    }
}

fn chat_shell(
    id: &str,
    seq: u64,
    status: artisan_api::Status,
    background: bool,
) -> artisan_api::Item {
    artisan_api::Item {
        id: artisan_api::ItemId(id.into()),
        thread_id: ThreadId("chat".into()),
        position: seq,
        seq,
        run_id: None,
        parent_id: None,
        status,
        created_at: 0,
        updated_at: 0,
        kind: artisan_api::ItemKind::Tool {
            tool: artisan_api::ToolKind::Shell {
                command: "cargo test".into(),
                cwd: None,
                background,
                watch: false,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
    }
}

fn chat_run(seq: u64, engine: artisan_api::EngineId) -> artisan_api::Run {
    artisan_api::Run {
        config: None,
        id: artisan_api::RunId("run".into()),
        thread_id: ThreadId("chat".into()),
        engine,
        model: None,
        input_cutoff: 0,
        state: artisan_api::RunState::Running,
        usage: artisan_api::Usage::default(),
        session_id: None,
        seq,
        started_at: 1,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

fn publish(setup: &mut ThreadComposer, events: Vec<artisan_api::Event>) {
    for event in events {
        setup.forge.forge.publish(event);
    }
    setup.forge.apply_published();
}

#[test]
fn a_steer_typed_while_claude_waits_on_a_command_interrupts_the_command() {
    use crate::composer::view::Primary;
    use artisan_api::{EngineId, Event, SendMessage, Status, Steer};
    let mut setup = thread_composer();
    publish(
        &mut setup,
        vec![
            Event::Run {
                run: chat_run(4, EngineId::Claude),
            },
            Event::Item {
                item: chat_shell("watcher", 5, Status::Running, true),
            },
        ],
    );
    setup
        .composer
        .editor
        .borrow_mut()
        .set_text("skip the tests");
    assert_eq!(
        setup.composer.primary(setup.forge.host()).0,
        Primary::Send,
        "a background shell does not hold the turn, so the steer goes in as usual"
    );

    publish(
        &mut setup,
        vec![Event::Item {
            item: chat_shell("tests", 6, Status::Running, false),
        }],
    );
    assert_eq!(
        setup.composer.primary(setup.forge.host()).0,
        Primary::InterruptSteer
    );
    setup.composer.editor.borrow_mut().set_text("");
    assert_eq!(
        setup.composer.primary(setup.forge.host()).0,
        Primary::Stop,
        "with nothing typed the button still stops the run"
    );

    publish(
        &mut setup,
        vec![Event::ItemState {
            id: artisan_api::ItemId("tests".into()),
            thread_id: ThreadId("chat".into()),
            status: Status::Done,
            holds_the_turn: Some(false),
        }],
    );
    setup
        .composer
        .editor
        .borrow_mut()
        .set_text("skip the tests");
    assert_eq!(
        setup.composer.primary(setup.forge.host()).0,
        Primary::Send,
        "once the command ends the steer no longer needs to interrupt"
    );

    publish(
        &mut setup,
        vec![Event::Item {
            item: chat_shell("again", 7, Status::Running, false),
        }],
    );
    setup
        .composer
        .send(setup.forge.host())
        .expect("the steer is sent");
    let forge = &mut setup.forge;
    let sent = test_support::wait::wait_for(
        "the steer goes out",
        std::time::Duration::from_secs(10),
        || {
            drain_draft_writes(forge);
            forge
                .forge
                .try_take("POST", "/threads/chat/messages")
                .map(|post| post.json::<SendMessage>())
        },
    );
    assert_eq!(sent.steer, Steer::Interrupt);
}

#[test]
fn a_command_seen_only_as_a_summary_still_makes_the_steer_interrupt() {
    use crate::composer::view::Primary;
    use artisan_api::{EngineId, Event, ItemId, Status};
    let mut setup = thread_composer();
    publish(
        &mut setup,
        vec![
            Event::Run {
                run: chat_run(4, EngineId::Claude),
            },
            Event::ItemState {
                id: ItemId("tests".into()),
                thread_id: ThreadId("chat".into()),
                status: Status::Running,
                holds_the_turn: Some(true),
            },
        ],
    );
    setup
        .composer
        .editor
        .borrow_mut()
        .set_text("skip the tests");
    assert_eq!(
        setup.composer.primary(setup.forge.host()).0,
        Primary::InterruptSteer,
        "a command that started while the thread was in the background holds the turn too"
    );

    publish(
        &mut setup,
        vec![Event::ItemState {
            id: ItemId("tests".into()),
            thread_id: ThreadId("chat".into()),
            status: Status::Running,
            holds_the_turn: None,
        }],
    );
    assert_eq!(
        setup.composer.primary(setup.forge.host()).0,
        Primary::InterruptSteer,
        "an older Forge that does not say whether the command holds the turn leaves it holding"
    );
}

#[test]
fn a_steer_never_interrupts_engines_that_take_it_mid_command() {
    use crate::composer::view::Primary;
    use artisan_api::{EngineId, Event, Status};
    let mut setup = thread_composer();
    publish(
        &mut setup,
        vec![
            Event::Run {
                run: chat_run(4, EngineId::Codex),
            },
            Event::Item {
                item: chat_shell("tests", 5, Status::Running, false),
            },
        ],
    );
    setup
        .composer
        .editor
        .borrow_mut()
        .set_text("skip the tests");
    assert_eq!(setup.composer.primary(setup.forge.host()).0, Primary::Send);
}

#[test]
fn a_command_already_running_when_the_editor_connects_still_turns_send_gold() {
    use crate::composer::view::Primary;
    use artisan_api::{EngineId, Event, PendingItem};
    let mut state = test_support::editor::forge::empty_state();
    state.runs.push(chat_run(4, EngineId::Claude));
    state.turn_holders.push(PendingItem {
        id: artisan_api::ItemId("tests".into()),
        thread_id: ThreadId("chat".into()),
    });
    let mut forge = test_support::editor::core::StubbedHost::start(state, axum::Router::new());
    forge.forge.publish(Event::Thread {
        thread: chat_thread(),
    });
    forge.apply_published();
    let directory = tempfile::tempdir().unwrap();
    let mut sessions = crate::composer::persistence::DraftSessions::with_spool(
        crate::composer::spool::DraftSpool::new(
            directory.path(),
            crate::composer::spool::LocalDisk::shared(),
        ),
    );
    let mut composer = super::Composer::new(&forge.core, &mut sessions, chat_target(&forge));
    load_chat_draft(&mut forge, &mut composer);
    composer.editor.borrow_mut().set_text("skip the tests");
    assert_eq!(composer.primary(forge.host()).0, Primary::InterruptSteer);
}
