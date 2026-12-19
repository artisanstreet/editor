use aqua_text::{SharedFonts, SharedRuns};
use artisan_api::tls::{Identity, fingerprint};
use editor_aqua::composer::controller::ComposerTarget;
use editor_aqua::composer::view::ComposerOwner;
use editor_aqua::core::{Core, ForgeClient, HostConfig, HostId, HostKind};
use editor_aqua::ui::theme::ArtisanTheme;

const SENT: &str = "Work is his work skill: do the entire feature request, not one step and not half of it.\n\nAnd review spawns two reviewers that look for footguns and bad state handling.";

fn card(owner: &ComposerOwner, core: &Core, host: &HostId) -> aqua_ui::element::Element {
    aqua_ui::element::Container::new()
        .width(700.0)
        .height(500.0)
        .child(owner.card(
            &ArtisanTheme::resolved(),
            core.host(host).unwrap(),
            false,
            "",
            None,
            None,
            None,
            None,
        ))
        .build()
}

#[test]
fn a_sent_message_leaves_the_prompt_on_screen_at_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let identity = Identity::generate("composer-view").unwrap();
    let print = fingerprint(identity.certificate_der().unwrap().as_ref());
    let forge = test_support::net::SilentListener::bind();
    let address = forge.address().to_string();
    let client = ForgeClient::new(&address, &print, &identity).unwrap();
    let host = HostId("composer-view".into());
    test_support::editor::core::connect_client(
        &mut core,
        &HostConfig {
            id: host.clone(),
            name: "Forge".into(),
            address,
            fingerprint: print,
            kind: HostKind::Local,
        },
        client,
    );
    let (_spool, mut sessions) = crate::composer::draft_sessions();
    let owner = ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: host.clone(),
            project: None,
        },
        std::rc::Rc::new(|_| {}),
    );
    owner.controller.borrow().editor.borrow_mut().set_text(SENT);
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(700.0, 500.0, 1.0);
    let typed = card(&owner, &core, &host);
    app.mount(move |_| typed).unwrap();
    app.build_frame().unwrap();
    let key = aqua_ui::tree::hash_key(owner.editor.text_key().unwrap());
    let prompt = app.tree().sole_node_with_key(key).unwrap();
    owner.editor.sync(app.tree_mut(), prompt);
    app.build_frame().unwrap();
    assert_eq!(app.tree().editor_snapshot(prompt).unwrap().text, SENT);
    owner.controller.borrow().editor.borrow_mut().set_text("");
    app.refresh(vec![card(&owner, &core, &host)]).unwrap();
    let prompt = app.tree().sole_node_with_key(key).unwrap();
    owner.editor.sync(app.tree_mut(), prompt);
    app.build_frame().unwrap();
    assert_eq!(app.tree().editor_snapshot(prompt).unwrap().text, "");
}

#[test]
fn moving_the_pointer_after_arrowing_hands_the_mention_highlight_back() {
    use editor_aqua::composer::mentions::{Kind, Row};
    use editor_aqua::composer::view::ComposerAction;
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let identity = Identity::generate("composer-mentions").unwrap();
    let print = fingerprint(identity.certificate_der().unwrap().as_ref());
    let forge = test_support::net::SilentListener::bind();
    let address = forge.address().to_string();
    let client = ForgeClient::new(&address, &print, &identity).unwrap();
    let host = HostId("composer-mentions".into());
    test_support::editor::core::connect_client(
        &mut core,
        &HostConfig {
            id: host.clone(),
            name: "Forge".into(),
            address,
            fingerprint: print,
            kind: HostKind::Local,
        },
        client,
    );
    let (_spool, mut sessions) = crate::composer::draft_sessions();
    let owner = ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host,
            project: None,
        },
        std::rc::Rc::new(|_| {}),
    );
    {
        let mut composer = owner.controller.borrow_mut();
        composer.mentions.catalog = ["alpha", "beta", "gamma"]
            .into_iter()
            .map(|name| Row::new(Kind::Thread, name.into(), name.into(), String::new()))
            .collect();
        composer.mentions.sync("@", 1);
    }
    let resting = aqua_core::Point::new(10.0, 10.0);
    assert!(!owner.mention_pointer(Some(resting)));
    owner.controller.borrow_mut().mentions.down();
    owner.dispatch_with_change(&mut core, ComposerAction::HoverMention(0, false), None);

    let (_, changed) =
        owner.dispatch_with_change(&mut core, ComposerAction::HoverMention(2, true), None);
    assert!(!changed);
    assert!(!owner.mention_pointer(Some(resting)));
    assert_eq!(owner.controller.borrow().mentions.highlighted, 1);

    assert!(owner.mention_pointer(Some(aqua_core::Point::new(12.0, 10.0))));
    assert_eq!(owner.controller.borrow().mentions.highlighted, 2);
}

#[test]
fn a_failed_stop_is_explained_on_the_card_until_dismissed() {
    use editor_aqua::composer::view::ComposerAction;
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let identity = Identity::generate("composer-notice").unwrap();
    let print = fingerprint(identity.certificate_der().unwrap().as_ref());
    let forge = test_support::net::SilentListener::bind();
    let address = forge.address().to_string();
    let client = ForgeClient::new(&address, &print, &identity).unwrap();
    let host = HostId("composer-notice".into());
    test_support::editor::core::connect_client(
        &mut core,
        &HostConfig {
            id: host.clone(),
            name: "Forge".into(),
            address,
            fingerprint: print,
            kind: HostKind::Local,
        },
        client,
    );
    let (_spool, mut sessions) = crate::composer::draft_sessions();
    let owner = ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: host.clone(),
            project: None,
        },
        std::rc::Rc::new(|_| {}),
    );
    owner.controller.borrow_mut().notice = Some(editor_aqua::core::Problem::detailed(
        "Couldn't stop the run.",
        "the host did not answer",
    ));
    let said = |owner: &ComposerOwner, core: &Core| {
        let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.set_viewport(700.0, 500.0, 1.0);
        let shown = card(owner, core, &host);
        app.mount(move |_| shown).unwrap();
        app.build_frame().unwrap();
        test_support::editor::ui::painted_texts(&app)
    };
    let shown = said(&owner, &core);
    assert!(shown.iter().any(|text| text == "Couldn't stop the run."));
    assert!(
        shown.iter().all(|text| !text.contains("did not answer")),
        "the cause is a detail, not painted: {shown:?}"
    );
    assert!(shown.iter().any(|text| text == "Dismiss"));
    owner.dispatch_with_change(&mut core, ComposerAction::DismissNotice, None);
    assert!(
        !said(&owner, &core)
            .iter()
            .any(|text| text.starts_with("Couldn't stop the run"))
    );
}

#[test]
fn sending_a_typed_message_draws_no_focus_ring_around_the_card() {
    use aqua_core::{DisplayItem, InputEvent, Key, KeyEvent, Modifiers};
    use editor_aqua::composer::view::ComposerAction;
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let identity = Identity::generate("composer-ring").unwrap();
    let print = fingerprint(identity.certificate_der().unwrap().as_ref());
    let forge = test_support::net::SilentListener::bind();
    let address = forge.address().to_string();
    let client = ForgeClient::new(&address, &print, &identity).unwrap();
    let host = HostId("composer-ring".into());
    test_support::editor::core::connect_client(
        &mut core,
        &HostConfig {
            id: host.clone(),
            name: "Forge".into(),
            address,
            fingerprint: print,
            kind: HostKind::Local,
        },
        client,
    );
    let (_spool, mut sessions) = crate::composer::draft_sessions();
    let owner = ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: host.clone(),
            project: Some(artisan_api::ProjectId::from("project")),
        },
        std::rc::Rc::new(|_| {}),
    );
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(700.0, 500.0, 1.0);
    crate::composer::recovered(owner.controller.borrow().session.as_ref().unwrap());
    {
        let mut composer = owner.controller.borrow_mut();
        composer.config = Some(artisan_api::EngineConfig::new(
            artisan_api::EngineId::Claude,
        ));
        composer.sync(&core);
    }
    let typing = card(&owner, &core, &host);
    app.mount(move |_| typing).unwrap();
    app.build_frame().unwrap();
    assert!(app.focus_key("composer-prompt"));
    app.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Char('a'),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    {
        let mut composer = owner.controller.borrow_mut();
        composer.editor.borrow_mut().set_text(SENT);
        composer.edited();
    }
    owner.dispatch_with_change(&mut core, ComposerAction::Send, None);
    app.refresh(vec![card(&owner, &core, &host)]).unwrap();
    app.build_frame().unwrap();
    let pending = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("composer-pending-prompt"));
    assert!(app.tree().sole_node_with_key(pending).is_some());
    let ring = app.tree().control_theme().focus_ring().color;
    assert!(
        !app.tree_mut().emit_scene().iter().any(|(_, item)| matches!(
            item,
            DisplayItem::Rect { border_color, .. } | DisplayItem::Quad { border_color, .. }
                if *border_color == ring
        ))
    );
}
