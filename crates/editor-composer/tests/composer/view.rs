use super::model_menu::model_gate_row;
use super::questionnaire::QUESTIONNAIRE_MAX_HEIGHT;
use super::{ComposerAction, ComposerFailure, draft_error, questionnaire};
use crate::composer::picker::gate;
use crate::composer::questionnaire::{ComposerQuestionnaire, QuestionnairePanel};
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::{Container, Element};
use artisan_api::{Collection, ItemId, Question, QuestionAnswer, QuestionOption};
use editor_ui::theme::ArtisanTheme;
use std::{cell::RefCell, rc::Rc};

struct Mounted {
    app: aqua::UiApp,
    actions: Rc<RefCell<Vec<ComposerAction>>>,
}

impl Mounted {
    fn new(build: impl FnOnce(super::Dispatch) -> Element) -> Self {
        let actions = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&actions);
        let element = build(Rc::new(move |action| sink.borrow_mut().push(action)));
        let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.set_viewport(420.0, 600.0, 1.0);
        app.mount(|_| {
            Container::column()
                .width(420.0)
                .height(600.0)
                .child(element)
                .child(
                    Container::new()
                        .width(420.0)
                        .height(48.0)
                        .build()
                        .with_key("prompt"),
                )
                .build()
        })
        .unwrap();
        app.build_frame().unwrap();
        Self { app, actions }
    }

    fn said(&self) -> Vec<String> {
        self.app
            .tree()
            .traverse()
            .into_iter()
            .filter_map(|node| match &self.app.tree().get(node)?.kind {
                aqua_ui::tree::NodeKind::Text(text) => Some(text.text().to_owned()),
                aqua_ui::tree::NodeKind::Box(_)
                | aqua_ui::tree::NodeKind::Media(_)
                | aqua_ui::tree::NodeKind::Scroll(_)
                | aqua_ui::tree::NodeKind::Canvas(_)
                | aqua_ui::tree::NodeKind::Viewport3D(_) => None,
            })
            .collect()
    }

    fn press(&mut self, key: &str) -> Vec<ComposerAction> {
        assert!(self.app.focus_key(key), "{key} is a focusable control");
        let enter = KeyEvent {
            key: Key::Named(NamedKey::Enter),
            modifiers: Modifiers::default(),
            repeat: false,
        };
        self.app.handle_input(&InputEvent::KeyDown(enter));
        self.app.handle_input(&InputEvent::KeyUp(enter));
        std::mem::take(&mut *self.actions.borrow_mut())
    }
}

fn question(id: &str, options: usize) -> Question {
    Question {
        id: id.into(),
        header: Some(format!("Header {id}")),
        text: format!("Question {id}?").into(),
        multi_select: false,
        options: Collection::Inline(
            (0..options)
                .map(|index| QuestionOption {
                    id: format!("{id}-{index}"),
                    label: format!("Option {index}"),
                    description: None,
                })
                .collect(),
        ),
    }
}

fn panel(questionnaires: Vec<Vec<Question>>) -> QuestionnairePanel {
    let mut panel = QuestionnairePanel::default();
    panel.set_questionnaires(
        questionnaires
            .into_iter()
            .enumerate()
            .map(|(index, questions)| ComposerQuestionnaire {
                item: ItemId(format!("item-{index}")),
                questions: Collection::Inline(questions),
            })
            .collect(),
        &mut String::new(),
    );
    panel
}

#[test]
fn a_question_that_failed_to_load_can_still_be_dismissed_or_switched() {
    let panel = panel(vec![vec![question("a", 2)], vec![question("b", 2)]]);
    let mut mounted = Mounted::new(|dispatch| {
        questionnaire(
            &ArtisanTheme::resolved(),
            &panel,
            None,
            None,
            Some(&editor_core::Problem::new("Couldn't load the question.")),
            None,
            &dispatch,
        )
        .unwrap()
    });
    let said = mounted.said();
    assert!(
        said.iter()
            .any(|text| text == "Couldn't load the question.")
    );
    assert!(said.iter().any(|text| text == "Try again"));
    assert!(said.iter().any(|text| text == "Question b?"));
    assert_eq!(
        mounted.press("composer-question-dismiss"),
        [ComposerAction::DismissQuestionnaire]
    );
    assert_eq!(
        mounted.press("composer-questionnaire-0"),
        [ComposerAction::ActivateQuestionnaire(ItemId(
            "item-1".into()
        ))]
    );
}

#[test]
fn back_returns_to_the_previous_question_with_its_choice_restored() {
    let first = question("a", 2);
    let second = question("b", 2);
    let mut panel = panel(vec![vec![first.clone(), second.clone()]]);
    let mut text = String::new();
    let answer = QuestionAnswer::Choices {
        ids: Collection::Inline(vec!["a-1".into()]),
    };
    assert!(panel.answer(answer, true, &mut text).is_none());
    let mut mounted = Mounted::new(|dispatch| {
        questionnaire(
            &ArtisanTheme::resolved(),
            &panel,
            Some(&second),
            None,
            None,
            None,
            &dispatch,
        )
        .unwrap()
    });
    assert!(mounted.said().iter().any(|text| text == "Question b?"));
    assert_eq!(
        mounted.press("composer-question-back"),
        [ComposerAction::QuestionBack]
    );
    assert!(panel.back(&mut text));
    assert_eq!(
        (panel.step, panel.ticked.as_slice()),
        (0, ["a-1".to_owned()].as_slice())
    );
    let mut first_shown = Mounted::new(|dispatch| {
        questionnaire(
            &ArtisanTheme::resolved(),
            &panel,
            Some(&first),
            None,
            None,
            None,
            &dispatch,
        )
        .unwrap()
    });
    let said = first_shown.said();
    assert!(said.iter().any(|text| text == "Question a?"));
    assert!(!first_shown.app.focus_key("composer-question-back"));
}

#[test]
fn a_long_questionnaire_scrolls_and_leaves_the_prompt_on_screen() {
    let long = question("a", 40);
    let panel = panel(vec![vec![long.clone()]]);
    let mounted = Mounted::new(|dispatch| {
        questionnaire(
            &ArtisanTheme::resolved(),
            &panel,
            Some(&long),
            None,
            None,
            None,
            &dispatch,
        )
        .unwrap()
    });
    let tree = mounted.app.tree();
    let prompt = tree
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
            "prompt",
        )))
        .unwrap();
    let prompt = tree.rect(prompt).unwrap();
    assert!(
        prompt.y + prompt.h <= 600.0,
        "the prompt stays inside the window under a long questionnaire"
    );
    let card = tree
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
            "composer-questionnaire",
        )))
        .unwrap();
    assert!(tree.rect(card).unwrap().h <= QUESTIONNAIRE_MAX_HEIGHT);
}

#[test]
fn a_composer_notice_explains_itself_and_can_be_dismissed() {
    let mut mounted = Mounted::new(|dispatch| {
        draft_error(
            &ArtisanTheme::resolved(),
            ComposerFailure::Notice {
                message: &editor_core::Problem::new("A message can contain at most 8 images."),
            },
            &dispatch,
        )
    });
    assert!(
        mounted
            .said()
            .iter()
            .any(|text| text == "A message can contain at most 8 images.")
    );
    assert_eq!(
        mounted.press("notice-dismiss"),
        [ComposerAction::DismissNotice]
    );
}

fn engine(sign_in: &str, discovery: &str) -> artisan_api::EngineStatus {
    serde_json::from_value(serde_json::json!({
        "engine": "codex",
        "install": {"state": "installed", "version": "1.0.0", "update": null},
        "sign_in": serde_json::from_str::<serde_json::Value>(sign_in).unwrap(),
        "discovery": serde_json::from_str::<serde_json::Value>(discovery).unwrap(),
        "models": [],
        "default_model": null,
        "usage": null,
    }))
    .unwrap()
}

#[test]
fn an_engine_without_models_offers_its_settings_and_a_signed_out_one_asks_to_sign_in() {
    let theme = ArtisanTheme::resolved();
    let empty = engine(
        r#"{"state":"signed_in","account":null}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    let mut mounted = Mounted::new(|dispatch| {
        model_gate_row(
            &theme,
            empty.engine,
            gate(&empty).unwrap(),
            false,
            &dispatch,
        )
    });
    assert!(mounted.said().iter().any(|text| text == "Open settings"));
    assert_eq!(
        mounted.press("composer-engine-gate-codex"),
        [ComposerAction::OpenEngineSettings(
            artisan_api::EngineId::Codex
        )]
    );
    let signed_out = engine(
        r#"{"state":"signed_out"}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    let failed = engine(
        r#"{"state":"failed","message":"private provider details"}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    let prompt = super::model_menu::engine_reason(&signed_out).unwrap();
    let failure = super::model_menu::engine_reason(&failed).unwrap();
    assert_ne!(prompt, failure);
    assert!(!failure.contains("private provider details"));
    for (status, message) in [(signed_out, prompt), (failed, failure)] {
        let mut mounted = Mounted::new(|dispatch| {
            model_gate_row(
                &theme,
                status.engine,
                gate(&status).unwrap(),
                false,
                &dispatch,
            )
        });
        assert!(mounted.said().contains(&message));
        assert_eq!(
            mounted.press("composer-engine-gate-codex"),
            [ComposerAction::OpenEngineSettings(status.engine)]
        );
    }
}

#[test]
fn failed_discovery_explains_recovery_without_exposing_provider_output() {
    let theme = ArtisanTheme::resolved();
    for discovery in [
        r#"{"state":"unavailable","error":"codex exited with status 1"}"#,
        r#"{"state":"stale","last_success_at":0,"error":"codex exited with status 1"}"#,
    ] {
        let failed = engine(r#"{"state":"signed_in","account":null}"#, discovery);
        let mut mounted = Mounted::new(|dispatch| {
            model_gate_row(
                &theme,
                failed.engine,
                gate(&failed).unwrap(),
                false,
                &dispatch,
            )
        });
        let said = mounted.said();
        let message = super::model_menu::engine_reason(&failed).unwrap();
        assert!(said.contains(&message), "{discovery}: {said:?}");
        assert!(!message.contains("exited with status"));
        assert_eq!(
            gate(&failed),
            Some(crate::composer::picker::Gate::DiscoveryRetrying),
            "{discovery}"
        );
        assert_eq!(
            mounted.press("composer-engine-gate-codex"),
            [ComposerAction::OpenEngineSettings(
                artisan_api::EngineId::Codex
            )],
            "{discovery}"
        );
    }
}

#[test]
fn a_gated_engine_explains_itself_on_keyboard_focus_and_to_assistive_tech() {
    use super::model_menu::{engine_reason, engine_tab};
    let signed_out = engine(
        r#"{"state":"signed_out"}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    let reason = engine_reason(&signed_out).expect("a signed-out engine is gated");
    let shown = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&shown);
    let mut mounted = Mounted::new(|dispatch| {
        engine_tab(
            &ArtisanTheme::resolved(),
            signed_out.engine,
            36.0,
            None,
            Some(reason.clone()),
            Rc::new(move |visible| sink.borrow_mut().push(visible)),
            &dispatch,
        )
    });
    let tab = mounted
        .app
        .tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.label == "ChatGPT")
        .expect("the engine tab is named");
    assert_eq!(tab.description.as_deref(), Some(reason.as_str()));
    let key = KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    mounted.app.handle_input(&InputEvent::KeyDown(key));
    mounted.app.handle_input(&InputEvent::KeyUp(key));
    assert_eq!(mounted.app.tree().focused(), Some(tab.node));
    assert_eq!(shown.borrow().as_slice(), &[true]);
}

fn largest_text() -> ArtisanTheme {
    editor_ui::preferences::Preferences {
        theme: editor_ui::theme::ThemeMode::Dark,
        fonts: editor_ui::theme::FontSet::Spline,
        reduced_motion: None,
        high_contrast: false,
        zoom: editor_ui::preferences::Zoom::ACTUAL,
        streaming: editor_ui::preferences::StreamingMode::Smooth,
        artwork: editor_core::DisplayedArtwork::None,
        lower_frame_rate: false,
        vsync: true,
        form: editor_ui::form::Form::Desktop,
        system: editor_ui::preferences::SystemAccess {
            text_scale: 2.25,
            ..editor_ui::preferences::SystemAccess::default()
        },
    }
    .theme()
}

#[test]
fn a_gated_engine_row_holds_its_reason_and_action_at_the_largest_text_size() {
    let theme = largest_text();
    let signed_out = engine(
        r#"{"state":"signed_out"}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    let mounted = Mounted::new(|dispatch| {
        Container::column()
            .width(340.0)
            .child(
                model_gate_row(
                    &theme,
                    signed_out.engine,
                    gate(&signed_out).unwrap(),
                    false,
                    &dispatch,
                )
                .with_key("gate"),
            )
            .build()
    });
    let tree = mounted.app.tree();
    let rect = |key: &str| {
        tree.sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))
            .and_then(|node| tree.rect(node))
            .unwrap_or_else(|| panic!("{key} is laid out"))
    };
    let row = rect("gate");
    let action = rect("composer-engine-gate-codex");
    assert!(
        action.y + action.h <= row.y + row.h + 0.5,
        "the sign-in link stays inside its row at 225%: {action:?} in {row:?}"
    );
}

struct ProjectsHost {
    directory: tempfile::TempDir,
    core: editor_core::Core,
    id: editor_core::HostId,
    _forge: test_support::net::SilentListener,
}

fn connect_host(
    core: &mut editor_core::Core,
    id: &str,
    name: &str,
) -> (editor_core::HostId, test_support::net::SilentListener) {
    use artisan_api::tls::{Identity, fingerprint};
    use editor_core::{ForgeClient, HostConfig, HostId, HostKind};

    let forge = test_support::net::SilentListener::bind();
    let identity = Identity::generate(id).unwrap();
    let config = HostConfig {
        id: HostId(id.into()),
        name: name.into(),
        address: forge.address().to_string(),
        fingerprint: fingerprint(identity.certificate_der().unwrap().as_ref()),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &config.fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(core, &config, client);
    (config.id, forge)
}

impl ProjectsHost {
    fn mount_project_menu(&self) -> Mounted {
        use crate::composer::picker::{Menu, PickerState};
        let host = self.host();
        let mut picker = PickerState::default();
        picker.menu = Some(Menu::Project);
        picker.refresh(host, None);
        Mounted::new(|dispatch| {
            super::project_menu(
                &ArtisanTheme::resolved(),
                host,
                &picker,
                None,
                aqua_core::Size::new(420.0, 600.0),
                aqua_core::Point::ZERO,
                &dispatch,
            )
        })
    }

    fn with_projects(count: i64) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut core = test_support::editor::core::test_core(directory.path());
        let (id, forge) = connect_host(&mut core, "projects", "Forge");
        let host = core.host_mut(&id).unwrap();
        for index in 0..count {
            let id = artisan_api::ProjectId(format!("project-{index}"));
            host.projects.insert(
                id.clone(),
                artisan_api::Project {
                    id,
                    path: format!("/projects/{index}"),
                    name: format!("project {index}"),
                    seq: u64::try_from(index).unwrap(),
                    created_at: 1_000 - index,
                    removed: false,
                    web_url: None,
                },
            );
        }
        Self {
            directory,
            core,
            id,
            _forge: forge,
        }
    }

    fn host(&self) -> &editor_core::HostData {
        self.core.host(&self.id).unwrap()
    }
}

#[test]
fn a_long_project_list_scrolls_to_the_projects_below_the_fold() {
    let projects = ProjectsHost::with_projects(14);
    let mut mounted = projects.mount_project_menu();
    let scroller = mounted
        .app
        .tree()
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
            super::PROJECT_SCROLL,
        )))
        .unwrap();
    let bounds = mounted.app.tree().rect(scroller).unwrap();
    mounted.app.handle_input(&InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: aqua_core::Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
        delta: aqua_core::ScrollDelta::Pixels { x: 0.0, y: 2_000.0 },
    });
    mounted.app.build_frame().unwrap();
    let last = mounted
        .app
        .tree()
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
            "composer-project-project-13",
        )))
        .unwrap();
    let last = mounted.app.tree().visual_rect(last).unwrap();
    assert!(
        last.y >= bounds.y - 0.5 && last.y + last.h <= bounds.y + bounds.h + 0.5,
        "scrolling to the end shows the oldest project inside the list, it sits at {last:?} in a list at {bounds:?}"
    );
}

fn speed_tiers() -> Vec<artisan_api::Speed> {
    ["ultrafast", "standard", "priority"]
        .map(|id| artisan_api::Speed {
            id: id.into(),
            label: id.into(),
            description: None,
            default: id == "standard",
        })
        .into()
}

#[test]
fn choosing_superfast_round_trips_the_codex_tier_and_selector_label() {
    use crate::composer::picker::{Axis, PickerState};
    use artisan_api::{EngineConfig, EngineId, Model};

    let model = Model {
        id: "gpt-6.2-sol".into(),
        speeds: speed_tiers(),
        ..Model::default()
    };
    let mut picker = PickerState::default();
    let config = EngineConfig {
        model: Some(model.id.clone()),
        ..EngineConfig::new(EngineId::Codex)
    };
    let options = picker.axis_options(Axis::Speed, &config, Some(&model));
    assert!(options[0].selected);
    let mut fixture = ProjectsHost::with_projects(0);
    let host = fixture.core.host_mut(&fixture.id).unwrap();
    let mut status = engine(
        r#"{"state":"signed_in","account":null}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    status.models = vec![model.clone()].into();
    host.engines.insert(status.engine, status);
    picker.menu = Some(crate::composer::picker::Menu::Model);
    picker.refresh(host, Some(&config));
    let labels = |menu: &Mounted| {
        let tree = menu.app.tree();
        tree.traverse()
            .into_iter()
            .filter_map(|node| {
                let aqua_ui::tree::NodeKind::Text(text) = &tree.get(node)?.kind else {
                    return None;
                };
                Some((text.text().to_owned(), text.text_style.hsl_color))
            })
            .collect::<Vec<_>>()
    };
    let mut mounted = mount_choices(host, &picker, &config, Axis::Speed);
    let before = labels(&mounted);
    let actions = mounted.press("composer-tuning-Speed-2");
    assert!(actions.iter().any(|action| matches!(
        action,
        ComposerAction::ChooseAxis {
            axis: Axis::Speed,
            index: 2,
            ..
        }
    )));
    let selected = &options[2].apply;
    assert_eq!(selected.speed.as_deref(), Some("ultrafast"));
    let reopened = picker.axis_options(Axis::Speed, selected, Some(&model));
    assert!(reopened[2].selected);
    assert!(!reopened[0].selected);
    let after = mount_choices(host, &picker, selected, Axis::Speed);
    assert_eq!(
        before,
        labels(&after),
        "moving the check must not dim a choice"
    );
}

#[test]
fn model_trigger_shows_context_and_default_or_fixed_effort() {
    let model = artisan_api::Model {
        id: "gpt-oss-120b-medium".into(),
        name: "GPT-OSS 120B".into(),
        efforts: vec!["medium".into()],
        default_effort: Some("medium".into()),
        context_window: Some(131_072),
        context_windows: vec![artisan_api::ContextWindow {
            tokens: 131_072,
            override_tokens: None,
        }],
        ..artisan_api::Model::default()
    };
    let config = artisan_api::EngineConfig {
        model: Some(model.id.clone()),
        ..artisan_api::EngineConfig::new(artisan_api::EngineId::Antigravity)
    };
    assert_eq!(
        super::model_details(&config, Some(&model), &[]),
        ["128K", "Medium"]
    );
}

#[test]
fn the_closed_picker_keeps_scoped_labels_and_effective_defaults_when_a_model_is_selected() {
    use crate::composer::picker::{Axis, PickerState};
    use artisan_api::{CustomizationScope, EngineConfig, EngineId, Model, ModelCustomization};

    let model = Model {
        id: "review".into(),
        efforts: vec!["medium".into(), "high".into()],
        default_effort: Some("high".into()),
        context_window: Some(262_144),
        speeds: speed_tiers(),
        ..Model::default()
    };
    let config = EngineConfig {
        model: Some(model.id.clone()),
        speed: Some("ultrafast".into()),
        ..EngineConfig::new(EngineId::Codex)
    };
    let scoped = |axis: Axis, id: &str, label: &str| ModelCustomization {
        name: label.into(),
        scope: CustomizationScope {
            harness: Some(config.engine),
            model: Some(model.id.clone()),
        },
        axis,
        native_id: id.into(),
        label: Some(label.into()),
        semantic: None,
        hidden: None,
    };
    let mut picker = PickerState::default();
    picker.customizations = vec![
        scoped(Axis::Context, "262144", "Full"),
        scoped(Axis::Thinking, "high", "Detailed"),
        scoped(Axis::Speed, "ultrafast", "Sprint"),
        ModelCustomization {
            scope: CustomizationScope::default(),
            ..scoped(Axis::Thinking, "high", "Thorough")
        },
    ];
    let details = |selected| super::model_details(selected, Some(&model), &picker.customizations);
    let selected = |axis| {
        picker
            .axis_options(axis, &config, Some(&model))
            .into_iter()
            .find(|choice| choice.selected)
            .unwrap()
    };
    let options = [Axis::Context, Axis::Thinking, Axis::Speed].map(selected);
    assert_eq!(options[1].apply.effort.as_deref(), Some("high"));
    assert_eq!(options[2].apply.speed.as_deref(), Some("ultrafast"));
    assert_eq!(
        details(&config),
        options.each_ref().map(|option| option.label.as_str())
    );
    assert_eq!(details(&options[1].apply), ["Full", "Detailed", "Sprint"]);
    let other = Model {
        id: "draft".into(),
        ..model.clone()
    };
    let draft = EngineConfig {
        model: Some(other.id.clone()),
        ..config
    };
    assert_eq!(
        super::model_details(&draft, Some(&other), &picker.customizations),
        ["256K", "Thorough", "Superfast"]
    );
}

#[test]
fn regrouping_a_default_variant_keeps_its_binding_and_does_not_change_the_fallback() {
    use crate::composer::picker::{Axis, PickerState};
    use artisan_api::{
        ChoiceSemantic, CustomizationScope, EngineConfig, EngineId, Model, ModelCustomization,
        ThinkingLevel, Variant,
    };

    let model = Model {
        id: "solver".into(),
        variants: vec![Variant {
            id: "analysis".into(),
            label: "Analyze".into(),
        }],
        default_variant: Some("analysis".into()),
        ..Model::default()
    };
    let config = EngineConfig {
        model: Some(model.id.clone()),
        ..EngineConfig::new(EngineId::OpenCode)
    };
    let mut picker = PickerState::default();
    picker.customizations.push(ModelCustomization {
        name: "Solve".into(),
        scope: CustomizationScope::default(),
        axis: Axis::Variant,
        native_id: "analysis".into(),
        label: None,
        semantic: Some(ChoiceSemantic::Intensity(ThinkingLevel::High)),
        hidden: None,
    });
    let selected = picker
        .axis_options(Axis::Thinking, &config, Some(&model))
        .into_iter()
        .find(|choice| choice.selected)
        .unwrap();
    assert_eq!(selected.apply.variant.as_deref(), Some("analysis"));
    assert_eq!(
        super::model_details(&config, Some(&model), &picker.customizations),
        [selected.label]
    );
    assert_eq!(
        super::model_details(&selected.apply, Some(&model), &[]),
        ["Analyze"]
    );
}

#[test]
fn the_only_custom_compaction_window_can_be_reset_without_resetting_context_or_effort() {
    use super::model_options::tunings;
    use crate::composer::picker::{Axis, PickerState};
    use artisan_api::{
        ContextWindow, CustomizationScope, EngineConfig, EngineId, Model, ModelCustomization,
    };

    let model = Model {
        id: "review".into(),
        context_window: Some(1_000_000),
        context_windows: vec![
            ContextWindow {
                tokens: 1_000_000,
                override_tokens: None,
            },
            ContextWindow {
                tokens: 500_000,
                override_tokens: Some(500_000),
            },
        ],
        efforts: vec!["high".into(), "medium".into()],
        ..Model::default()
    };
    let mut config = EngineConfig {
        model: Some(model.id.clone()),
        effort: Some("high".into()),
        ..EngineConfig::new(EngineId::Claude)
    };
    config
        .options
        .insert("context_window".into(), 500_000.into());
    let mut picker = PickerState::default();
    picker.customizations.push(ModelCustomization {
        name: "Review limit".into(),
        scope: CustomizationScope::default(),
        axis: Axis::Compaction,
        native_id: "120000".into(),
        label: Some("Early".into()),
        semantic: None,
        hidden: None,
    });
    let compaction = |config| {
        tunings(&picker, config, &model)
            .into_iter()
            .find(|row| row.axis == Axis::Compaction)
            .unwrap()
    };
    let pinned = compaction(&config)
        .options
        .into_iter()
        .find(|option| option.apply.compaction_window_override().is_some())
        .unwrap()
        .apply;
    assert_eq!(pinned.compaction_window_override(), Some(120_000));
    assert!(
        super::model_details(&pinned, Some(&model), &picker.customizations)
            .iter()
            .any(|label| label == "Early compact")
    );
    let reopened = compaction(&pinned);
    assert!(reopened.choosable());
    let restored = reopened
        .options
        .into_iter()
        .find(|option| !option.selected && option.apply.compaction_window_override().is_none())
        .unwrap()
        .apply;
    assert_eq!(restored, config);
    assert!(
        compaction(&restored)
            .options
            .iter()
            .any(|option| option.selected && option.apply.compaction_window_override().is_none())
    );
}

fn antigravity_with_two_models() -> artisan_api::EngineStatus {
    artisan_api::EngineStatus {
        discovery: artisan_api::DiscoveryState::Fresh { observed_at: 0 },
        engine: artisan_api::EngineId::Antigravity,
        install: artisan_api::InstallState::Installed {
            version: "1.5.14".into(),
            update: None,
        },
        sign_in: artisan_api::SignInState::SignedIn {
            account: None,
            plan: None,
        },
        models: std::sync::Arc::from([
            artisan_api::Model {
                id: "gpt-oss-120b-medium".into(),
                name: "GPT-OSS 120B".into(),
                efforts: vec!["medium".into()],
                default_effort: Some("medium".into()),
                context_window: Some(131_072),
                context_windows: vec![artisan_api::ContextWindow {
                    tokens: 131_072,
                    override_tokens: None,
                }],
                ..artisan_api::Model::default()
            },
            artisan_api::Model {
                id: "gemini-4-argon".into(),
                name: "Gemini 4 Argon".into(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: None,
                context_window: Some(1_048_576),
                context_windows: vec![artisan_api::ContextWindow {
                    tokens: 1_048_576,
                    override_tokens: None,
                }],
                ..artisan_api::Model::default()
            },
        ]),
        default_model: Some("gpt-oss-120b-medium".into()),
        commands: std::sync::Arc::from([]),
        usage: None,
        integrity: None,
        versions: std::sync::Arc::from([]),
        partial_models: false,
        partial_commands: false,
        accounts: Vec::new(),
        primary_pooling: artisan_api::Pooling::Included,
    }
}

#[test]
fn model_picker_locks_single_option_axes_and_labels_unset_effort_as_default() {
    use crate::composer::picker::PickerState;
    use artisan_api::tls::{Identity, fingerprint};
    use editor_core::{ForgeClient, HostConfig, HostId, HostKind};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let forge = test_support::net::SilentListener::bind();
    let identity = Identity::generate("models").unwrap();
    let host_config = HostConfig {
        id: HostId("models".into()),
        name: "Forge".into(),
        address: forge.address().to_string(),
        fingerprint: fingerprint(identity.certificate_der().unwrap().as_ref()),
        kind: HostKind::Local,
    };
    let client =
        ForgeClient::new(&host_config.address, &host_config.fingerprint, &identity).unwrap();
    test_support::editor::core::connect_client(&mut core, &host_config, client);
    let host = core.host_mut(&host_config.id).unwrap();
    host.engines.insert(
        artisan_api::EngineId::Antigravity,
        antigravity_with_two_models(),
    );
    let host = core.host(&host_config.id).unwrap();
    let mut picker = PickerState::default();
    let argon = artisan_api::EngineConfig {
        model: Some("gemini-4-argon".into()),
        ..artisan_api::EngineConfig::new(artisan_api::EngineId::Antigravity)
    };
    picker.menu = Some(crate::composer::picker::Menu::Model);
    picker.refresh(host, Some(&argon));
    assert_tuning_controls_and_engine_lamp(host, &picker, &argon);
}

#[test]
fn models_scroll_to_the_card_edge_behind_the_engine_bar() {
    use crate::composer::picker::{Menu, PickerState};
    use aqua_core::{PointerButton, PointerEvent, PointerKind, ScrollDelta};
    use editor_ui::scroll_edge::keyed;

    let mut fixture = ProjectsHost::with_projects(0);
    let mut status = antigravity_with_two_models();
    status.models = (0..12)
        .map(|index| artisan_api::Model {
            id: format!("m{index}"),
            name: format!("Model {index}"),
            ..artisan_api::Model::default()
        })
        .collect();
    let current = artisan_api::EngineConfig {
        model: Some(status.models[0].id.clone()),
        ..artisan_api::EngineConfig::new(status.engine)
    };
    let host = fixture.core.host_mut(&fixture.id).unwrap();
    host.engines.insert(status.engine, status);
    let mut picker = PickerState::default();
    picker.menu = Some(Menu::Model);
    picker.refresh(host, Some(&current));
    let mut mounted = mount_model_picker(host, &picker, &current, 600.0);
    let app = &mut mounted.app;
    let rect =
        |app: &aqua::UiApp, key: &str| app.tree().visual_rect(keyed(app, key).unwrap()).unwrap();
    let menu = rect(app, "composer-model-menu");
    let tab = rect(app, "composer-engine-antigravity");
    let first = "composer-model-antigravity-m0";
    let row = rect(app, first);
    assert!(row.y >= tab.bottom());
    app.handle_input(&InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: row.center(),
        delta: ScrollDelta::Pixels {
            x: 0.0,
            y: row.center().y - tab.center().y,
        },
    });
    app.build_frame().unwrap();
    test_support::assert_near!(rect(app, editor_ui::scroll::MODEL_MENU).y, menu.y);
    test_support::assert_near!(rect(app, super::MODEL_EDGE_TOP).y, menu.y);
    assert_eq!(rect(app, "composer-engine-antigravity"), tab);
    assert!(rect(app, first).contains(tab.center()));

    let pointer = |buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: tab.center(),
        buttons,
    };
    app.handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
    app.handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
    assert!(matches!(
        mounted.actions.borrow().as_slice(),
        [ComposerAction::JumpEngine(
            artisan_api::EngineId::Antigravity
        )]
    ));
}

#[test]
fn model_options_show_the_last_one_without_scrolling_when_there_is_room() {
    use crate::composer::picker::{Menu, PickerState};

    let mut fixture = ProjectsHost::with_projects(0);
    let mut status = antigravity_with_two_models();
    let model = &mut std::sync::Arc::make_mut(&mut status.models)[1];
    let current = artisan_api::EngineConfig {
        model: Some(model.id.clone()),
        ..artisan_api::EngineConfig::new(status.engine)
    };
    model
        .efforts
        .extend(["xhigh", "max", "persistent"].map(String::from));
    let host = fixture.core.host_mut(&fixture.id).unwrap();
    host.engines.insert(status.engine, status);
    let mut picker = PickerState::default();
    picker.menu = Some(Menu::Model);
    picker.refresh(host, Some(&current));
    let mut mounted = mount_model_options(host, &picker, &current, 600.0);
    let tree = mounted.app.tree();
    let rect = |key: &str| {
        let node = tree
            .find_by_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))
            .unwrap();
        tree.rect(node).unwrap()
    };
    assert!(rect("composer-tuning-Variant").bottom() <= rect("composer-model-tuning").bottom());
    assert!(matches!(
        mounted.press("composer-tuning-Thinking").as_slice(),
        [ComposerAction::SelectPane(Some(
            crate::composer::picker::Axis::Thinking
        ))]
    ));

    let small = mount_model_options(host, &picker, &current, 60.0);
    let page = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(
        super::model_options::OPTIONS_PAGE,
    ));
    let small_tree = small.app.tree();
    let node = small_tree.find_by_key(page).unwrap();
    assert!(small_tree.scroll_limit(node).y > 0.0);
}

fn mount_model_options(
    host: &editor_core::HostData,
    picker: &crate::composer::picker::PickerState,
    config: &artisan_api::EngineConfig,
    height: f32,
) -> Mounted {
    let model = crate::composer::picker::configured_model(host, config).unwrap();
    let tunings = super::model_options::tunings(picker, config, model);
    Mounted::new(|dispatch| {
        super::model_options::model_options(
            &ArtisanTheme::resolved(),
            picker,
            config,
            model,
            &tunings,
            aqua_core::Size::new(600.0, height),
            &dispatch,
        )
        .unwrap()
    })
}

fn mount_choices(
    host: &editor_core::HostData,
    picker: &crate::composer::picker::PickerState,
    config: &artisan_api::EngineConfig,
    axis: crate::composer::picker::Axis,
) -> Mounted {
    let target = crate::composer::model_hover::ModelTarget {
        engine: config.engine,
        id: config.model.clone().unwrap(),
    };
    let model = crate::composer::picker::configured_model(host, config).unwrap();
    let tuning = super::model_options::tunings(picker, config, model)
        .into_iter()
        .find(|tuning| tuning.axis == axis)
        .unwrap();
    Mounted::new(|dispatch| {
        super::model_options::choices(
            &ArtisanTheme::resolved(),
            &target,
            &tuning,
            aqua_core::Size::new(600.0, 600.0),
            &dispatch,
        )
    })
}

fn mount_model_picker(
    host: &editor_core::HostData,
    picker: &crate::composer::picker::PickerState,
    current: &artisan_api::EngineConfig,
    height: f32,
) -> Mounted {
    mount_model_picker_in(host, picker, current, aqua_core::Size::new(600.0, height))
}

fn mount_model_picker_in(
    host: &editor_core::HostData,
    picker: &crate::composer::picker::PickerState,
    current: &artisan_api::EngineConfig,
    viewport: aqua_core::Size,
) -> Mounted {
    Mounted::new(|dispatch| {
        let theme = ArtisanTheme::resolved();
        super::model_menu::model_menu(
            &theme,
            host,
            picker,
            Some(current),
            viewport,
            &super::ModelMenuFrame {
                alternate: Vec::new(),
                scroll: 0.0,
                list_height: super::model_menu::list_height(&theme, viewport.h),
                spied: Some(artisan_api::EngineId::Antigravity),
                opened: None,
                passing: Rc::default(),
                reduced_motion: false,
            },
            (host.instance(), 0),
            &dispatch,
        )
    })
}

fn assert_tuning_controls_and_engine_lamp(
    host: &editor_core::HostData,
    picker: &crate::composer::picker::PickerState,
    current: &artisan_api::EngineConfig,
) {
    let mounted = mount_model_picker(host, picker, current, 600.0);
    let tree = mounted.app.tree();
    let find = |key: &str| {
        tree.find_by_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))
            .unwrap_or_else(|| panic!("expected node with key {key}"))
    };
    let engine = tree
        .visual_rect(find("composer-engine-antigravity"))
        .unwrap();
    let lamp = tree.visual_rect(find("lamp-antigravity-glow")).unwrap();
    assert!((lamp.center().x - engine.center().x).abs() < 1.0);
    let mounted = mount_model_options(host, picker, current, 600.0);
    let tree = mounted.app.tree();
    let find = |key: &str| {
        tree.find_by_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))
            .unwrap_or_else(|| panic!("expected node with key {key}"))
    };
    let context = tree.get(find("composer-tuning-Context")).unwrap();
    assert!(
        !context.focusable,
        "a setting with one choice shows it without offering a menu"
    );
    find("composer-tuning-Thinking");
}

fn card_with(attachments: Option<Element>) -> Element {
    card_typing(200.0, 24.0, None, attachments)
}

fn card_typing(
    width: f32,
    height: f32,
    attach: Option<Element>,
    attachments: Option<Element>,
) -> Element {
    super::composer_card(
        &ArtisanTheme::resolved(),
        false,
        super::CardParts {
            prompt: Container::new()
                .width(width)
                .height(height)
                .build()
                .with_key("typed-text")
                .focusable(true),
            edges: editor_ui::scroll_edge::InsetBands {
                scroll: super::PROMPT_SCROLL,
                top: super::PROMPT_EDGE_TOP,
                bottom: super::PROMPT_EDGE_BOTTOM,
                color: editor_ui::scroll_edge::inset_shadow_color(&ArtisanTheme::resolved()),
                edges: editor_ui::scroll_edge::ScrollEdges::default(),
            },
            prompt_alignment: aqua_ui::AlignSelf::END,
            attach,
            primary: super::surface::action_card(
                &ArtisanTheme::resolved(),
                Container::new()
                    .width(32.0)
                    .height(32.0)
                    .build()
                    .with_key("send"),
                0.0,
                Vec::new(),
            ),
            dictation: None,
            queue: None,
            questionnaires: None,
            attachments,
            mention_overlay: None,
            thread_error: None,
            draft_error: None,
        },
    )
}

#[test]
fn attaching_sits_at_the_left_edge_level_with_send_however_tall_the_message_is() {
    use editor_ui::scroll_edge::keyed;
    for (width, height) in [(120.0, 24.0), (900.0, 160.0)] {
        let attach = Container::new()
            .width(32.0)
            .height(32.0)
            .build()
            .with_key("attach");
        let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.set_viewport(390.0, 600.0, 1.0);
        app.mount(|_| card_typing(width, height, Some(attach), None))
            .unwrap();
        app.build_frame().unwrap();
        let rect = |key: &str| app.tree().visual_rect(keyed(&app, key).unwrap()).unwrap();
        let (card, attach, text, send) = (
            rect("composer"),
            rect("attach"),
            rect("typed-text"),
            rect("send"),
        );
        assert!(attach.x - card.x < 12.0, "{attach:?} in {card:?}");
        assert!(text.x >= attach.right(), "{text:?} beside {attach:?}");
        assert!(card.right() - send.right() < 12.0, "{send:?}");
        assert!(
            (attach.center().y - send.center().y).abs() < 1.0,
            "{attach:?} level with {send:?}"
        );
    }
}

#[test]
fn pasting_the_first_image_keeps_the_caret_in_the_prompt() {
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(420.0, 600.0, 1.0);
    app.mount(|_| card_with(None)).unwrap();
    app.build_frame().unwrap();
    assert!(app.focus_key("typed-text"));
    let typing = app.tree().focused();

    app.refresh(vec![card_with(Some(
        Container::new()
            .width(64.0)
            .height(64.0)
            .build()
            .with_key("composer-attachments"),
    ))])
    .unwrap();
    app.build_frame().unwrap();

    assert_eq!(
        app.tree().focused(),
        typing,
        "the attachment strip appearing must not remount the prompt the user is typing in"
    );
}

#[test]
fn restoring_curation_downgrades_draft_and_remembered_reasoning() {
    use crate::composer::picker::Axis;
    use artisan_api::{EngineConfig, EngineId, Model};
    let mut projects = ProjectsHost::with_projects(0);
    let host = projects.core.host_mut(&projects.id).unwrap();
    let mut status = antigravity_with_two_models();
    status.engine = EngineId::Codex;
    status.models = ["gpt-5-astra", "gpt-6-astra"]
        .map(|id| Model {
            id: id.into(),
            efforts: ["low", "high", "xhigh", "persistent", "ultra", "max"]
                .map(str::to_owned)
                .into(),
            ..Model::default()
        })
        .into();
    status.default_model = Some("gpt-6-astra".into());
    host.engines.insert(status.engine, status);
    let saved = EngineConfig {
        model: Some("gpt-5-astra".into()),
        effort: Some("max".into()),
        ..EngineConfig::new(EngineId::Codex)
    };
    let settings = |curated: bool| {
        serde_json::Map::from_iter([
            (artisan_api::CURATED_MODELS_KEY.into(), curated.into()),
            ("default_engine_config".into(), serde_json::json!(saved)),
            (
                artisan_api::MODEL_CONFIGS_KEY.into(),
                serde_json::json!({"codex/gpt-5-astra":saved}),
            ),
        ])
    };
    host.settings.replace(settings(false), 1);
    let owner = draft_owner(&projects);
    assert_eq!(owner.effective_config(projects.host()).unwrap(), saved);
    let options =
        super::axis_options(&owner.controller.borrow(), projects.host(), Axis::Thinking).unwrap();
    let ultra = options
        .into_iter()
        .find(|option| option.apply.effort.as_deref() == Some("ultra"))
        .unwrap();
    owner.controller.borrow_mut().config = Some(ultra.apply);
    projects
        .core
        .host_mut(&projects.id)
        .unwrap()
        .settings
        .replace(settings(true), 2);
    owner.controller.borrow_mut().sync(&projects.core);
    for draft in [&owner, &draft_owner(&projects)] {
        let config = draft.effective_config(projects.host()).unwrap();
        assert_eq!(config.model.as_deref(), Some("gpt-6-astra"));
        assert_eq!(config.effort.as_deref(), Some("xhigh"));
        assert_eq!(config.options["thinking_level"], "extra_high");
        let options =
            super::axis_options(&draft.controller.borrow(), projects.host(), Axis::Thinking)
                .unwrap();
        assert_eq!(
            options
                .iter()
                .map(|option| (option.apply.effort.as_deref().unwrap(), option.selected))
                .collect::<Vec<_>>(),
            [
                ("low", false),
                ("high", false),
                ("xhigh", true),
                ("persistent", false)
            ]
        );
    }
}

fn draft_owner(projects: &ProjectsHost) -> super::ComposerOwner {
    use crate::composer::{controller::ComposerTarget, persistence::DraftSessions};

    let mut sessions = DraftSessions::open(
        projects.directory.path(),
        crate::composer::shelf::DraftKeeper::ThisComputer,
    );
    super::ComposerOwner::new(
        &projects.core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: projects.id.clone(),
            project: None,
        },
        Rc::new(|_| {}),
    )
}

#[test]
fn a_new_draft_uses_the_engines_recommended_model() {
    let mut projects = ProjectsHost::with_projects(0);
    let mut status = antigravity_with_two_models();
    status.default_model = Some("gemini-4-argon".into());
    let config = artisan_api::EngineConfig::new(status.engine);
    let host = projects.core.host_mut(&projects.id).unwrap();
    host.engines.insert(status.engine, status);
    host.settings.replace(
        std::iter::once((
            "default_engine_config".to_owned(),
            serde_json::to_value(config).unwrap(),
        ))
        .collect(),
        1,
    );
    let owner = draft_owner(&projects);
    let host = projects.core.host(&projects.id).unwrap();
    let selected = owner.controller.borrow().effective_config(host).unwrap();
    assert_eq!(selected.model.as_deref(), Some("gemini-4-argon"));
}

#[cfg(not(target_arch = "wasm32"))]
mod dictation {
    use crate::composer::transcript::Transcript;
    use crate::composer::view::voice::write;
    use editor_speech::voice::Reading;
    use editor_ui::text::editor::{EditOutcome, Editor, Mode};

    struct Spoken {
        editor: Editor,
        transcript: Transcript,
        reading: Reading,
    }

    impl Spoken {
        fn into(text: &str, selection: std::ops::Range<usize>) -> Self {
            let mut editor = Editor::new(text, Mode::Prompt);
            assert!(editor.set_selection(selection, false));
            editor.start_dictation();
            Self {
                editor,
                transcript: Transcript::default(),
                reading: Reading::default(),
            }
        }

        fn hear(&mut self, words: &str) {
            self.reading.passes += 1;
            words.clone_into(&mut self.reading.current);
            self.write();
        }

        fn pause(&mut self, words: &str) {
            self.reading.passes += 1;
            self.reading.current.clear();
            self.reading.finished.push(words.into());
            self.write();
        }

        fn write(&mut self) {
            assert_ne!(
                write(&mut self.editor, &mut self.transcript, &self.reading),
                EditOutcome::LimitReached
            );
        }

        fn dimmed(&self) -> &str {
            self.editor
                .provisional_range()
                .and_then(|range| self.editor.text().get(range))
                .unwrap_or("")
        }
    }

    #[test]
    fn words_appear_while_speaking_and_settle_once_heard_twice() {
        let mut spoken = Spoken::into("", 0..0);
        spoken.hear("Help me build a new");
        assert_eq!(spoken.editor.text(), "Help me build a new");
        assert_eq!(spoken.dimmed(), "Help me build a new");
        spoken.hear("Help me build a beautiful web");
        assert_eq!(spoken.editor.text(), "Help me build a beautiful web");
        assert_eq!(spoken.dimmed(), " beautiful web");
        spoken.pause("Help me build a beautiful website.");
        spoken.hear("Thanks");
        assert_eq!(
            spoken.editor.text(),
            "Help me build a beautiful website. Thanks"
        );
        assert_eq!(spoken.dimmed(), "Thanks");
        spoken.pause("Thanks.");
        assert_eq!(spoken.dimmed(), "");
        assert_eq!(spoken.editor.caret(), Some(spoken.editor.text().len()));
    }

    #[test]
    fn dictation_replaces_the_selection_and_keeps_the_rest_of_the_draft() {
        let mut spoken = Spoken::into("Gjør (dette) nå.", "Gjør (".len().."Gjør (dette".len());
        spoken.hear("");
        assert_eq!(spoken.editor.text(), "Gjør (dette) nå.");
        spoken.hear("det");
        spoken.pause("det sånn");
        assert_eq!(spoken.editor.text(), "Gjør (det sånn) nå.");
        let at = "Gjør (det".len();
        assert!(spoken.editor.set_selection(at..at, false));
        spoken.pause("akkurat");
        assert_eq!(spoken.editor.text(), "Gjør (det akkurat sånn) nå.");
    }

    #[test]
    fn typing_into_the_spoken_words_keeps_the_edit_and_only_adds_later_words() {
        let mut spoken = Spoken::into("", 0..0);
        spoken.hear("Ship it on Monday");
        assert!(spoken.editor.set_selection(11..17, false));
        spoken.editor.replace_input(None, "Friday", None);
        spoken.hear("Ship it on Monday, after lunch");
        spoken.pause("Ship it on Monday, after lunch today.");
        assert_eq!(spoken.editor.text(), "Ship it on Friday after lunch today.");
    }

    #[test]
    fn typing_elsewhere_does_not_move_the_words_being_spoken() {
        let mut spoken = Spoken::into("Note: ", 6..6);
        spoken.hear("call the");
        assert!(spoken.editor.set_selection(0..0, false));
        spoken.editor.replace_input(None, "My ", None);
        spoken.pause("Call the bank.");
        assert_eq!(spoken.editor.text(), "My Note: Call the bank.");
        assert_eq!(spoken.editor.caret(), Some(3));
    }

    #[test]
    fn undo_removes_a_whole_spoken_phrase_at_a_time() {
        let mut spoken = Spoken::into("Hi.", 3..3);
        for words in ["One", "One two", "One two three"] {
            spoken.hear(words);
        }
        spoken.pause("One two three.");
        spoken.pause("Four.");
        assert!(spoken.editor.undo());
        assert_eq!(spoken.editor.text(), "Hi. One two three.");
        assert!(spoken.editor.undo());
        assert_eq!(spoken.editor.text(), "Hi.");
        assert!(spoken.editor.redo());
        assert_eq!(spoken.editor.text(), "Hi. One two three.");
    }

    #[test]
    fn undoing_words_mid_phrase_does_not_bring_them_back() {
        let mut spoken = Spoken::into("", 0..0);
        spoken.hear("delete that");
        assert!(spoken.editor.undo());
        spoken.pause("delete that please");
        assert_eq!(spoken.editor.text(), "please");
    }

    #[test]
    fn languages_without_spaces_continue_after_an_edit() {
        let mut spoken = Spoken::into("", 0..0);
        spoken.hear("東京に行きます");
        let end = spoken.editor.text().len();
        assert!(spoken.editor.set_selection(end..end, false));
        spoken.editor.replace_input(None, "！", None);
        spoken.pause("東京に行きます明日");
        assert!(spoken.editor.text().starts_with("東京に行きます！"));
        assert!(spoken.editor.text().ends_with("明日"));
        assert_eq!(spoken.editor.text().matches("東京").count(), 1);
    }
}

#[test]
fn scrolling_a_draft_with_images_shades_the_card_past_the_send_button() {
    use editor_ui::scroll_edge::keyed;

    let projects = ProjectsHost::with_projects(0);
    let owner = draft_owner(&projects);
    owner
        .editor
        .state()
        .borrow_mut()
        .set_text(&"Long draft line\n".repeat(80));
    let theme = ArtisanTheme::resolved();
    let attachments = Container::new().width(64.0).height(64.0).build();
    let mut mounted = Mounted::new(|_| {
        owner.card(
            &theme,
            projects.host(),
            true,
            "",
            None,
            Some(attachments),
            None,
            None,
        )
    });
    let app = &mut mounted.app;
    let prompt = keyed(app, "composer-prompt").unwrap();
    owner.editor.sync(app.tree_mut(), prompt);
    app.build_frame().unwrap();
    let scroll = app
        .tree()
        .rect(keyed(app, super::PROMPT_SCROLL).unwrap())
        .unwrap();
    let card = app.tree().rect(keyed(app, "composer").unwrap()).unwrap();
    for (y, above, below) in [
        (-10000.0, false, true),
        (120.0, true, true),
        (10000.0, true, false),
    ] {
        app.handle_input(&InputEvent::Scroll {
            source: aqua_core::ScrollSource::Wheel,
            phase: aqua_core::ScrollPhase::NotReported,
            at: scroll.center(),
            delta: aqua_core::ScrollDelta::Pixels { x: 0.0, y },
        });
        app.build_frame().unwrap();
        owner.advance_edges(app, &theme, true, std::time::Instant::now());
        for (key, visible) in [
            (super::PROMPT_EDGE_TOP, above),
            (super::PROMPT_EDGE_BOTTOM, below),
        ] {
            let edge = keyed(app, key).unwrap();
            assert_eq!(app.tree().rect(edge).unwrap(), card);
            assert_eq!(
                app.tree().paint(edge).unwrap().hsla_shadows[0].color.a > 0.0,
                visible
            );
        }
    }
}

#[test]
fn project_picker_scroll_edges_lighten_light_menus_and_darken_dark_menus() {
    use crate::composer::{controller::ComposerTarget, persistence::DraftSessions, picker::Menu};
    use editor_ui::scroll_edge::{Edge, Hidden, keyed};
    use editor_ui::theme::ThemeMode;
    use std::time::Instant;

    let projects = ProjectsHost::with_projects(14);
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        let theme = ArtisanTheme::for_mode(mode);
        let mut sessions = DraftSessions::open(
            projects.directory.path(),
            crate::composer::shelf::DraftKeeper::ThisComputer,
        );
        let owner = super::ComposerOwner::new(
            &projects.core,
            &mut sessions,
            ComposerTarget::NewThread {
                host: projects.id.clone(),
                project: None,
            },
            Rc::new(|_| {}),
        );
        {
            let mut controller = owner.controller.borrow_mut();
            controller.picker.menu = Some(Menu::Project);
            controller.picker.refresh(projects.host(), None);
            controller.picker.project_edges.restore(Hidden {
                above: 0.0,
                below: 100.0,
            });
        }
        let mut mounted = Mounted::new(|dispatch| {
            super::project_menu(
                theme,
                projects.host(),
                &owner.controller.borrow().picker,
                None,
                aqua_core::Size::new(420.0, 600.0),
                aqua_core::Point::ZERO,
                &dispatch,
            )
        });
        let surface = editor_ui::chrome::card::Surfaces::of(theme)
            .bg
            .to_reference_paint();
        let check_edge = |app: &aqua::UiApp, edge: Edge, visible: bool| {
            let key = match edge {
                Edge::Top => super::PROJECT_EDGE_TOP,
                Edge::Bottom => super::PROJECT_EDGE_BOTTOM,
            };
            let node = keyed(app, key).unwrap();
            let layer = app.tree().paint(node).unwrap().hsla_shadows[0];
            let color = layer.color;
            if !visible {
                test_support::assert_near!(color.a, 0.0);
                return;
            }
            let blends_toward_edge = match mode {
                ThemeMode::Light => color.l >= surface.l,
                ThemeMode::Dark => color.l < surface.l,
            };
            assert!(
                layer.inset && color.a > 0.0 && color.a < 1.0 && blends_toward_edge,
                "{mode:?} menu has the wrong {edge:?} scroll tint {color:?} over {surface:?}"
            );
        };
        check_edge(&mounted.app, Edge::Top, false);
        check_edge(&mounted.app, Edge::Bottom, true);
        owner.advance_edges(&mut mounted.app, theme, true, Instant::now());
        check_edge(&mounted.app, Edge::Bottom, true);
        let scroller = keyed(&mounted.app, super::PROJECT_SCROLL).unwrap();
        let bounds = mounted.app.tree().rect(scroller).unwrap();
        for (y, above, below) in [
            (120.0, true, true),
            (1000.0, true, false),
            (-1000.0, false, true),
        ] {
            mounted.app.handle_input(&InputEvent::Scroll {
                source: aqua_core::ScrollSource::Wheel,
                phase: aqua_core::ScrollPhase::NotReported,
                at: aqua_core::Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
                delta: aqua_core::ScrollDelta::Pixels { x: 0.0, y },
            });
            mounted.app.build_frame().unwrap();
            owner.advance_edges(&mut mounted.app, theme, true, Instant::now());
            check_edge(&mounted.app, Edge::Top, above);
            check_edge(&mounted.app, Edge::Bottom, below);
        }
    }
}

#[test]
fn projects_scroll_behind_the_actions_inside_the_menu_and_return_to_the_top() {
    use crate::composer::picker::{Menu, PickerState};
    use aqua_core::{PointerButton, PointerEvent, PointerKind};
    use editor_ui::scroll_edge::keyed;
    let mut projects = ProjectsHost::with_projects(14);
    let scratch = artisan_api::ProjectId::scratch();
    let host = projects.core.host_mut(&projects.id).unwrap();
    let mut project = host.projects.values().next().unwrap().clone();
    project.id = scratch.clone();
    project.name = "No project".into();
    host.projects.insert(scratch, project);
    let mut picker = PickerState::default();
    picker.menu = Some(Menu::Project);
    picker.refresh(host, None);
    let theme = ArtisanTheme::resolved();
    let mount = |offset| {
        Mounted::new(|dispatch| {
            super::project_menu(
                &theme,
                host,
                &picker,
                None,
                aqua_core::Size::new(420.0, 360.0),
                offset,
                &dispatch,
            )
        })
    };
    let mut mounted = mount(aqua_core::Point::ZERO);
    let app = &mut mounted.app;
    let rect =
        |app: &aqua::UiApp, key: &str| app.tree().visual_rect(keyed(app, key).unwrap()).unwrap();
    let actions = |app: &aqua::UiApp| {
        [
            rect(app, "composer-project-No project"),
            rect(app, "composer-project-New project"),
        ]
    };
    let before = actions(app);
    let list = rect(app, "composer-project-menu");
    let card = rect(app, super::PROJECT_ACTIONS);
    let first = rect(app, "composer-project-project-0");
    assert!(list.y < card.y && list.x < card.x && card.right() < list.right());
    assert!(before[0].bottom() < before[1].y && card.bottom() <= first.y);
    assert!(first.bottom() <= list.bottom() && list.h < 360.0);
    let scroll = |app: &mut aqua::UiApp, y| {
        assert!(aqua_ui::events::dispatch_scroll(
            app.tree_mut(),
            first.center(),
            aqua_core::ScrollDelta::Pixels { x: 0.0, y },
            aqua_core::ScrollSource::Wheel,
        ));
        app.build_frame().unwrap();
    };
    scroll(app, first.center().y - before[1].center().y);
    let scrolled = rect(app, "composer-project-project-0");
    assert!(
        before[1].contains(scrolled.center()),
        "the first row should have moved beneath New project"
    );
    let click = |app: &mut aqua::UiApp, position| {
        let pointer = |buttons| PointerEvent {
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            contact: 1,
            kind: PointerKind::Mouse,
            position,
            buttons,
        };
        app.handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
        app.handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
        std::mem::take(&mut *mounted.actions.borrow_mut())
    };
    assert_eq!(click(app, scrolled.center()), [ComposerAction::NewProject]);
    assert_eq!(actions(app), before);
    let offset = app
        .tree()
        .scroll_offset(keyed(app, super::PROJECT_SCROLL).unwrap())
        .unwrap();
    let refreshed = mount(offset);
    assert_eq!(rect(&refreshed.app, "composer-project-project-0"), scrolled);
    assert_eq!(actions(&refreshed.app), before);
    scroll(app, -1000.0);
    assert_eq!(rect(app, "composer-project-project-0"), first);
    assert_eq!(
        click(app, first.center()),
        [ComposerAction::ChooseProject(artisan_api::ProjectId(
            "project-0".into()
        ))],
    );
    for key in [super::PROJECT_EDGE_TOP, super::PROJECT_EDGE_BOTTOM] {
        let edge = rect(app, key);
        test_support::assert_near!(edge.x, list.x);
        test_support::assert_near!(edge.right(), list.right());
        if key == super::PROJECT_EDGE_TOP {
            test_support::assert_near!(edge.y, list.y);
        } else {
            test_support::assert_near!(edge.bottom(), list.bottom());
        }
    }
}

#[test]
fn a_short_project_list_stays_clear_of_the_actions_without_scrolling() {
    use editor_ui::scroll_edge::keyed;
    let projects = ProjectsHost::with_projects(3);
    let mut mounted = projects.mount_project_menu();
    let app = &mut mounted.app;
    let rect = |key: &str| app.tree().visual_rect(keyed(app, key).unwrap()).unwrap();
    let actions = rect(super::PROJECT_ACTIONS);
    let first = rect("composer-project-project-0");
    let last = rect("composer-project-project-2");
    let menu = rect("composer-project-menu");
    assert!(menu.y < actions.y && actions.bottom() <= first.y && last.bottom() <= menu.bottom());
    app.handle_input(&InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: first.center(),
        delta: aqua_core::ScrollDelta::Pixels { x: 0.0, y: 200.0 },
    });
    app.build_frame().unwrap();
    let row = keyed(app, "composer-project-project-0").unwrap();
    assert_eq!(app.tree().visual_rect(row), Some(first));
}

#[test]
fn choosing_another_host_moves_the_new_thread_there() {
    use crate::composer::{
        controller::ComposerTarget, hosts::host_choices, persistence::DraftSessions, picker::Menu,
    };
    use editor_core::Screen;

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let (wsl, _wsl_forge) = connect_host(&mut core, "wsl", "WSL");
    let (mac, _mac_forge) = connect_host(&mut core, "mac", "Mac mini");
    core.navigate(Screen::NewThread {
        host: wsl.clone(),
        project: None,
    });
    let mut sessions = DraftSessions::open(
        directory.path(),
        crate::composer::shelf::DraftKeeper::ThisComputer,
    );
    let owner = super::ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: wsl.clone(),
            project: None,
        },
        Rc::new(|_| {}),
    );
    owner.dispatch_with_change(&mut core, ComposerAction::ToggleHost, None);
    assert_eq!(
        owner.controller.borrow().picker.menu,
        Some(Menu::Host),
        "the host chip opens the host menu"
    );
    let choices = host_choices(&core);
    let mut mounted = Mounted::new(|dispatch| {
        super::host_menu(
            &ArtisanTheme::resolved(),
            &choices,
            &wsl,
            aqua_core::Size::new(420.0, 600.0),
            aqua_core::Point::ZERO,
            &dispatch,
        )
    });
    let said = mounted.said();
    assert!(
        said.iter().any(|text| text == "WSL") && said.iter().any(|text| text == "Mac mini"),
        "the host menu lists every paired host, it says {said:?}"
    );
    for action in mounted.press(&format!("composer-host-{mac}")) {
        owner.dispatch_with_change(&mut core, action, None);
    }
    assert_eq!(
        core.workspace_screen(),
        &Screen::NewThread {
            host: mac,
            project: None,
        },
        "the new thread is now composed on the chosen host"
    );
    assert_eq!(owner.controller.borrow().picker.menu, None);
}

#[test]
fn a_new_thread_ignores_cached_models_until_the_engine_can_offer_them() {
    use crate::composer::{
        controller::{Composer, ComposerTarget},
        persistence::DraftSessions,
        picker::PickerState,
    };
    use artisan_api::{EngineId, SignInState};

    let mut fixture = ProjectsHost::with_projects(0);
    let mut sessions = DraftSessions::open(
        fixture.directory.path(),
        crate::composer::shelf::DraftKeeper::ThisComputer,
    );
    let mut composer = Composer::new(
        &fixture.core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: fixture.id.clone(),
            project: None,
        },
    );
    let host = fixture.core.host_mut(&fixture.id).unwrap();
    let mut status = engine(
        r#"{"state":"signed_out"}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    status.models = std::sync::Arc::from([artisan_api::Model {
        id: "astra".into(),
        name: "Astra".into(),
        ..artisan_api::Model::default()
    }]);
    host.engines.insert(EngineId::Codex, status.clone());
    assert!(composer.effective_config(host).is_none());
    status.sign_in = SignInState::SignedIn {
        account: None,
        plan: None,
    };
    host.engines.insert(EngineId::Codex, status.clone());
    let chosen = composer.effective_config(host).unwrap();
    assert_eq!(chosen.model.as_deref(), Some("astra"));
    composer.config = Some(chosen.clone());
    status.sign_in = SignInState::SignedOut;
    host.engines.insert(EngineId::Codex, status.clone());
    assert!(composer.effective_config(host).is_none());
    assert!(
        PickerState::default()
            .pane_config(host, Some(chosen))
            .is_none()
    );
    composer.config = None;
    status.engine = EngineId::OpenCode;
    host.engines.insert(EngineId::OpenCode, status);
    assert_eq!(
        composer.effective_config(host).unwrap().engine,
        EngineId::OpenCode
    );
}

#[test]
fn every_engine_stays_inside_the_menu_on_half_a_folded_screen() {
    use crate::composer::picker::{Menu, PickerState};
    let mut fixture = ProjectsHost::with_projects(0);
    let host = fixture.core.host_mut(&fixture.id).unwrap();
    for engine in artisan_api::EngineId::ALL {
        host.engines.insert(
            engine,
            artisan_api::EngineStatus {
                engine,
                ..antigravity_with_two_models()
            },
        );
    }
    let current = artisan_api::EngineConfig {
        model: Some("gpt-oss-120b-medium".into()),
        ..artisan_api::EngineConfig::new(artisan_api::EngineId::Antigravity)
    };
    let mut picker = PickerState::default();
    picker.menu = Some(Menu::Model);
    picker.refresh(host, Some(&current));
    let mounted =
        mount_model_picker_in(host, &picker, &current, aqua_core::Size::new(371.5, 600.0));
    let options = mount_model_options(host, &picker, &current, 600.0);
    let rect_in = |app: &aqua::UiApp, key: &str| {
        app.tree()
            .visual_rect(editor_ui::scroll_edge::keyed(app, key).unwrap())
            .unwrap()
    };
    let rect = |key: &str| rect_in(&mounted.app, key);
    let menu = rect("composer-model-menu");
    let card = rect_in(&options.app, "composer-model-tuning");
    let tabs = artisan_api::EngineId::ALL.map(|engine| rect(&format!("composer-engine-{engine}")));
    for pair in tabs.windows(2) {
        assert!(pair[0].right() <= pair[1].x + 0.5, "{tabs:?}");
    }
    assert!(
        tabs[3].right() <= menu.right() && menu.w + card.w <= 371.5,
        "{tabs:?} in {menu:?} beside {card:?}"
    );
}

fn row_inset(mounted: &Mounted, menu: &str, row: &str) -> (f32, f32) {
    let rect = |key| {
        let node = editor_ui::scroll_edge::keyed(&mounted.app, key).unwrap();
        mounted.app.tree().visual_rect(node).unwrap()
    };
    let (menu, row) = (rect(menu), rect(row));
    (row.x - menu.x, row.h)
}

#[test]
fn the_model_project_and_machine_menus_inset_their_rows_like_the_composer_card() {
    use crate::composer::{
        hosts::host_choices,
        picker::{Menu, PickerState},
    };
    use artisan_api::{EngineConfig, EngineId, Model};

    let mut fixture = ProjectsHost::with_projects(2);
    let machines = host_choices(&fixture.core);
    let machine = fixture.id.clone();
    let host = fixture.core.host_mut(&fixture.id).unwrap();
    let model = Model {
        id: "gpt-6.2-sol".into(),
        ..Model::default()
    };
    let config = EngineConfig {
        model: Some(model.id.clone()),
        ..EngineConfig::new(EngineId::Codex)
    };
    let mut status = engine(
        r#"{"state":"signed_in","account":null}"#,
        r#"{"state":"fresh","observed_at":0}"#,
    );
    status.models = vec![model].into();
    host.engines.insert(status.engine, status);
    let picker_for = |menu| {
        let mut picker = PickerState::default();
        picker.menu = Some(menu);
        picker.refresh(host, Some(&config));
        picker
    };
    let theme = ArtisanTheme::resolved();
    let viewport = aqua_core::Size::new(420.0, 600.0);
    let origin = aqua_core::Point::ZERO;
    let projects = picker_for(Menu::Project);
    let models = picker_for(Menu::Model);
    let project_menu = Mounted::new(|dispatch| {
        super::project_menu(&theme, host, &projects, None, viewport, origin, &dispatch)
    });
    let machine_menu = Mounted::new(|dispatch| {
        super::host_menu(&theme, &machines, &machine, viewport, origin, &dispatch)
    });
    let model_menu = Mounted::new(|dispatch| {
        super::model_menu::model_menu(
            &theme,
            host,
            &models,
            Some(&config),
            viewport,
            &super::ModelMenuFrame {
                alternate: Vec::new(),
                scroll: 0.0,
                list_height: super::model_menu::list_height(&theme, viewport.h),
                spied: Some(EngineId::Codex),
                opened: None,
                passing: Rc::default(),
                reduced_motion: false,
            },
            (host.instance(), 0),
            &dispatch,
        )
    });
    let machine_row = row_inset(
        &machine_menu,
        "composer-host-menu",
        &format!("composer-host-{machine}"),
    );
    for (name, mounted, menu, row) in [
        (
            "New project",
            &project_menu,
            "composer-project-menu",
            "composer-project-New project",
        ),
        (
            "project",
            &project_menu,
            "composer-project-menu",
            "composer-project-project-0",
        ),
        (
            "model",
            &model_menu,
            "composer-model-menu",
            "composer-model-codex-gpt-6.2-sol",
        ),
    ] {
        let (left, height) = row_inset(mounted, menu, row);
        assert!(
            (left - machine_row.0).abs() < 0.01 && (height - machine_row.1).abs() < 0.01,
            "the {name} row sits {left} in at {height} tall, the machine row {machine_row:?}"
        );
    }
}

struct OpenModelMenu {
    fixture: ProjectsHost,
    owner: super::ComposerOwner,
    app: aqua::UiApp,
    sent: Rc<RefCell<Vec<ComposerAction>>>,
}

fn argon() -> crate::composer::model_hover::ModelTarget {
    crate::composer::model_hover::ModelTarget {
        engine: artisan_api::EngineId::Antigravity,
        id: "gemini-4-argon".into(),
    }
}

impl OpenModelMenu {
    fn new() -> Self {
        Self::with_engine(antigravity_with_two_models())
    }

    fn with_engine(status: artisan_api::EngineStatus) -> Self {
        use crate::composer::{controller::ComposerTarget, persistence::DraftSessions};
        let mut fixture = ProjectsHost::with_projects(0);
        let host = fixture.core.host_mut(&fixture.id).unwrap();
        host.engines.insert(status.engine, status);
        let mut sessions = DraftSessions::open(
            fixture.directory.path(),
            crate::composer::shelf::DraftKeeper::ThisComputer,
        );
        let sent = Rc::new(RefCell::new(Vec::new()));
        let outbox = Rc::clone(&sent);
        let mut owner = super::ComposerOwner::new(
            &fixture.core,
            &mut sessions,
            ComposerTarget::NewThread {
                host: fixture.id.clone(),
                project: None,
            },
            Rc::new(move |action| outbox.borrow_mut().push(action)),
        );
        test_support::wait::wait_for(
            "the draft to be recovered",
            test_support::wait::LIVENESS,
            || owner.controller.borrow().draft_editable().then_some(()),
        );
        owner.dispatch_with_change(&mut fixture.core, ComposerAction::ToggleModel, None);
        let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.mount(|_| {
            Container::column()
                .width(900.0)
                .height(700.0)
                .child(Container::new().height(450.0).build())
                .child(
                    Container::new()
                        .width(120.0)
                        .height(30.0)
                        .build()
                        .with_key("composer-model")
                        .focusable(true),
                )
                .build()
        })
        .unwrap();
        app.set_viewport(900.0, 700.0, 1.0);
        app.build_frame().unwrap();
        let anchor = editor_ui::scroll_edge::keyed(&app, "composer-model").unwrap();
        let menu = owner.model_menu(
            &ArtisanTheme::resolved(),
            fixture.core.host(&fixture.id).unwrap(),
            app.viewport(),
            0.0,
            web_time::Instant::now(),
        );
        owner
            .open_popup_content(&mut app, anchor, super::PopupKind::Model.above(), menu, 0.0)
            .unwrap();
        owner.advance_popups(&mut app, 1.0).unwrap();
        app.build_frame().unwrap();
        Self {
            fixture,
            owner,
            app,
            sent,
        }
    }

    fn show_argon_options(&mut self) {
        self.act(ComposerAction::ShowModelOptions(argon()));
    }

    fn act(&mut self, action: ComposerAction) {
        self.act_at(action, 0.0);
    }

    fn act_at(&mut self, action: ComposerAction, now: f64) {
        self.owner
            .dispatch_with_change(&mut self.fixture.core, action, None);
        let host = self.fixture.core.host(&self.fixture.id).unwrap();
        self.owner
            .sync_model_options(&mut self.app, &ArtisanTheme::resolved(), host, now)
            .unwrap();
        self.app.build_frame().unwrap();
    }

    fn node(&self, key: &str) -> Option<aqua_core::NodeId> {
        editor_ui::scroll_edge::keyed(&self.app, key)
    }

    fn rect(&self, key: &str) -> aqua_core::Rect {
        self.app.tree().rect(self.node(key).unwrap()).unwrap()
    }

    fn drawn_card(&mut self, now: f64) -> aqua_core::Rect {
        self.owner.advance_popups(&mut self.app, now).unwrap();
        self.app.build_frame().unwrap();
        let card = self.node("composer-model-tuning").unwrap();
        let face = self.app.tree().get(card).unwrap().children[0];
        self.app.tree().visual_rect(face).unwrap()
    }

    fn press(&mut self, key: NamedKey) -> Option<aqua_core::NodeId> {
        let event = InputEvent::KeyDown(KeyEvent {
            key: Key::Named(key),
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        assert!(self.owner.move_model_focus(&mut self.app, &event));
        self.app.tree().focused()
    }

    fn click_dismisses(&mut self, position: aqua_core::Point) -> bool {
        let event = InputEvent::PointerDown(
            aqua_core::PointerEvent {
                detail: aqua_core::PointerDetail::NOT_REPORTED,
                contact: 1,
                kind: aqua_core::PointerKind::Mouse,
                position,
                buttons: 1,
            },
            aqua_core::PointerButton::Primary,
        );
        self.owner
            .dismiss_popups_for_event(&mut self.app, &event, 1.0)
            .unwrap()
    }
}

#[test]
fn model_options_open_beside_the_list_and_only_clicks_outside_both_close_them() {
    let mut open = OpenModelMenu::new();
    open.show_argon_options();
    let list = open.rect("composer-model-menu");
    let card = open.rect("composer-model-tuning");
    let row = open.rect(&argon().row_key());
    assert!(
        card.x >= list.right() && (card.y - row.y).abs() < 1.0,
        "the options {card:?} open beside {row:?} outside the list {list:?}"
    );
    assert!(!open.click_dismisses(card.center()));
    assert!(!open.click_dismisses(list.center()));
    assert!(open.click_dismisses(aqua_core::Point::new(890.0, 690.0)));
    assert_eq!(open.sent.borrow().as_slice(), [ComposerAction::ClosePicker]);
}

#[test]
fn the_options_card_glides_between_models_and_turns_back_from_where_it_is_drawn() {
    let mut open = OpenModelMenu::new();
    let gpt = crate::composer::model_hover::ModelTarget {
        id: "gpt-oss-120b-medium".into(),
        ..argon()
    };
    open.show_argon_options();
    let start = open.drawn_card(1.0);
    open.act_at(ComposerAction::ShowModelOptions(gpt.clone()), 1.0);
    assert_eq!(open.drawn_card(1.0), start, "leaves from the old card");
    let end = open.rect(&gpt.row_key()).y;
    let steps: Vec<_> = (1..25)
        .map(|step| open.drawn_card(f64::from(step).mul_add(0.01, 1.0)).y)
        .collect();
    let distance = |y: f32| (y - end).abs();
    assert!(
        steps
            .windows(2)
            .all(|pair| distance(pair[1]) <= distance(pair[0]) + 0.01),
        "{steps:?} runs straight to {end}"
    );
    assert!(
        steps
            .iter()
            .any(|y| distance(*y) > 1.0 && (y - start.y).abs() > 1.0)
    );
    let there = open.drawn_card(1.3);
    assert!((there.y - end).abs() < 0.01);
    assert!((there.h - open.rect("composer-model-tuning").h).abs() < 0.01);

    open.act_at(ComposerAction::ShowModelOptions(argon()), 2.0);
    let midway = open.drawn_card(2.03);
    open.act_at(ComposerAction::ShowModelOptions(gpt), 2.03);
    let turned = open.drawn_card(2.03);
    assert!((turned.y - midway.y).abs() < 0.01 && (turned.h - midway.h).abs() < 0.01);
    assert!((midway.y - end).abs() > 1.0);
    assert!((open.drawn_card(2.5).y - end).abs() < 0.01);
    assert!(!open.owner.needs_animation(&open.app));
}

#[test]
fn choosing_an_option_of_another_model_picks_that_model_with_it() {
    let mut open = OpenModelMenu::new();
    open.owner.dispatch_with_change(
        &mut open.fixture.core,
        ComposerAction::ChooseAxis {
            target: argon(),
            axis: crate::composer::picker::Axis::Thinking,
            index: 2,
        },
        None,
    );
    let config = open.owner.controller.borrow().config.clone().unwrap();
    assert_eq!(
        (config.model.as_deref(), config.effort.as_deref()),
        (Some("gemini-4-argon"), Some("high"))
    );
}

#[test]
fn arrow_keys_reach_the_models_and_their_options_and_come_back() {
    let mut open = OpenModelMenu::new();
    assert!(open.app.focus_key("composer-model"));
    let chosen = open.press(NamedKey::Down);
    assert!(chosen.is_some());
    assert_eq!(
        chosen,
        open.node("composer-model-antigravity-gpt-oss-120b-medium")
    );
    open.show_argon_options();
    let row = open.node(&argon().row_key());
    open.app.tree_mut().set_focused(row);
    assert_eq!(
        open.press(NamedKey::Right),
        open.node("composer-tuning-Thinking")
    );
    assert_eq!(open.press(NamedKey::Left), row);
}

#[test]
fn moving_diagonally_into_the_open_options_keeps_them_and_stopping_short_switches() {
    use std::time::Duration;
    let mut open = OpenModelMenu::new();
    open.show_argon_options();
    let card = open.rect("composer-model-tuning");
    let start = open.rect(&argon().row_key()).center();
    let crossed = crate::composer::model_hover::ModelTarget {
        id: "gpt-oss-120b-medium".into(),
        ..argon()
    };
    let mut now = web_time::Instant::now();
    let mut travel = |open: &OpenModelMenu, progress: f32| {
        now += Duration::from_millis(16);
        let position = aqua_core::Point::new(
            (card.x - start.x).mul_add(progress, start.x),
            (card.bottom() - 40.0 - start.y).mul_add(progress, start.y),
        );
        open.owner.steer_model_options(
            &open.app,
            &InputEvent::PointerMove(aqua_core::PointerEvent {
                detail: aqua_core::PointerDetail::NOT_REPORTED,
                contact: 1,
                kind: aqua_core::PointerKind::Mouse,
                position,
                buttons: 0,
            }),
            now,
        );
        let mut hover = open.owner.model_hover.borrow_mut();
        if !hover.waiting() {
            hover.enter(crossed.clone(), now);
        }
        hover.advance(now);
        hover.shown().cloned()
    };
    for step in 0_u8..=30 {
        assert_eq!(
            travel(&open, f32::from(step) / 40.0),
            Some(argon()),
            "step {step}"
        );
    }
    let stopped: Vec<_> = (0..30).map(|_| travel(&open, 30.0 / 40.0)).collect();
    assert_eq!(stopped.last(), Some(&Some(crossed)));
}

#[test]
fn a_setting_menu_closes_alone_and_leaves_the_model_options_open() {
    use crate::composer::picker::Axis;
    let mut open = OpenModelMenu::new();
    open.show_argon_options();
    open.owner.advance_popups(&mut open.app, 1.0).unwrap();
    open.app.build_frame().unwrap();
    open.act(ComposerAction::SelectPane(Some(Axis::Thinking)));
    let menu = open.rect("composer-tuning-choices");
    let selector = open.rect("composer-tuning-Thinking");
    assert!(
        menu.y >= selector.bottom() && (menu.right() - selector.right()).abs() < 1.0,
        "the menu {menu:?} hangs from its setting {selector:?}"
    );
    assert!(!open.click_dismisses(menu.center()));
    assert!(open.click_dismisses(open.rect("composer-engine-antigravity").center()));
    assert_eq!(
        open.sent.borrow().as_slice(),
        [ComposerAction::SelectPane(None)]
    );
    open.act(ComposerAction::SelectPane(None));
    open.owner.advance_popups(&mut open.app, 2.0).unwrap();
    assert!(open.node("composer-tuning-choices").is_none());
    assert!(open.node("composer-model-tuning").is_some());
}

#[test]
fn a_setting_menu_opened_from_the_keyboard_starts_at_the_current_choice() {
    use crate::composer::picker::Axis;
    let mut open = OpenModelMenu::new();
    open.act(ComposerAction::ChooseAxis {
        target: argon(),
        axis: Axis::Thinking,
        index: 2,
    });
    open.show_argon_options();
    let selector = open.node("composer-tuning-Thinking");
    open.app.tree_mut().set_focused(selector);
    open.act(ComposerAction::SelectPane(Some(Axis::Thinking)));
    let focused = open.app.tree().focused().unwrap();
    let record = open.app.tree().get(focused).unwrap();
    assert_eq!(record.semantics.role, aqua_core::Role::RadioButton);
    assert!(record.semantics.selected);
}

#[test]
fn the_x_on_the_model_switch_warning_cancels_the_switch() {
    use crate::composer::model_switch::{Compaction, SwitchChoice, SwitchPrompt};
    let mut open = OpenModelMenu::new();
    open.owner.controller.borrow_mut().switch_prompt = Some(SwitchPrompt {
        config: artisan_api::EngineConfig::new(artisan_api::EngineId::Claude),
        from: "Neon".into(),
        to: "Argon".into(),
        context_tokens: 400_000,
        compaction: Compaction::Available,
    });
    let mut app = test_support::editor::ui::mounted(
        900.0,
        700.0,
        Container::new()
            .width(900.0)
            .height(700.0)
            .build()
            .debug_selector("workspace-root"),
    );
    let theme = ArtisanTheme::resolved();
    open.owner.sync_switch_dialog(&mut app, &theme);
    app.build_frame().unwrap();
    test_support::editor::ui::click(&mut app, "dialog-close");
    assert_eq!(
        open.sent.borrow().as_slice(),
        [ComposerAction::ResolveSwitch(SwitchChoice::Cancel)]
    );
}

#[test]
fn scrolling_the_model_out_of_view_dismisses_its_options() {
    let mut status = antigravity_with_two_models();
    let mut models = status.models.to_vec();
    let argon_model = models.pop().unwrap();
    models.extend((1..=14).map(|index| artisan_api::Model {
        id: format!("gemini-{index}"),
        name: format!("Gemini {index}"),
        ..argon_model.clone()
    }));
    models.push(argon_model);
    status.models = models.into();
    let mut open = OpenModelMenu::with_engine(status);
    let list = open.node(editor_ui::scroll::MODEL_MENU).unwrap();
    let bottom = open.app.tree().scroll_limit(list);
    assert!(open.app.tree_mut().scroll_to(list, bottom));
    open.app.build_frame().unwrap();
    open.show_argon_options();
    open.drawn_card(1.0);
    let scroll = |open: &mut OpenModelMenu, y| {
        assert!(
            open.app
                .tree_mut()
                .scroll_to(list, aqua_core::Point::new(0.0, y))
        );
        if open
            .owner
            .advance_model_menu(&mut open.app, web_time::Instant::now())
            == super::ModelUpdate::Rebuild
        {
            open.owner
                .sync_model_options(
                    &mut open.app,
                    &ArtisanTheme::resolved(),
                    open.fixture.host(),
                    2.0,
                )
                .unwrap();
        }
        open.app.build_frame().unwrap();
    };
    scroll(&mut open, bottom.y - 4.0);
    assert!(open.node("composer-model-tuning").is_some());
    scroll(&mut open, 0.0);
    assert!(open.node("composer-model-tuning").is_none());
    assert!(open.node("composer-model-menu").is_some());

    let first = crate::composer::model_hover::ModelTarget {
        id: "gpt-oss-120b-medium".into(),
        ..argon()
    };
    open.act(ComposerAction::ShowModelOptions(first.clone()));
    open.drawn_card(1.0);
    open.act(ComposerAction::SelectPane(Some(
        crate::composer::picker::Axis::Thinking,
    )));
    assert!(open.node("composer-tuning-choices").is_some());
    let behind_bar =
        open.rect(&first.row_key()).bottom() - open.rect("composer-engine-antigravity").bottom();
    scroll(&mut open, behind_bar);
    assert!(open.node("composer-model-tuning").is_none());
    assert!(open.node("composer-tuning-choices").is_none());
    assert!(open.owner.controller.borrow().picker.axis.is_none());
}

#[test]
fn a_new_threads_draft_follows_the_user_to_another_computer_and_project() {
    use crate::composer::{
        controller::{ComposerTarget, SendRefusal},
        draft_body::DraftPath,
        persistence::DraftSessions,
        shelf::DraftKeeper,
    };

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let (wsl, _wsl_forge) = connect_host(&mut core, "wsl", "WSL");
    let (mac, _mac_forge) = connect_host(&mut core, "mac", "Mac mini");
    let target = |host: &editor_core::HostId, project: Option<&str>| ComposerTarget::NewThread {
        host: host.clone(),
        project: project.map(artisan_api::ProjectId::from),
    };
    let mut sessions = DraftSessions::open(directory.path(), DraftKeeper::ThisComputer);
    let owner =
        super::ComposerOwner::new(&core, &mut sessions, target(&wsl, None), Rc::new(|_| {}));
    {
        let mut composer = owner.controller.borrow_mut();
        composer.editor.borrow_mut().set_text("carry me over");
        composer.editor.borrow_mut().set_selection(5..5, false);
        composer.link_path(
            wsl.clone(),
            DraftPath::try_from(std::path::PathBuf::from("/home/me/notes.md")).unwrap(),
            false,
        );
        composer.config = Some(artisan_api::EngineConfig::new(artisan_api::EngineId::Codex));
        composer.edited();
    }

    owner.set_target(&core, &mut sessions, target(&wsl, Some("other-project")));
    assert_eq!(
        owner.controller.borrow().editor.borrow().text(),
        "carry me over"
    );
    owner.set_target(&core, &mut sessions, target(&mac, None));
    {
        let mut composer = owner.controller.borrow_mut();
        assert_eq!(composer.editor.borrow().text(), "carry me over");
        assert_eq!(composer.editor.borrow().selection(), 5..5);
        assert_eq!(
            composer.send(core.host(&mac).unwrap()).map(drop),
            Err(SendRefusal::FileElsewhere),
            "a file on the first computer is never sent as if it were on the second"
        );
    }
    assert!(
        sessions
            .unfinished(owner.controller.borrow().draft())
            .is_empty()
    );
}

#[test]
fn stashing_empties_the_composer_and_lists_the_draft() {
    use crate::composer::{
        controller::ComposerTarget, persistence::DraftSessions, shelf::DraftKeeper,
    };

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let (wsl, _forge) = connect_host(&mut core, "wsl", "WSL");
    let mut sessions = DraftSessions::open(directory.path(), DraftKeeper::ThisComputer);
    let mut owner = super::ComposerOwner::new(
        &core,
        &mut sessions,
        ComposerTarget::NewThread {
            host: wsl,
            project: None,
        },
        Rc::new(|_| {}),
    );
    assert!(!owner.stash(&core, &mut sessions), "nothing to stash yet");
    {
        let mut composer = owner.controller.borrow_mut();
        composer.editor.borrow_mut().set_text("for later");
        composer.edited();
    }
    let assets = aqua::images::ImageAssets::default();
    owner.drain_async(&mut core, &assets);
    assert!(owner.stash(&core, &mut sessions));
    assert!(
        owner.drain_async(&mut core, &assets).changed,
        "the emptied composer is drawn again"
    );
    let composer = owner.controller.borrow();
    assert_eq!(composer.editor.borrow().text(), "");
    let listed = sessions.unfinished(composer.draft());
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].summary, "for later");
}

#[test]
fn a_queued_message_fetches_and_shows_its_images_instead_of_their_marks() {
    use artisan_api::{BlobHash, Edge, QueuedMessage, SendMessage, Steer};
    use editor_core::host::BlobImages;
    use editor_ui::text::pictures::Pictures;

    let image = BlobHash("paw".into());
    let message = |id: &str, images| {
        QueuedMessage::of(&SendMessage {
            id: ItemId(id.into()),
            text: "[Image 1] Fix the icons".into(),
            images,
            config: None,
            draft: None,
            steer: Steer::Queue,
        })
    };
    let from_older_forge = QueuedMessage {
        image_hashes: Vec::new(),
        ..message("older", vec![image.clone()])
    };
    let mounted = Mounted::new(|dispatch| {
        let load = Rc::clone(&dispatch);
        let pictures = Pictures {
            images: BlobImages::default(),
            edge: Edge::SMALLEST,
            load: Rc::new(move |hash, edge| load(ComposerAction::LoadQueuedImage(hash, edge))),
        };
        super::queue::list(
            &ArtisanTheme::resolved(),
            &[message("pictured", vec![image.clone()]), from_older_forge],
            &crate::composer::queue::Queue::default(),
            &pictures,
            &dispatch,
        )
        .unwrap()
    });
    let said = mounted.said();
    assert!(
        said.iter()
            .any(|text| text.ends_with(" Fix the icons") && !text.contains("[Image 1]"))
    );
    assert!(
        said.iter()
            .any(|text| text == "[Image 1] Fix the icons (1 image)")
    );
    assert!(
        mounted
            .actions
            .borrow()
            .contains(&ComposerAction::LoadQueuedImage(image, Edge::SMALLEST))
    );
}
