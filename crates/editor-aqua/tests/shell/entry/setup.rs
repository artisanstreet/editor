use super::{
    Action, Enrollment, Entry, Feature, Page, Patience, Setup,
    connecting::{Stage, Standing},
    save::Progress,
};
use crate::core::{Clock, LocalForge};
use test_support::editor::{core::StubbedHost, forge::empty_state};
use test_support::wait::{LIVENESS, wait_until};

#[test]
fn the_conditional_steps_follow_the_latest_choices_in_both_directions() {
    let directory = tempfile::tempdir().unwrap();
    let core = test_support::editor::core::test_core(directory.path());
    let mut setup = Setup::default();
    for (voice, path) in [
        (true, vec![Page::Features, Page::Speech, Page::Defaults]),
        (false, vec![Page::Features, Page::Defaults]),
    ] {
        setup.features.insert(Feature::Voice, voice);
        setup.page = Page::Engines;
        for &page in &path {
            setup.page = setup.next(&core);
            assert_eq!(setup.page, page);
        }
        for &page in path.iter().rev().skip(1) {
            setup.page = setup.previous(&core);
            assert_eq!(setup.page, page);
        }
        assert_eq!(setup.previous(&core), Page::Engines);
    }
}

#[test]
fn a_computer_without_remote_desktop_is_offered_it_before_the_last_step() {
    let directory = tempfile::tempdir().unwrap();
    let core = test_support::editor::core::test_core(directory.path());
    let mut setup = Setup {
        page: Page::Features,
        offers_desktop: true,
        ..Setup::default()
    };
    setup.features.insert(Feature::Voice, false);
    for page in [Page::Desktop, Page::Defaults] {
        setup.page = setup.next(&core);
        assert_eq!(setup.page, page);
    }
    for page in [Page::Desktop, Page::Features] {
        setup.page = setup.previous(&core);
        assert_eq!(setup.page, page);
    }
}

#[test]
fn only_the_request_started_by_this_setup_proceeds_without_another_confirmation() {
    let claim = LocalForge::Claimed { email: None };
    assert!(!Enrollment::Waiting.automatic(&claim));
    assert!(Enrollment::Waiting.automatic(&LocalForge::Unenrolled));
    assert!(!Enrollment::Claiming.automatic(&LocalForge::OtherAccount));
    assert!(!Enrollment::Claiming.automatic(&LocalForge::Pending));
    assert!(!Enrollment::Claiming.automatic(&LocalForge::Unenrolled));
    assert!(Enrollment::Claiming.automatic(&claim));
    assert!(!Enrollment::Confirming.automatic(&claim));
    assert!(!Enrollment::Waiting.automatic(&LocalForge::Revoked {
        machine_id: "studio".into()
    }));
}

#[test]
fn new_accounts_open_the_workspace_and_publish_preferences_once_the_last_page_is_confirmed() {
    use axum::routing::get;
    let routes = axum::Router::new()
        .route(
            "/prompt",
            get(|| async { axum::Json(artisan_api::GlobalPrompt::default()) }),
        )
        .route(
            "/skills/catalog",
            get(|| async { axum::Json(Vec::<artisan_api::CatalogSkill>::new()) }),
        );
    let mut stub = StubbedHost::start_on_this_computer(empty_state(), routes, Clock::system());
    let core = &mut stub.core;
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    entry.sync(core);
    entry.setup.page = Page::Connecting;
    wait_until("open engine setup for a new account", LIVENESS, || {
        core.drain();
        entry.drain(core);
        entry.setup.page == Page::Engines
    });
    core.set_setting("microphone", "Studio input".into())
        .unwrap();
    for action in [
        Action::Next,
        Action::Feature(Feature::Notifications, false),
        Action::Next,
    ] {
        entry.setup.action.replace(Some(action));
        entry.dispatch(core);
    }
    assert_eq!(entry.setup.page, Page::Defaults);
    assert!(!core.account().fleet().unwrap().preferences.setup_complete());
    entry.setup.action.replace(Some(Action::Next));
    entry.dispatch(core);
    assert_eq!(entry.setup.page, Page::Defaults);
    wait_until("open the workspace", LIVENESS, || {
        core.drain();
        entry.drain(core);
        entry.setup.page == Page::Workspace
    });
    assert!(core.account().setup_complete());
    wait_until("publish preferences", LIVENESS, || {
        core.drain();
        entry.sync(core);
        entry.drain(core);
        assert_eq!(entry.setup.page, Page::Workspace);
        !core.account().publishing_fleet()
    });
    assert!(entry.setup.take_reveal());
    assert!(!entry.setup.take_reveal());
    let fleet = core.account().fleet().unwrap();
    assert_eq!(fleet.revision, 1);
    assert!(fleet.preferences.setup_complete());
    assert!(!fleet.preferences.matches("notifications", &false.into()));
    assert_eq!(core.settings().get("notifications"), Some(&false.into()));
    assert!(
        !fleet
            .preferences
            .matches("microphone", &"Studio input".into())
    );
    assert!(core.account().setup_complete());
}

#[test]
fn already_configured_accounts_restore_without_answering_questions_or_republishing() {
    let mut stub =
        StubbedHost::start_on_this_computer(empty_state(), axum::Router::new(), Clock::system());
    let core = &mut stub.core;
    let mut preferences = artisan_account::network::fleet::Preferences::default();
    preferences.record("theme", &"light".into());
    preferences.record("suggestions", &false.into());
    preferences.complete_setup();
    core.account_mut().publish_fleet(preferences, true);
    wait_until("another computer has completed setup", LIVENESS, || {
        core.drain();
        !core.account().publishing_fleet()
    });
    assert!(!core.account().setup_complete());
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    entry.sync(core);
    entry.setup.page = Page::Connecting;
    assert!(entry.drain(core));
    assert_eq!(entry.setup.page, Page::Workspace);
    assert_eq!(core.settings().get("theme"), Some(&"light".into()));
    assert!(core.account().setup_complete());
    assert!(!core.account().publishing_fleet());
    assert_eq!(core.account().fleet().unwrap().revision, 1);
    assert!(!stub.forge.asked("GET", "/prompt"));
    assert!(!stub.forge.asked("GET", "/skills/catalog"));
}

#[test]
fn a_restored_computer_asks_for_claudes_sign_in_then_opens_the_workspace_by_itself() {
    use artisan_api::{EngineId, EngineStatus, Event, InstallState, SignInState};
    let mut state = empty_state();
    state.engines.push(EngineStatus {
        discovery: artisan_api::DiscoveryState::Unknown,
        engine: EngineId::Claude,
        install: InstallState::Installed {
            version: "1.0.0".into(),
            update: None,
        },
        sign_in: SignInState::SignedOut,
        models: std::sync::Arc::from([]),
        default_model: None,
        commands: std::sync::Arc::from([]),
        usage: None,
        integrity: None,
        versions: std::sync::Arc::from([]),
        partial_models: false,
        partial_commands: false,
        accounts: Vec::new(),
        primary_pooling: artisan_api::Pooling::Included,
    });
    let mut stub = StubbedHost::start_on_this_computer(state, axum::Router::new(), Clock::system());
    let core = &mut stub.core;
    let mut preferences = artisan_account::network::fleet::Preferences::default();
    preferences.record("claude_enabled", &true.into());
    preferences.complete_setup();
    core.account_mut().publish_fleet(preferences, true);
    wait_until("another computer has completed setup", LIVENESS, || {
        core.drain();
        !core.account().publishing_fleet()
    });
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    entry.sync(core);
    entry.setup.page = Page::Connecting;
    assert!(entry.drain(core));
    assert_eq!(entry.setup.page, Page::Accounts);
    entry.drain(core);
    assert_eq!(entry.setup.page, Page::Accounts);
    stub.forge.publish(Event::EngineSignIn {
        engine: EngineId::Claude,
        sign_in: SignInState::SignedIn {
            account: None,
            plan: None,
        },
        revision: None,
    });
    wait_until(
        "the workspace opens once Claude is signed in",
        LIVENESS,
        || {
            core.drain();
            entry.drain(core);
            entry.setup.page == Page::Workspace
        },
    );
    assert!(core.account().setup_complete());
}

fn setup_titlebar() -> aqua_ui::element::Element {
    use aqua_ui::{element::Container, style::Style};

    Container::new()
        .height(crate::ui::chrome::TITLEBAR_HEIGHT)
        .style(Style::new().flex_shrink(0.0))
        .build()
}

#[test]
fn short_windows_reach_setup_actions_and_the_next_page_starts_at_the_top() {
    use crate::shell::{host::ShellResources, wheel::keyed_node};
    use crate::ui::theme::ArtisanTheme;
    use aqua_core::{InputEvent, Point, ScrollDelta};

    let directory = tempfile::tempdir().unwrap();
    let core = test_support::editor::core::test_core(directory.path());
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    let theme = ArtisanTheme::resolved();
    let mut resources = ShellResources::new(1.0).unwrap();
    let app = &mut resources.ui;
    app.set_viewport(500.0, 480.0, 1.0);
    let screen = |entry: &Entry| {
        entry
            .setup_screen(&core, &theme, setup_titlebar(), 500.0, 480.0)
            .with_key("wizard")
    };
    entry.setup.page = Page::Features;
    app.mount(|_| screen(&entry)).unwrap();
    for page in [Page::Features, Page::Speech, Page::Defaults] {
        entry.setup.page = page;
        app.refresh_subtree("wizard", screen(&entry)).unwrap();
        app.build_frame().unwrap();
        let viewport = keyed_node(app, "settings-main-scroll").unwrap();
        assert_eq!(app.tree().scroll_offset(viewport).unwrap(), Point::ZERO);
        app.handle_input(&InputEvent::Scroll {
            source: aqua_core::ScrollSource::Wheel,
            phase: aqua_core::ScrollPhase::NotReported,
            at: Point::new(240.0, 252.0),
            delta: ScrollDelta::Pixels { x: 0.0, y: 1700.0 },
        });
        app.build_frame().unwrap();
        app.refresh_subtree("wizard", screen(&entry)).unwrap();
        app.build_frame().unwrap();
        let back = keyed_node(app, "setup-Back").unwrap();
        let rect = app.tree().visual_rect(back).unwrap();
        assert!(
            rect.y > 0.0 && rect.y + rect.h <= 480.0,
            "{page:?} {rect:?}"
        );
    }
}

#[test]
fn every_step_shows_its_proceed_button_without_scrolling() {
    use crate::shell::{host::ShellResources, wheel::keyed_node};
    use crate::ui::{form::Form, theme::ArtisanTheme};
    use aqua_ui::tree::NodeKind;

    let email = "a-long-address@company.example";
    let mut state = empty_state();
    let mut engine = test_support::editor::forge::every_setting_engine();
    engine.sign_in = artisan_api::SignInState::SignedIn {
        account: Some(email.into()),
        plan: None,
    };
    state.engines.push(engine);
    let host = StubbedHost::start_on_this_computer(state, axum::Router::new(), Clock::system());
    let core = &host.core;
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    for (width, height) in [
        (1100.0, 1000.0),
        (1100.0, 700.0),
        (800.0, 480.0),
        (844.0, 390.0),
        (390.0, 660.0),
        (320.0, 550.0),
    ] {
        let mut theme = ArtisanTheme::resolved();
        theme.form = Form::of(width, height);
        for page in [
            Page::Engines,
            Page::Accounts,
            Page::Features,
            Page::Speech,
            Page::Defaults,
        ] {
            entry.setup.page = page;
            let mut resources = ShellResources::new(1.0).unwrap();
            let app = &mut resources.ui;
            app.set_viewport(width, height, 1.0);
            app.mount(|_| entry.setup_screen(core, &theme, setup_titlebar(), width, height))
                .unwrap();
            app.build_frame().unwrap();
            let button = [
                "setup-Continue",
                "setup-Skip for now",
                "setup-skip-accounts",
                "setup-Download and continue",
            ]
            .into_iter()
            .find_map(|key| keyed_node(app, key))
            .and_then(|button| app.tree().visual_rect(button))
            .unwrap();
            let end = keyed_node(app, "setup-Back")
                .map_or(height, |back| app.tree().visual_rect(back).unwrap().y);
            assert!(
                button.y > 0.0 && button.y + button.h <= end,
                "{page:?} at {width} x {height}: {button:?} ends above {end}"
            );
            let content = keyed_node(app, "settings-main-scroll").unwrap();
            let shown = app.tree().rect(content).unwrap().h;
            let whole = app.tree().content_size(content).unwrap().h;
            if page == Page::Engines {
                let tree = app.tree();
                let label = tree
                    .traverse()
                    .into_iter()
                    .find_map(|id| {
                        let NodeKind::Text(text) = &tree.get(id)?.kind else {
                            return None;
                        };
                        (text.text() == email).then_some(tree.visual_rect(id)?)
                    })
                    .expect("the signed-in account is shown");
                let claude = tree
                    .visual_rect(keyed_node(app, "setup-engine-claude").unwrap())
                    .unwrap();
                assert!(
                    claude.x <= label.x && label.right() <= claude.right(),
                    "{label:?} escaped {claude:?}"
                );
            }
            if page == Page::Engines && theme.form == Form::Short {
                let viewport = app.tree().visual_rect(content).unwrap();
                for engine in artisan_api::EngineId::ALL {
                    let key = format!("setup-engine-{engine}");
                    let card = app
                        .tree()
                        .visual_rect(keyed_node(app, &key).unwrap())
                        .unwrap();
                    assert!(
                        viewport.y <= card.y && card.bottom() <= viewport.bottom(),
                        "{engine} installation controls are cut off at {width} x {height}: {card:?} in {viewport:?}"
                    );
                }
            }
            assert!(
                shown >= whole.min(96.0),
                "{page:?} at {width} x {height}: {shown} of {whole} shown"
            );
        }
    }
}

#[test]
fn upgrading_local_enrolls_the_same_forge_and_keeps_its_settings_without_more_questions() {
    use crate::core::HostId;
    use axum::routing::get;

    let routes = axum::Router::new()
        .route(
            "/prompt",
            get(|| async {
                axum::Json(artisan_api::GlobalPrompt {
                    version: 2,
                    text: "Talk me through changes".into(),
                    ..artisan_api::GlobalPrompt::default()
                })
            }),
        )
        .route(
            "/skills/catalog",
            get(|| async { axum::Json(Vec::<artisan_api::CatalogSkill>::new()) }),
        );
    let mut state = empty_state();
    state.settings.insert("suggestions".into(), false.into());
    let (mut host, email) = StubbedHost::before_upgrade(state, routes);
    let core = &mut host.core;
    core.account_mut().use_local();
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    wait_until("open the Local Forge", LIVENESS, || {
        core.drain();
        entry.sync(core);
        entry.drain(core);
        entry.setup.page == Page::Engines
    });
    assert_eq!(core.active_host().unwrap().id, HostId::local());
    for action in [
        Action::Next,
        Action::Feature(Feature::Notifications, false),
        Action::Next,
        Action::Next,
    ] {
        entry.setup.action.replace(Some(action));
        entry.dispatch(core);
    }
    wait_until("save Local preferences", LIVENESS, || {
        core.drain();
        entry.drain(core);
        entry.setup.page == Page::Workspace
    });
    assert!(core.account().is_local());
    assert!(core.account().fleet().is_none());

    core.account_mut().upgrade();
    core.drain();
    entry.sync(core);
    assert_eq!(entry.setup.page, Page::Workspace);
    assert!(
        core.active_host()
            .is_some_and(crate::core::HostData::is_live)
    );
    core.account_mut().request_link(&email, "Studio".into());
    wait_until(
        "publish the existing Local setup to a new Cloud account",
        LIVENESS,
        || {
            core.drain();
            entry.sync(core);
            entry.dispatch(core);
            entry.drain(core);
            assert!(
                matches!(
                    entry.setup.page,
                    Page::SignIn | Page::Connecting | Page::Workspace
                ),
                "{:?}",
                entry.setup.page
            );
            assert!(
                core.account().last_error().is_none(),
                "{:?}",
                core.account().last_error()
            );
            entry.setup.page == Page::Workspace
                && !core.account().upgrading()
                && !core.account().publishing_fleet()
        },
    );
    let fleet = core.account().fleet().unwrap();
    assert!(fleet.preferences.setup_complete());
    assert!(
        fleet
            .preferences
            .matches("global_prompt", &"Talk me through changes".into())
    );
    assert!(!fleet.preferences.matches("notifications", &false.into()));
    assert_eq!(core.settings().get("notifications"), Some(&false.into()));
    assert!(fleet.preferences.matches("suggestions", &false.into()));
    assert_eq!(core.active_host().unwrap().id.0, "studio");
    assert!(core.host(&HostId::local()).is_none());
    assert!(!core.account().upgrading());
    assert!(core.account().setup_complete());
}

#[test]
fn an_approved_sign_in_finishes_without_waiting_for_another_input() {
    use crate::core::{AccountPhase, EntryGate};
    use crate::shell::application::ShellApplication;
    let stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut app = ShellApplication::new(
        crate::core::EditorFiles {
            dir: stub.directory.path().to_owned(),
        },
        crate::shell::host::ShellResources::new(1.0).unwrap(),
        crate::shell::root::RootViews::default(),
    );
    app.shell.core = stub.core;
    let account = app
        .shell
        .core
        .account()
        .profile()
        .unwrap()
        .account_id
        .clone();
    app.shell.core.account_mut().sign_out();
    wait_until("the account to sign out", LIVENESS, || {
        app.shell.drain(true, app.ui.ui_mut());
        matches!(app.shell.core.entry_gate(), EntryGate::SignedOut)
    });
    app.shell.entry.setup.page = Page::SignIn;
    app.shell.core.account_mut().request_link(
        &test_support::editor::account::email_of(&account),
        "Test".into(),
    );
    wait_until("the sign-in to finish", LIVENESS, || {
        app.shell.drain(true, app.ui.ui_mut());
        assert!(
            !matches!(
                app.shell.core.account().phase(),
                AccountPhase::EmailApproved { .. }
            ),
            "the approval is waiting for another input"
        );
        matches!(app.shell.core.entry_gate(), EntryGate::Ready { .. })
    });
}

struct Assistant {
    requests: Vec<aqua_protocol::A11yActionRequest>,
}

impl aqua::AccessSink for Assistant {
    fn needs_snapshot(&self) -> bool {
        false
    }

    fn apply(&mut self, _update: &aqua_protocol::AccessTreeUpdate) {}

    fn drain_actions(&mut self) -> Vec<aqua_protocol::A11yActionRequest> {
        std::mem::take(&mut self.requests)
    }
}

#[test]
fn an_address_filled_in_by_an_accessibility_tool_is_kept_and_shown() {
    use crate::core::EntryGate;
    use crate::shell::application::ShellApplication;
    use aqua_protocol::{A11yAction, A11yActionData, A11yActionRequest};
    use test_support::editor::shell::{headless, window_id};
    let stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut app = ShellApplication::new(
        crate::core::EditorFiles {
            dir: stub.directory.path().to_owned(),
        },
        crate::shell::host::ShellResources::new(1.0).unwrap(),
        crate::shell::root::RootViews::default(),
    );
    app.shell.core = stub.core;
    app.initial = None;
    app.notifications_start = crate::shell::application::NotificationStart::Disabled;
    app.shell.core.account_mut().sign_out();
    wait_until("the account to sign out", LIVENESS, || {
        app.shell.drain(true, app.ui.ui_mut());
        matches!(app.shell.core.entry_gate(), EntryGate::SignedOut)
    });
    app.shell.entry.setup.page = Page::SignIn;
    let mut runtime = headless(aqua::prelude::ObservedWindowState::new(
        window_id(),
        "Editor".into(),
        aqua::prelude::WindowOptions::default().inner_size,
    ));
    runtime.dispatch_start(&mut app, window_id());
    app.ui.ui_mut().layout().unwrap();
    let field = {
        let tree = app.ui.ui().tree();
        let fields: Vec<_> = tree
            .traverse()
            .into_iter()
            .filter(|node| !tree.is_access_hidden(*node) && tree.editor_snapshot(*node).is_some())
            .collect();
        assert_eq!(
            fields.len(),
            1,
            "one field is offered to accessibility tools"
        );
        fields[0]
    };
    runtime.attach_access(
        window_id(),
        Box::new(Assistant {
            requests: vec![A11yActionRequest {
                node: field,
                action: A11yAction::SetValue,
                data: A11yActionData::Value("someone@example.com".into()),
            }],
        }),
    );
    runtime.drain_access_actions(&mut app, window_id());
    app.ui.ui_mut().layout().unwrap();
    let email = &app.shell.entry.controller.sign_in.email;
    assert_eq!(email.borrow().text(), "someone@example.com");
    assert!(
        app.ui
            .ui()
            .tree()
            .traverse()
            .into_iter()
            .filter_map(|node| app.ui.ui().tree().editor_snapshot(node))
            .any(|shown| shown.text == "someone@example.com"),
        "the field shows the address"
    );
}

#[test]
fn the_welcome_gives_way_to_the_account_choice_without_input() {
    use std::time::Duration;
    let start = aqua::Instant::ZERO;
    let at = |ms| start + Duration::from_millis(ms);
    for reduced in [false, true] {
        let mut setup = Setup {
            page: Page::Welcome,
            ..Setup::default()
        };
        assert!(setup.play_intro(at(0), reduced).1.is_some());
        let (_, mut wake) = setup.play_intro(at(1_000), reduced);
        assert!(
            wake.is_some(),
            "the welcome still needs to advance after one second"
        );
        assert_eq!(setup.page, Page::Welcome);
        test_support::assert_near!(setup.scene.greeting.opacity, 1.0);
        let mut now = at(1_000);
        while let Some(next) = wake {
            assert!(now < at(10_000), "the welcome never finished");
            now += match next {
                super::Wake::NextFrame => Duration::from_millis(16),
                super::Wake::After(wait) => wait,
            };
            wake = setup.play_intro(now, reduced).1;
        }
        assert_eq!(setup.page, Page::Choice);
        test_support::assert_near!(setup.scene.choice.opacity, 1.0);
        assert!(!setup.play_intro(now, reduced).0);
    }
}

#[test]
fn a_stalled_frame_still_brings_the_welcome_to_full_strength() {
    use std::time::Duration;
    let start = aqua::Instant::ZERO;
    let mut setup = Setup {
        page: Page::Welcome,
        ..Setup::default()
    };
    setup.play_intro(start, false);
    setup.play_intro(start + Duration::from_millis(100), false);
    assert!(setup.scene.greeting.opacity < 1.0);
    let (changed, _) = setup.play_intro(start + Duration::from_millis(900), false);
    assert!(changed);
    test_support::assert_near!(setup.scene.greeting.opacity, 1.0);
}

#[test]
fn connecting_stays_quiet_then_explains_the_wait_and_finally_offers_a_retry() {
    use std::time::Duration;
    let start = aqua::Instant::ZERO;
    let mut patience = Patience::Fresh.wait(start);
    let mut now = start;
    let mut seen = vec![patience.stage()];
    while let Some(super::Wake::After(wait)) = patience.wake(now) {
        assert!(wait > Duration::ZERO, "the wait never advances");
        now += wait;
        patience = patience.wait(now);
        seen.push(patience.stage());
    }
    assert_eq!(seen, [Stage::Quiet, Stage::Waiting, Stage::Stuck]);
}

#[test]
fn a_failed_save_stays_on_the_last_page_and_continue_tries_again() {
    use axum::{
        http::StatusCode,
        routing::{get, put},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let broken = Arc::new(AtomicBool::new(true));
    let failing = Arc::clone(&broken);
    let routes = axum::Router::new()
        .route(
            "/prompt",
            get(|| async { axum::Json(artisan_api::GlobalPrompt::default()) }).merge(put(
                move || {
                    let failing = failing.load(Ordering::SeqCst);
                    async move {
                        if failing {
                            Err(StatusCode::INTERNAL_SERVER_ERROR)
                        } else {
                            Ok(axum::Json(artisan_api::GlobalPrompt::default()))
                        }
                    }
                },
            )),
        )
        .route(
            "/skills/catalog",
            get(|| async { axum::Json(Vec::<artisan_api::CatalogSkill>::new()) }),
        );
    let mut stub = StubbedHost::start_on_this_computer(empty_state(), routes, Clock::system());
    let core = &mut stub.core;
    let mut entry = Entry::new(None, crate::shell::selection::SelectionAllocator::default());
    entry.sync(core);
    entry.setup.page = Page::Connecting;
    wait_until("open engine setup", LIVENESS, || {
        core.drain();
        entry.drain(core);
        entry.setup.page == Page::Engines
    });
    entry.setup.page = Page::Defaults;
    entry
        .setup
        .instructions
        .borrow_mut()
        .set_text("Explain trade-offs");
    entry.setup.action.replace(Some(Action::Next));
    entry.dispatch(core);
    wait_until("report the failed save", LIVENESS, || {
        core.drain();
        entry.drain(core);
        matches!(entry.setup.save, Progress::Failed(_))
    });
    assert_eq!(entry.setup.page, Page::Defaults);
    assert!(matches!(entry.standing(core), Standing::Problem(_)));
    broken.store(false, Ordering::SeqCst);
    entry.setup.action.replace(Some(Action::Next));
    entry.dispatch(core);
    wait_until("open the workspace", LIVENESS, || {
        core.drain();
        entry.drain(core);
        entry.setup.page == Page::Workspace
    });
}

#[test]
fn sign_in_measures_new_validation_text_before_clipping_its_last_line() {
    use crate::frame::sign_in::{EMAIL_FEEDBACK, Event};
    use crate::shell::application::{NotificationStart, ShellApplication};
    use crate::shell::host::ShellResources;
    use crate::shell::root::RootViews;
    use test_support::editor::shell::{headless, window_id};

    let directory = tempfile::tempdir().unwrap();
    let resources = ShellResources::new(1.0).unwrap();
    let mut app = ShellApplication::new(
        crate::core::EditorFiles {
            dir: directory.path().to_owned(),
        },
        resources,
        RootViews::default(),
    );
    app.initial = None;
    app.notifications_start = NotificationStart::Disabled;
    app.shell.entry.sync(&app.shell.core);
    app.shell.entry.setup.page = Page::SignIn;
    let mut size = aqua::prelude::WindowOptions::default().inner_size;
    size.width = 1000.0;
    size.height = 720.0;
    let mut runtime = headless(aqua::prelude::ObservedWindowState::new(
        window_id(),
        "Editor".into(),
        size,
    ));
    runtime.dispatch_start(&mut app, window_id());
    app.ui
        .ui_mut()
        .host_mut()
        .motion_mut()
        .set_reduced_motion(aqua_ui::motion::ReducedMotion::Reduce, 0.0);
    app.ui.ui_mut().build_frame().unwrap();
    runtime.dispatch_frame_completed(&mut app, window_id(), 1);
    let mut sequence = 1;
    let mut submit = |email: &str| {
        app.shell
            .entry
            .controller
            .sign_in
            .email
            .borrow_mut()
            .set_text(email);
        app.shell.entry.sign_in.emit()(Event::SubmitEmail);
        runtime.dispatch_wake(&mut app, window_id());
        sequence += 1;
        app.ui.ui_mut().build_frame().unwrap();
        let ui = app.ui.ui();
        let feedback = ui.find_debug_selector(EMAIL_FEEDBACK).unwrap();
        let bounds = ui.tree().visual_rect(feedback).unwrap();
        let clip = ui.tree().observe_clip(feedback);
        assert!(
            clip.y <= bounds.y && bounds.bottom() <= clip.bottom() + 0.5,
            "Feedback {bounds:?} clipped to {clip:?}"
        );
        runtime.dispatch_frame_completed(&mut app, window_id(), sequence);
        bounds.h
    };
    let missing = submit("");
    let malformed = submit("invalid");
    assert!(
        malformed > missing,
        "The second warning must wrap onto another line"
    );
}
