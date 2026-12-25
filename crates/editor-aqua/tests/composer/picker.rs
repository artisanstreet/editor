use artisan_api::{EngineConfig, EngineId, Model};
use editor_aqua::composer::picker::{Axis, AxisKey, AxisKeyResult, PickerState};

#[test]
fn keyboard_selection_and_hidden_choices_use_the_same_available_effort() {
    let mut picker = PickerState::default();
    picker.hide_bad_model_options = true;
    let model = Model {
        id: "claude-opus-5-5".into(),
        efforts: ["low", "medium", "high", "xhigh", "max"]
            .map(str::to_owned)
            .into(),
        ..Model::default()
    };
    let config = EngineConfig::new(EngineId::Claude);
    let options = picker.axis_options(Axis::Thinking, &config, Some(&model));
    assert_eq!(options.len(), 2);
    picker.axis_key(AxisKey::End, 0, options.len());
    let AxisKeyResult::Choose(index) = picker.axis_key(AxisKey::Accept, 0, options.len()) else {
        panic!("expected a choice")
    };
    assert_eq!(options[index].apply.effort.as_deref(), Some("high"));
    let config = EngineConfig {
        effort: Some("max".into()),
        ..config
    };
    let options = picker.axis_options(Axis::Thinking, &config, Some(&model));
    let selected = options.iter().find(|option| option.selected).unwrap();
    assert_eq!(selected.apply.effort.as_deref(), Some("high"));
    picker.hide_bad_model_options = false;
    let options = picker.axis_options(Axis::Thinking, &config, Some(&model));
    let selected = options.iter().find(|option| option.selected).unwrap();
    assert_eq!(selected.apply.effort.as_deref(), Some("max"));
}

#[test]
fn axes_offer_only_concrete_choices_and_resolve_inherited_selections() {
    use artisan_api::{ContextWindow, Speed};
    let picker = PickerState::default();
    let model = Model {
        efforts: vec!["low".into(), "medium".into(), "high".into()],
        default_effort: Some("low".into()),
        speeds: vec![
            Speed {
                id: "standard".into(),
                label: "Normal".into(),
                description: None,
                default: true,
            },
            Speed {
                id: "fast".into(),
                label: "Fast".into(),
                description: None,
                default: false,
            },
        ],
        context_windows: vec![ContextWindow {
            tokens: 500_000,
            override_tokens: None,
        }],
        ..Model::default()
    };
    let config = EngineConfig::new(EngineId::Codex);
    let coverage = Model {
        efforts: vec!["medium".into(), "ultra".into()],
        variants: ["none", "thinking", "creative"]
            .map(|id| artisan_api::Variant {
                id: id.into(),
                label: id.into(),
            })
            .into(),
        context_window: Some(1_000_000),
        ..model.clone()
    };
    let claude = EngineConfig::new(EngineId::Claude);
    for axis in Axis::PICKER {
        let options = picker.axis_options(axis, &claude, Some(&coverage));
        assert!(!options.is_empty(), "missing coverage for {axis:?}");
    }
    for (axis, count) in [(Axis::Thinking, 3), (Axis::Speed, 2), (Axis::Context, 1)] {
        let options = picker.axis_options(axis, &config, Some(&model));
        assert_eq!(options.len(), count);
        let selected = options.iter().find(|option| option.selected).unwrap();
        assert_eq!(selected.apply.variant, config.variant);
        assert_eq!(selected.apply.permissions, config.permissions);
    }
    let speeds = picker.axis_options(Axis::Speed, &config, Some(&model));
    let selected = speeds.iter().find(|option| option.selected).unwrap();
    assert_eq!(selected.apply.speed.as_deref(), Some("standard"));
    let efforts = picker.axis_options(Axis::Thinking, &config, Some(&model));
    let selected = efforts.iter().find(|option| option.selected).unwrap();
    assert_eq!(selected.apply.effort.as_deref(), Some("low"));
    let selected = picker
        .axis_options(Axis::Thinking, &config, Some(&model))
        .remove(0)
        .apply;
    assert_eq!(selected.effort.as_deref(), Some("low"));
    assert_eq!(selected.speed, None);
    assert_eq!(selected.options["thinking_level"], "light");
    let explicit = EngineConfig {
        effort: Some("high".into()),
        ..config
    };
    let options = picker.axis_options(Axis::Thinking, &explicit, Some(&model));
    let selected = options.iter().find(|option| option.selected).unwrap();
    assert_eq!(selected.apply.effort.as_deref(), Some("high"));
}

fn picker_host(
    name: &str,
) -> (
    tempfile::TempDir,
    editor_aqua::core::Core,
    editor_aqua::core::HostId,
) {
    use artisan_api::tls::{Identity, fingerprint};
    use editor_aqua::core::{ForgeClient, HostConfig, HostId, HostKind};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let identity = Identity::generate(name).unwrap();
    let print = fingerprint(identity.certificate_der().unwrap().as_ref());
    let client = ForgeClient::new("127.0.0.1:1", &print, &identity).unwrap();
    let host = HostId(name.into());
    test_support::editor::core::connect_client(
        &mut core,
        &HostConfig {
            id: host.clone(),
            name: "Forge".into(),
            address: "127.0.0.1:1".into(),
            fingerprint: print,
            kind: HostKind::Local,
        },
        client,
    );
    (directory, core, host)
}

#[test]
fn scrolling_over_the_project_actions_moves_the_list_without_opening_a_project() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind, ScrollDelta};
    use editor_aqua::composer::controller::ComposerTarget;
    use editor_aqua::composer::picker::Menu;
    use editor_aqua::composer::view::{
        ComposerAction, ComposerOwner, Dispatch, PROJECT_SCROLL, project_menu,
    };
    use editor_aqua::shell::wheel::PickerPan;
    use std::{cell::RefCell, rc::Rc};
    use test_support::editor::ui::{mounted, node_with_key};

    let (_directory, mut core, host) = picker_host("project-pan");
    let data = core.host_mut(&host).unwrap();
    for seq in 1..=12 {
        let id = artisan_api::ProjectId(format!("project-{seq}"));
        data.projects.insert(
            id.clone(),
            artisan_api::Project {
                id,
                name: format!("Project {seq}"),
                path: format!("/projects/{seq}"),
                seq,
                created_at: 0,
                removed: false,
            },
        );
    }
    let (_spool, mut sessions) = crate::composer::draft_sessions();
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let dispatch: Dispatch = Rc::new(move |action| sink.borrow_mut().push(action));
    let owner = ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: host.clone(),
            project: None,
        },
        Rc::clone(&dispatch),
    );
    crate::composer::recovered(owner.controller.borrow().session.as_ref().unwrap());
    let data = core.host(&host).unwrap();
    owner
        .controller
        .borrow_mut()
        .open_picker(Menu::Project, data);
    let menu = project_menu(
        &editor_aqua::ui::theme::ArtisanTheme::resolved(),
        data,
        &owner.controller.borrow().picker,
        None,
        aqua_core::Size::new(390.0, 360.0),
        Point::ZERO,
        &dispatch,
    );
    let mut app = mounted(390.0, 360.0, menu);
    app.build_frame().unwrap();
    let button = node_with_key(&app, "composer-project-New project");
    let at = app.tree().visual_rect(button).unwrap().center();
    let scroll = node_with_key(&app, PROJECT_SCROLL);
    let mut pan = PickerPan::default();
    let mut send = |input| {
        app.handle_input(&input);
        pan.offer(&mut app, &input);
        app.build_frame().unwrap();
        app.tree().scroll_offset(scroll).unwrap().y
    };
    let wheel = send(InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at,
        delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
    });
    assert!(
        wheel > 0.0,
        "a wheel notch above the button must reach the projects"
    );
    let touch = |dy, buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 5,
        position: Point::new(at.x, at.y - dy),
        kind: PointerKind::Touch,
        buttons,
    };
    send(InputEvent::PointerDown(
        touch(0.0, 1),
        PointerButton::Primary,
    ));
    let slid = send(InputEvent::PointerMove(touch(12.0, 1)));
    send(InputEvent::PointerUp(
        touch(12.0, 0),
        PointerButton::Primary,
    ));
    assert!(slid > wheel && actions.borrow().is_empty());
    send(InputEvent::PointerDown(
        touch(0.0, 1),
        PointerButton::Primary,
    ));
    send(InputEvent::PointerUp(touch(0.0, 0), PointerButton::Primary));
    assert_eq!(*actions.borrow(), [ComposerAction::NewProject]);
}

fn picker_status(
    engine: EngineId,
    install: artisan_api::InstallState,
    sign_in: artisan_api::SignInState,
) -> artisan_api::EngineStatus {
    artisan_api::EngineStatus {
        discovery: artisan_api::DiscoveryState::Unknown,
        engine,
        install,
        sign_in,
        models: Vec::new().into(),
        default_model: None,
        commands: Vec::new().into(),
        usage: None,
        integrity: None,
        versions: Vec::new().into(),
        partial_models: false,
        partial_commands: false,
        accounts: Vec::new(),
        primary_pooling: artisan_api::Pooling::Included,
    }
}

#[test]
fn the_model_picker_distinguishes_setup_from_installation_in_progress() {
    use artisan_api::{InstallState, SignInState};
    use editor_aqua::composer::controller::ComposerTarget;
    use editor_aqua::composer::picker::Menu;
    use editor_aqua::composer::view::ComposerOwner;
    use editor_aqua::ui::theme::ArtisanTheme;

    let (_directory, mut core, host) = picker_host("picker-gates");
    let installed = || InstallState::Installed {
        version: "1.0.0".into(),
        update: None,
    };
    let data = core.host_mut(&host).unwrap();
    data.settings.replace(
        serde_json::Map::from_iter([(
            EngineId::Antigravity.enabled_setting().to_owned(),
            serde_json::json!(false),
        )]),
        1,
    );
    let engines = &mut data.engines;
    for engine in [
        picker_status(
            EngineId::Antigravity,
            InstallState::Absent,
            SignInState::Unknown,
        ),
        picker_status(
            EngineId::Claude,
            InstallState::Absent,
            SignInState::SignedOut,
        ),
        picker_status(EngineId::Codex, installed(), SignInState::SignedOut),
        picker_status(
            EngineId::OpenCode,
            InstallState::Verifying {
                version: "2.0.0".into(),
            },
            SignInState::Unknown,
        ),
    ] {
        engines.insert(engine.engine, engine);
    }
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
    crate::composer::recovered(owner.controller.borrow().session.as_ref().unwrap());
    owner
        .controller
        .borrow_mut()
        .open_picker(Menu::Model, core.host(&host).unwrap());
    let menu = owner
        .model_menu(
            &ArtisanTheme::resolved(),
            core.host(&host).unwrap(),
            aqua_core::Size::new(900.0, 700.0),
            0.0,
            &aqua::images::ImageAssets::default(),
            std::time::Instant::now(),
        )
        .unwrap();
    let app = test_support::editor::ui::mounted(900.0, 700.0, menu);
    let texts = test_support::editor::ui::painted_texts(&app);
    assert!(!texts.iter().any(|text| text.contains("Antigravity")));
    assert!(
        !app.tree()
            .emit_semantics()
            .iter()
            .any(|node| node.label.contains("Antigravity"))
    );
    for wanted in [
        "Install this engine to see its models.",
        "Open settings",
        "Sign in to see your models.",
        "Installing OpenCode 2.0.0",
    ] {
        assert!(
            texts.iter().any(|text| text == wanted),
            "the picker shows {wanted:?} among {texts:?}"
        );
    }
}

fn largest_text() -> editor_aqua::ui::theme::ArtisanTheme {
    use editor_aqua::ui::preferences::{Preferences, StreamingMode, SystemAccess};
    use editor_aqua::ui::theme::{FontSet, ThemeMode};
    Preferences {
        theme: ThemeMode::Dark,
        fonts: FontSet::Spline,
        reduced_motion: None,
        high_contrast: false,
        zoom: editor_aqua::ui::preferences::Zoom::ACTUAL,
        streaming: StreamingMode::Smooth,
        artwork: editor_core::DisplayedArtwork::None,
        lower_frame_rate: false,
        vsync: true,
        form: editor_aqua::ui::form::Form::Desktop,
        system: SystemAccess {
            text_scale: 2.25,
            ..SystemAccess::default()
        },
    }
    .theme()
}

fn every_setting_engine() -> artisan_api::EngineStatus {
    use artisan_api::{DiscoveryState, EngineStatus, InstallState, SignInState};
    let model = Model {
        id: "every-setting".into(),
        name: "Every setting".into(),
        efforts: vec!["medium".into(), "ultra".into()],
        variants: ["none", "thinking"]
            .map(|id| artisan_api::Variant {
                id: id.into(),
                label: id.into(),
            })
            .into(),
        speeds: vec![
            artisan_api::Speed {
                id: "standard".into(),
                label: "Normal".into(),
                description: None,
                default: true,
            },
            artisan_api::Speed {
                id: "fast".into(),
                label: "Fast".into(),
                description: None,
                default: false,
            },
        ],
        context_window: Some(1_000_000),
        ..Model::default()
    };
    EngineStatus {
        discovery: DiscoveryState::Unknown,
        engine: EngineId::Claude,
        install: InstallState::Installed {
            version: "1.0.0".into(),
            update: None,
        },
        sign_in: SignInState::SignedIn {
            account: None,
            plan: None,
        },
        models: vec![model].into(),
        default_model: None,
        commands: Vec::new().into(),
        usage: None,
        integrity: None,
        versions: Vec::new().into(),
        partial_models: false,
        partial_commands: false,
        accounts: Vec::new(),
        primary_pooling: artisan_api::Pooling::Included,
    }
}

#[test]
fn the_model_menus_setting_tracks_stay_apart_at_the_largest_text_size() {
    use editor_aqua::composer::controller::ComposerTarget;
    use editor_aqua::composer::model_hover::ModelTarget;
    use editor_aqua::composer::picker::Menu;
    use editor_aqua::composer::view::{ComposerAction, ComposerOwner};

    let theme = largest_text();
    let (_directory, mut core, host) = picker_host("picker-largest-text");
    core.host_mut(&host)
        .unwrap()
        .engines
        .insert(EngineId::Claude, every_setting_engine());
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
    crate::composer::recovered(owner.controller.borrow().session.as_ref().unwrap());
    {
        let mut composer = owner.controller.borrow_mut();
        composer.config = Some(EngineConfig {
            model: Some("every-setting".into()),
            ..EngineConfig::new(EngineId::Claude)
        });
        composer.open_picker(Menu::Model, core.host(&host).unwrap());
    }
    owner.dispatch_with_change(
        &mut core,
        ComposerAction::ShowModelOptions(ModelTarget {
            engine: EngineId::Claude,
            id: "every-setting".into(),
        }),
        None,
    );
    let (_, options) = owner
        .model_options(
            &theme,
            core.host(&host).unwrap(),
            aqua_core::Size::new(1400.0, 1400.0),
        )
        .unwrap();
    let app = test_support::editor::ui::mounted(1400.0, 1400.0, options);
    let tree = app.tree();
    let rows: Vec<_> = [
        "Thinking",
        "Context",
        "Speed",
        "Permission",
        "Activation",
        "Special",
        "Variant",
        "Compaction",
    ]
    .into_iter()
    .filter_map(|axis| {
        let key = format!("composer-tuning-{axis}");
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key.as_str()));
        tree.find_by_key(hash).and_then(|node| tree.rect(node))
    })
    .collect();
    assert!(
        rows.len() >= 4,
        "the model offers several settings: {rows:?}"
    );
    for pair in rows.windows(2) {
        assert!(
            pair[0].y + pair[0].h <= pair[1].y + 0.5,
            "setting tracks don't overlap: {pair:?}"
        );
    }
}
