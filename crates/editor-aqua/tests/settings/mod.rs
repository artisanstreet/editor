mod account;
mod browser_view;
mod display;
mod licences;

use editor_aqua::settings::{extensions, prompt};

use artisan_api::{GlobalPrompt, McpServer};
use extensions::{ExtensionsForm, ServerFields};
use prompt::PromptForm;

#[test]
fn mcp_validation_and_legacy_transport() {
    let fields = ServerFields {
        name: " server ".into(),
        url: " https://example.com/mcp ".into(),
        headers: "{\"Authorization\":\"token\"}".into(),
        ..ServerFields::default()
    };
    let previous = McpServer {
        sse: true,
        ..McpServer::default()
    };
    let server = fields.parse(Some(&previous)).unwrap();
    assert_eq!(server.name, "server");
    assert_eq!(server.url.as_deref(), Some("https://example.com/mcp"));
    assert!(server.sse);
    let mut invalid = fields;
    invalid.args = "[\"arg\"]".into();
    assert_eq!(
        invalid.parse(None).unwrap_err(),
        "HTTP servers do not take process arguments or environment variables."
    );
}

#[test]
fn mcp_program_is_trimmed_and_blank_programs_are_refused() {
    let fields = ServerFields {
        name: "local".into(),
        command: "  /opt/My Tools/server  ".into(),
        ..ServerFields::default()
    };
    assert_eq!(fields.parse(None).unwrap().command, "/opt/My Tools/server");
    let blank = ServerFields {
        name: "local".into(),
        command: "   ".into(),
        ..ServerFields::default()
    };
    assert_eq!(
        blank.parse(None).unwrap_err(),
        "Specify either a program or an HTTP URL."
    );
}

fn host_target(
    core: &editor_aqua::core::Core,
    id: &editor_aqua::core::HostId,
) -> Option<(String, editor_aqua::core::HostInstance)> {
    core.host(id).map(|host| (id.0.clone(), host.instance()))
}

#[test]
fn mcp_completion_cannot_close_reopened_form() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let host = add_host(&mut core, "host");
    let mut form = ExtensionsForm::default();
    form.sync_host(host_target(&core, &host));
    form.open(None);
    form.fields.name = "first".into();
    form.fields.command = "server".into();
    let request = form.save().unwrap();
    form.open(None);
    form.fields.name = "second".into();
    form.complete(&request, Ok(()));
    assert!(form.editing.is_some());
    assert_eq!(form.fields.name, "second");
}

#[test]
fn switching_hosts_mid_save_keeps_the_mcp_form_and_its_outcome_with_its_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let first = add_host(&mut core, "first-forge");
    let second = add_host(&mut core, "second-forge");
    let mut form = ExtensionsForm::default();
    let save_on_first = |form: &mut ExtensionsForm| {
        form.sync_host(host_target(&core, &first));
        form.open(None);
        form.fields.name = "github".into();
        form.fields.command = "github-mcp".into();
        let request = form.save().unwrap();
        form.sync_host(host_target(&core, &second));
        assert!(form.editing.is_none() && !form.saving);
        request
    };

    let failing = save_on_first(&mut form);
    form.sync_host(host_target(&core, &first));
    assert!(form.saving, "the save on the first Forge is still running");
    assert_eq!(form.fields.name, "github");
    form.sync_host(host_target(&core, &second));
    form.complete(
        &failing,
        Err(editor_aqua::core::Problem::new("Forge refused")),
    );
    assert!(
        form.editing.is_none(),
        "the second Forge's form stays closed"
    );
    form.sync_host(host_target(&core, &first));
    assert!(!form.saving);
    assert!(
        form.editing.is_some(),
        "a failed save leaves its form open to try again"
    );
    assert_eq!(form.fields.command, "github-mcp");

    let saved = save_on_first(&mut form);
    form.complete(&saved, Ok(()));
    form.sync_host(host_target(&core, &first));
    assert!(form.editing.is_none() && !form.saving);
}

#[test]
fn switching_hosts_keeps_a_half_typed_mcp_server() {
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::controller::SettingsController;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let first = add_host(&mut core, "first-forge");
    let second = add_host(&mut core, "second-forge");
    let mut settings = SettingsController::default();
    let open = |core: &mut editor_aqua::core::Core,
                settings: &mut SettingsController,
                host: &editor_aqua::core::HostId| {
        core.navigate(Screen::NewThread {
            host: host.clone(),
            project: None,
        });
        settings.sync(core);
        core.navigate(Screen::Settings(SettingsPage::Extensions));
        settings.sync(core);
    };
    open(&mut core, &mut settings, &first);
    settings.open_mcp(None);
    settings.mcp_editors[0].borrow_mut().set_text("github");
    open(&mut core, &mut settings, &second);
    assert!(settings.extensions.editing.is_none());
    assert_eq!(settings.mcp_editors[0].borrow().text(), "");
    open(&mut core, &mut settings, &first);
    assert!(settings.extensions.editing.is_some());
    assert_eq!(settings.mcp_editors[0].borrow().text(), "github");
}

#[test]
fn prompt_save_preserves_newer_draft_and_rejects_old_host() {
    let mut form = PromptForm::default();
    assert!(form.sync_host(Some("a".into())));
    let initial = GlobalPrompt {
        version: 1,
        text: "old".into(),
        ..GlobalPrompt::default()
    };
    assert_eq!(form.load(&initial, "", false).as_deref(), Some("old"));
    form.changed();
    let request = form.save("first").unwrap();
    form.changed();
    let saved = GlobalPrompt {
        version: 2,
        text: "first".into(),
        ..GlobalPrompt::default()
    };
    assert_eq!(
        form.complete(&request, Ok((2, Some(saved))), "first second"),
        None
    );
    assert_eq!(form.saved, "first");
    assert_eq!(form.status("first second"), "Unsaved changes");
    let request = form.save("first second").unwrap();
    form.sync_host(Some("b".into()));
    form.error = Some(editor_aqua::core::Problem::new("host b"));
    form.complete(
        &request,
        Err(editor_aqua::core::Problem::new("old failure")),
        "",
    );
    assert_eq!(
        form.error
            .as_ref()
            .map(editor_aqua::core::Problem::headline),
        Some("host b")
    );
}

#[test]
fn second_factor_distinguishes_six_ascii_digits() {
    use editor_aqua::core::account::SecondFactor;
    assert_eq!(
        SecondFactor::parse(" 123456 "),
        Some(SecondFactor::Authenticator("123456".into()))
    );
    assert_eq!(
        SecondFactor::parse("１２３４５６"),
        Some(SecondFactor::Recovery("１２３４５６".into()))
    );
    assert_eq!(SecondFactor::parse("  "), None);
}

#[test]
fn delayed_setting_failure_does_not_rollback_replaced_host() {
    use axum::http::StatusCode;
    use editor_aqua::settings::controller::SettingsController;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let forge = stub_forge();
    let config = test_support::editor::core::stub_host("same-host", "Test Forge", &forge);
    let mut core = test_support::editor::core::test_core(dir.path());
    connect_live(&mut core, &config);
    let original = core.host(&config.id).unwrap().instance();
    let host = core.host_mut(&config.id).unwrap();
    host.settings.replace(
        serde_json::Map::from_iter([
            ("suggestions".to_owned(), json!(false)),
            ("summary_titles".to_owned(), json!(false)),
        ]),
        2,
    );
    let mut settings = SettingsController::default();
    for key in ["suggestions", "summary_titles"] {
        settings.set_host_setting_for(&mut core, config.id.clone(), original, key, json!(true));
    }
    let request = forge.take("PUT", "/settings/suggestions");
    let removed_request = forge.take("PUT", "/settings/summary_titles");
    core.remove_host(&config.id).unwrap();
    assert!(core.host_if_instance(&config.id, original).is_none());
    removed_request.fail(StatusCode::SERVICE_UNAVAILABLE, "internal", "late failure");
    drain_settings(&mut settings, &mut core, "the removed host's late failure");
    assert!(core.host(&config.id).is_none());
    connect_live(&mut core, &config);
    let host = core.host_mut(&config.id).unwrap();
    assert_ne!(host.instance(), original);
    host.settings.replace(
        serde_json::Map::from_iter([("suggestions".to_owned(), json!("replacement"))]),
        1,
    );
    settings.set_host_setting_for(
        &mut core,
        config.id.clone(),
        original,
        "suggestions",
        json!(true),
    );
    assert_eq!(
        core.host(&config.id).unwrap().setting("suggestions"),
        Some(&json!("replacement"))
    );
    request.fail(StatusCode::SERVICE_UNAVAILABLE, "internal", "late failure");
    drain_settings(&mut settings, &mut core, "the replaced host's late failure");
    assert_eq!(
        core.host(&config.id).unwrap().setting("suggestions"),
        Some(&json!("replacement"))
    );
}

fn stub_forge() -> test_support::editor::forge::StubForge {
    editor_aqua::core::runtime::runtime().block_on(test_support::editor::forge::StubForge::serve(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    ))
}

fn connect_live(core: &mut editor_aqua::core::Core, config: &editor_aqua::core::HostConfig) {
    test_support::editor::core::connect(core, config);
    test_support::wait::wait_until(
        "the stub Forge to go live",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            core.host(&config.id)
                .is_some_and(editor_aqua::core::HostData::is_live)
        },
    );
}

fn drain_settings(
    settings: &mut editor_aqua::settings::controller::SettingsController,
    core: &mut editor_aqua::core::Core,
    what: &str,
) {
    test_support::wait::wait_until(what, std::time::Duration::from_secs(10), || {
        settings.drain(core)
    });
}

#[test]
fn engine_login_code_requires_text_and_clears_only_on_submission() {
    use artisan_api::EngineId;
    use editor_aqua::settings::engines::EnginesForm;
    let mut form = EnginesForm::default();
    form.sync_host(Some("forge".into()));
    form.prepare(EngineId::Claude);
    let editor = std::rc::Rc::clone(form.login_codes.get(&EngineId::Claude).unwrap());
    editor.borrow_mut().set_text("   ");
    assert!(form.login_code(EngineId::Claude).is_none());
    assert_eq!(editor.borrow().text(), "   ");
    assert_eq!(
        form.errors
            .get(&EngineId::Claude)
            .map(editor_aqua::core::Problem::headline),
        Some("Paste the code the sign-in page showed you first.")
    );
    editor.borrow_mut().set_text("  code-value  ");
    assert_eq!(
        form.login_code(EngineId::Claude).as_deref(),
        Some("code-value")
    );
    assert_eq!(editor.borrow().text(), "");
}

#[test]
fn dispatch_reports_visible_changes_without_blocking_side_effects() {
    use editor_aqua::settings::{
        controller::SettingsController,
        view::{ViewAction, dispatch},
    };
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let mut settings = SettingsController::default();
    assert!(!dispatch(&mut settings, &mut core, ViewAction::McpCancel));
    assert!(!dispatch(
        &mut settings,
        &mut core,
        ViewAction::OpenUrl("https://example.com".into())
    ));
    assert!(!dispatch(
        &mut settings,
        &mut core,
        ViewAction::SetNotifications(true)
    ));
    assert_eq!(core.settings().get("notifications"), Some(&json!(true)));
    assert!(dispatch(
        &mut settings,
        &mut core,
        ViewAction::SetNotifications(false)
    ));
    assert!(!dispatch(
        &mut settings,
        &mut core,
        ViewAction::SetNotifications(false)
    ));
    assert!(dispatch(
        &mut settings,
        &mut core,
        ViewAction::FontMenu(true)
    ));
    assert!(!dispatch(
        &mut settings,
        &mut core,
        ViewAction::FontMenu(true)
    ));
    assert!(dispatch(
        &mut settings,
        &mut core,
        ViewAction::FontMenu(false)
    ));
    settings.prompt.loaded = true;
    settings.prompt_editor.borrow_mut().set_text("first");
    assert!(dispatch(
        &mut settings,
        &mut core,
        ViewAction::PromptChanged
    ));
    settings.prompt_editor.borrow_mut().set_text("first second");
    assert!(!dispatch(
        &mut settings,
        &mut core,
        ViewAction::PromptChanged
    ));
    assert!(dispatch(
        &mut settings,
        &mut core,
        ViewAction::PromptPresentationChanged
    ));
}

#[test]
fn every_settings_page_shows_content_without_a_host() {
    use artisan_api::EngineId;
    use editor_aqua::core::{Screen, SettingsPage, SettingsSection};
    use editor_aqua::settings::{about::BuildInfo, controller::SettingsController, view::build};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::rc::Rc;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let controller = SettingsController::default();
    let mut pages = vec![
        SettingsPage::General,
        SettingsPage::Hosts,
        SettingsPage::About,
        SettingsPage::Threads,
        SettingsPage::GlobalPrompt,
        SettingsPage::Extensions,
        SettingsPage::Account,
    ];
    for engine in EngineId::ALL {
        pages.push(SettingsPage::Engine(engine));
        pages.extend(
            SettingsPage::Engine(engine)
                .sections()
                .into_iter()
                .map(SettingsPage::Section),
        );
    }
    for parent in [
        SettingsPage::General,
        SettingsPage::Threads,
        SettingsPage::Extensions,
    ] {
        pages.extend(parent.sections().into_iter().map(SettingsPage::Section));
    }
    assert!(pages.contains(&SettingsPage::Section(SettingsSection::Appearance)));
    for page in pages {
        core.navigate(Screen::Settings(page));
        assert_eq!(core.screen(), &Screen::Settings(page));
        let texts = page_texts(build(
            &controller,
            &core,
            &ArtisanTheme::resolved(),
            &BuildInfo::default(),
            aqua_core::Size::new(900.0, 700.0),
            true,
            Rc::new(|_| {}),
        ));
        assert!(
            texts.iter().any(|text| !text.trim().is_empty()),
            "{page:?} renders an empty body"
        );
    }
}

fn page_texts(element: aqua_ui::element::Element) -> Vec<String> {
    use aqua::UiApp;
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::tree::NodeKind;
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    let mut element = Some(element);
    app.mount(move |_| element.take().expect("the element mounts once"))
        .expect("the test view mounts");
    app.set_viewport(900.0, 700.0, 1.0);
    app.build_frame().expect("the test frame builds");
    let tree = app.tree();
    let mut pending = vec![tree.root().expect("the mounted tree has a root")];
    let mut texts = Vec::new();
    while let Some(id) = pending.pop() {
        let Some(node) = tree.get(id) else { continue };
        if let NodeKind::Text(content) = &node.kind {
            texts.push(content.text().to_owned());
        }
        pending.extend(node.children.iter().copied());
    }
    texts
}

#[test]
fn host_bound_pages_show_their_content_once_a_host_is_connected() {
    use artisan_api::EngineId;
    use artisan_api::tls::{Identity, fingerprint};
    use editor_aqua::core::{
        Core, ForgeClient, HostConfig, HostId, HostKind, Screen, SettingsPage,
    };
    use editor_aqua::settings::{about::BuildInfo, controller::SettingsController, view::build};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::rc::Rc;

    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let controller = SettingsController::default();
    let identity = Identity::generate("settings-with-host").unwrap();
    let fingerprint = fingerprint(identity.certificate_der().unwrap().as_ref());
    let config = HostConfig {
        id: HostId("with-host".into()),
        name: "Desk Forge".into(),
        address: "127.0.0.1:1".into(),
        fingerprint: fingerprint.clone(),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &fingerprint, &identity).unwrap();
    let render = |core: &mut Core, page: SettingsPage| {
        core.navigate(Screen::Settings(page));
        page_texts(build(
            &controller,
            core,
            &ArtisanTheme::resolved(),
            &BuildInfo::default(),
            aqua_core::Size::new(900.0, 700.0),
            true,
            Rc::new(|_| {}),
        ))
    };
    let host_pages = [
        SettingsPage::Threads,
        SettingsPage::Extensions,
        SettingsPage::Engine(EngineId::ALL[0]),
    ];
    for page in host_pages {
        let texts = render(&mut core, page);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("Connect a computer first")),
            "{page:?} without a host"
        );
    }
    test_support::editor::core::connect_client(&mut core, &config, client);
    for (page, expected) in [
        (SettingsPage::Threads, "Continue after a restart"),
        (SettingsPage::Extensions, "MCP servers"),
        (
            SettingsPage::Engine(EngineId::ALL[0]),
            "Waiting for the Forge to connect…",
        ),
    ] {
        let texts = render(&mut core, page);
        assert!(
            texts.iter().any(|text| text.contains(expected)),
            "{page:?} is missing {expected:?}: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text.contains("Connect a computer first")),
            "{page:?} with a host"
        );
    }
    let hosts = render(&mut core, SettingsPage::Hosts);
    assert!(hosts.iter().any(|text| text == "Desk Forge"));
}

#[test]
fn a_settings_field_takes_focus_far_from_its_short_placeholder() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
    use aqua_ui::tree::NodeKind;
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::controller::SettingsController;

    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let host = add_host(&mut core, "field-forge");
    let mut controller = SettingsController::default();
    core.navigate(Screen::NewThread {
        host,
        project: None,
    });
    controller.sync(&mut core);
    core.navigate(Screen::Settings(SettingsPage::Extensions));
    controller.sync(&mut core);
    controller.open_mcp(None);
    let mut app = render_settings(&controller, &core, std::rc::Rc::new(|_| {}));
    let program = test_support::editor::ui::node_with_key(&app, "settings-mcp-field-1");
    let mut pending = vec![program];
    let mut field = None;
    while let (Some(id), None) = (pending.pop(), field) {
        let node = app.tree().get(id).unwrap();
        if matches!(&node.kind, NodeKind::Text(text) if text.is_editable()) {
            field = Some(id);
        }
        pending.extend(node.children.iter().copied());
    }
    let field = field.expect("the form has a field");
    let bounds = app.tree().visual_rect(field).unwrap();
    let press = |buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(bounds.x + 200.0, bounds.y + bounds.h / 2.0),
        buttons,
    };
    app.handle_input(&InputEvent::PointerDown(press(1), PointerButton::Primary));
    app.handle_input(&InputEvent::PointerUp(press(0), PointerButton::Primary));
    assert_eq!(app.tree().focused(), Some(field));
}

fn logical_rects(element: aqua_ui::element::Element, scale: f32) -> Vec<(String, [f32; 4])> {
    use aqua::UiApp;
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::tree::NodeKind;
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, SharedRuns::new());
    let mut element = Some(element);
    app.mount(move |_| element.take().expect("the element mounts once"))
        .expect("the test view mounts");
    app.tree_mut().set_layout_pixel_scale(Some(scale));
    app.set_viewport(900.0, 700.0, scale);
    app.build_frame().expect("the test frame builds");
    let tree = app.tree();
    let mut pending = vec![tree.root().expect("the mounted tree has a root")];
    let mut rects = Vec::new();
    while let Some(id) = pending.pop() {
        let Some(node) = tree.get(id) else { continue };
        if let (NodeKind::Text(content), Some(rect)) = (&node.kind, tree.rect(id)) {
            rects.push((content.text().to_owned(), [rect.x, rect.y, rect.w, rect.h]));
        }
        pending.extend(node.children.iter().copied());
    }
    rects.sort_by(|a, b| a.0.cmp(&b.0).then(a.1[1].total_cmp(&b.1[1])));
    rects
}

#[test]
fn settings_pages_keep_their_layout_at_fractional_and_double_scale() {
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{about::BuildInfo, controller::SettingsController, view::build};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::rc::Rc;

    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let controller = SettingsController::default();
    for page in [
        SettingsPage::General,
        SettingsPage::Hosts,
        SettingsPage::About,
        SettingsPage::Account,
    ] {
        core.navigate(Screen::Settings(page));
        let at = |scale: f32| {
            logical_rects(
                build(
                    &controller,
                    &core,
                    &ArtisanTheme::resolved(),
                    &BuildInfo::default(),
                    aqua_core::Size::new(900.0, 700.0),
                    true,
                    Rc::new(|_| {}),
                ),
                scale,
            )
        };
        let unit = at(1.0);
        assert!(!unit.is_empty(), "{page:?} has no text");
        for (scale, position, size) in [(1.5, 6.0, 2.0), (2.0, 0.5, 0.5)] {
            let scaled = at(scale);
            assert_eq!(unit.len(), scaled.len(), "{page:?} text count at {scale}");
            for (expected, actual) in unit.iter().zip(&scaled) {
                assert_eq!(expected.0, actual.0);
                for (axis, (left, right)) in expected.1.iter().zip(actual.1).enumerate() {
                    let rounding = if axis < 2 { position } else { size };
                    assert!(
                        (left - right).abs() <= rounding,
                        "{page:?} {:?} axis {axis}: {left} at 1x, {right} at {scale}x",
                        expected.0,
                    );
                }
            }
        }
    }
}

fn add_host(core: &mut editor_aqua::core::Core, id: &str) -> editor_aqua::core::HostId {
    use artisan_api::tls::{Identity, fingerprint};
    use editor_aqua::core::{ForgeClient, HostConfig, HostId, HostKind};
    let identity = Identity::generate("settings-host").expect("a test identity generates");
    let fingerprint = fingerprint(
        identity
            .certificate_der()
            .expect("the test identity encodes its certificate")
            .as_ref(),
    );
    let config = HostConfig {
        id: HostId(id.into()),
        name: id.into(),
        address: "127.0.0.1:1".into(),
        fingerprint: fingerprint.clone(),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &fingerprint, &identity)
        .expect("the test Forge client builds");
    test_support::editor::core::connect_client(core, &config, client);
    config.id
}

fn retention_target(
    core: &mut editor_aqua::core::Core,
) -> editor_aqua::settings::preferences::SettingKey {
    let id = add_host(core, "writes-host");
    editor_aqua::settings::preferences::SettingKey {
        instance: core
            .host(&id)
            .expect("the test host is configured")
            .instance(),
        host: id,
        key: artisan_api::THREAD_RETENTION_DAYS_KEY,
    }
}

fn offline(
    target: &editor_aqua::settings::preferences::SettingKey,
) -> Result<
    editor_aqua::core::client::SettingAck,
    editor_aqua::settings::preferences::SaveSettingError,
> {
    Err(editor_aqua::settings::preferences::SaveSettingError::Send {
        host: target.host.clone(),
        key: target.key,
        source: test_support::editor::forge::inconsistent(
            &format!("/settings/{}", target.key),
            "offline",
        ),
    })
}

const fn saved(revision: u64) -> editor_aqua::core::client::SettingAck {
    editor_aqua::core::client::SettingAck::Revision(revision)
}

#[test]
fn an_older_failed_setting_never_rolls_back_a_newer_choice() {
    use editor_aqua::settings::preferences::SettingWrites;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let target = retention_target(&mut core);
    let key = target.key;
    let host = core.host_mut(&target.host).unwrap();
    host.settings
        .replace(serde_json::Map::from_iter([(key.to_owned(), json!(90))]), 1);
    let mut writes = SettingWrites::default();

    let seven = writes
        .begin(host, target.clone(), json!(7))
        .expect("the first choice is sent");
    assert!(
        writes.begin(host, target.clone(), json!(14)).is_none(),
        "a second choice waits for the first to finish"
    );
    let fourteen = writes
        .complete(Some(host), &seven, offline(&target))
        .expect("the newer choice is sent after the older one finishes");
    assert_eq!(host.setting(key), Some(&json!(14)));
    assert!(
        writes
            .complete(Some(host), &fourteen, Ok(saved(3)))
            .is_none()
    );
    assert_eq!(host.setting(key), Some(&json!(14)));

    let thirty = writes.begin(host, target.clone(), json!(30)).expect("sent");
    assert!(
        writes
            .complete(Some(host), &thirty, offline(&target))
            .is_none()
    );
    assert_eq!(
        host.setting(key),
        Some(&json!(14)),
        "a failure restores the last value Forge accepted"
    );

    let sixty = writes.begin(host, target.clone(), json!(60)).expect("sent");
    host.settings
        .replace(serde_json::Map::from_iter([(key.to_owned(), json!(45))]), 5);
    assert!(
        writes
            .complete(Some(host), &sixty, offline(&target))
            .is_none()
    );
    assert_eq!(
        host.setting(key),
        Some(&json!(45)),
        "a failure never overwrites a value Forge reported since"
    );
}

#[test]
fn a_refused_last_choice_falls_back_to_the_earlier_choice_forge_accepted() {
    use editor_aqua::settings::preferences::SettingWrites;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let target = retention_target(&mut core);
    let key = target.key;
    let host = core.host_mut(&target.host).unwrap();
    host.settings
        .replace(serde_json::Map::from_iter([(key.to_owned(), json!(90))]), 1);
    let mut writes = SettingWrites::default();
    let seven = writes
        .begin(host, target.clone(), json!(7))
        .expect("the first choice is sent");
    assert!(writes.begin(host, target.clone(), json!(14)).is_none());
    let fourteen = writes
        .complete(Some(host), &seven, Ok(saved(3)))
        .expect("the newer choice is sent once the first is saved");
    assert_eq!(host.setting(key), Some(&json!(14)));
    assert!(
        writes
            .complete(Some(host), &fourteen, offline(&target))
            .is_none()
    );
    assert_eq!(
        host.setting(key),
        Some(&json!(7)),
        "the refused choice falls back to the one Forge accepted, though its echo has not arrived"
    );
}

#[test]
fn a_save_answered_after_a_newer_change_elsewhere_never_hides_that_change() {
    use editor_aqua::settings::preferences::SettingWrites;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let target = retention_target(&mut core);
    let key = target.key;
    let host = core.host_mut(&target.host).unwrap();
    host.settings
        .replace(serde_json::Map::from_iter([(key.to_owned(), json!(90))]), 1);
    let mut writes = SettingWrites::default();
    let seven = writes
        .begin(host, target.clone(), json!(7))
        .expect("the first choice is sent");
    assert!(writes.begin(host, target.clone(), json!(14)).is_none());
    host.settings.replace(
        serde_json::Map::from_iter([(key.to_owned(), json!(30))]),
        11,
    );
    let fourteen = writes
        .complete(Some(host), &seven, Ok(saved(10)))
        .expect("the newer choice is sent once the first is saved");
    assert!(
        writes
            .complete(Some(host), &fourteen, offline(&target))
            .is_none()
    );
    assert_eq!(
        host.setting(key),
        Some(&json!(30)),
        "another Editor's later value shows, not our older save Forge answered late"
    );
}

#[test]
fn a_writer_that_goes_away_mid_save_lets_go_of_the_setting() {
    use editor_aqua::settings::controller::SettingsController;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let forge = stub_forge();
    let config = test_support::editor::core::stub_host("gone-writer", "Test Forge", &forge);
    let mut core = test_support::editor::core::test_core(dir.path());
    connect_live(&mut core, &config);
    let instance = core.host(&config.id).unwrap().instance();
    let mut settings = SettingsController::default();
    settings.set_host_setting_for(
        &mut core,
        config.id.clone(),
        instance,
        "suggestions",
        json!(false),
    );
    let _held = forge.take("PUT", "/settings/suggestions");
    assert_eq!(
        core.host(&config.id).unwrap().setting("suggestions"),
        Some(&json!(false))
    );
    drop(settings);
    test_support::wait::wait_until(
        "the setting to be let go once its writer went away",
        std::time::Duration::from_secs(10),
        || {
            core.drain_with(|_, _| {});
            core.host(&config.id)
                .is_some_and(|host| host.setting("suggestions").is_none())
        },
    );
    let mut settings = SettingsController::default();
    settings.set_host_setting_for(
        &mut core,
        config.id.clone(),
        instance,
        "suggestions",
        json!(false),
    );
    assert_eq!(
        core.host(&config.id).unwrap().setting("suggestions"),
        Some(&json!(false)),
        "a new settings page can save the setting again"
    );
}

#[test]
fn switching_hosts_keeps_unsaved_global_instructions() {
    use editor_aqua::core::{Core, Screen, SettingsPage};
    use editor_aqua::settings::controller::SettingsController;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let first = add_host(&mut core, "first-forge");
    let second = add_host(&mut core, "second-forge");
    for (id, text) in [(&first, "first saved"), (&second, "second saved")] {
        core.host_mut(id).unwrap().global_prompt = Some(Arc::new(GlobalPrompt {
            version: 3,
            text: text.into(),
            candidates: Vec::new(),
            engines: Vec::new(),
        }));
    }
    let mut settings = SettingsController::default();
    let open_prompt =
        |core: &mut Core, settings: &mut SettingsController, host: &editor_aqua::core::HostId| {
            core.navigate(Screen::NewThread {
                host: host.clone(),
                project: None,
            });
            settings.sync(core);
            core.navigate(Screen::Settings(SettingsPage::GlobalPrompt));
            settings.sync(core);
        };
    open_prompt(&mut core, &mut settings, &first);
    assert_eq!(settings.prompt_editor.borrow().text(), "first saved");
    settings
        .prompt_editor
        .borrow_mut()
        .set_text("first, edited but not saved");
    settings.prompt.changed();

    open_prompt(&mut core, &mut settings, &second);
    assert_eq!(settings.prompt_editor.borrow().text(), "second saved");

    open_prompt(&mut core, &mut settings, &first);
    assert_eq!(
        settings.prompt_editor.borrow().text(),
        "first, edited but not saved"
    );
    assert_eq!(
        settings
            .prompt
            .status(settings.prompt_editor.borrow().text()),
        "Unsaved changes"
    );
}

#[test]
fn an_mcp_form_that_is_saving_keeps_its_fields_and_cannot_be_dismissed() {
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::controller::SettingsController;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    add_host(&mut core, "mcp-forge");
    core.navigate(Screen::Settings(SettingsPage::Extensions));
    let mut settings = SettingsController::default();
    settings.sync(&mut core);
    settings.open_mcp(None);
    settings.mcp_editors[0].borrow_mut().set_text("github");
    settings.mcp_editors[1].borrow_mut().set_text("github-mcp");
    settings.save_mcp(&core);
    assert!(settings.extensions.saving);
    assert!(
        settings
            .mcp_editors
            .iter()
            .all(|editor| editor.borrow().is_disabled()),
        "typing into a form that is being saved would be thrown away"
    );
    settings.cancel_mcp();
    assert!(
        settings.extensions.editing.is_some(),
        "Cancel cannot hide a save that keeps running"
    );
}

fn silent_host(
    core: &mut editor_aqua::core::Core,
    id: &str,
) -> (std::net::TcpListener, editor_aqua::core::HostId) {
    use artisan_api::tls::{Identity, fingerprint};
    use editor_aqua::core::{ForgeClient, HostConfig, HostId, HostKind};
    let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("the test listener binds");
    let identity = Identity::generate("settings-silent-host").expect("a test identity generates");
    let fingerprint = fingerprint(
        identity
            .certificate_der()
            .expect("the test identity encodes its certificate")
            .as_ref(),
    );
    let config = HostConfig {
        id: HostId(id.into()),
        name: id.into(),
        address: silent
            .local_addr()
            .expect("the test listener has an address")
            .to_string(),
        fingerprint: fingerprint.clone(),
        kind: HostKind::Local,
    };
    let client = ForgeClient::new(&config.address, &fingerprint, &identity)
        .expect("the test Forge client builds");
    test_support::editor::core::connect_client(core, &config, client);
    (silent, config.id)
}

fn render_settings(
    controller: &editor_aqua::settings::controller::SettingsController,
    core: &editor_aqua::core::Core,
    emit: std::rc::Rc<dyn Fn(editor_aqua::settings::view::ViewAction)>,
) -> aqua::UiApp {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::settings::{about::BuildInfo, view::build};
    use editor_aqua::ui::theme::ArtisanTheme;
    let dialog_emit = std::rc::Rc::clone(&emit);
    let view = build(
        controller,
        core,
        &ArtisanTheme::resolved(),
        &BuildInfo::default(),
        aqua_core::Size::new(900.0, 2400.0),
        true,
        emit,
    )
    .with_key(editor_aqua::settings::form_dialog::OWNER);
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).expect("the test view mounts");
    app.set_viewport(900.0, 2400.0, 1.0);
    app.build_frame().expect("the test frame builds");
    let mounting = editor_aqua::settings::form_dialog::FormDialog::default().mount(
        &mut app,
        controller,
        core,
        &ArtisanTheme::resolved(),
        &dialog_emit,
    );
    assert_eq!(
        mounting,
        editor_aqua::settings::form_dialog::Mounting::Settled,
        "the page is laid out before its dialog opens"
    );
    app.build_frame().expect("the test dialog builds");
    app
}

#[test]
fn a_failed_forge_setting_names_the_setting_and_its_cause_and_tries_again() {
    use axum::http::StatusCode;
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{
        controller::SettingsController,
        preferences::SettingKey,
        view::{ViewAction, dispatch},
    };
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let forge = stub_forge();
    let config = test_support::editor::core::stub_host("Desk", "Desk", &forge);
    connect_live(&mut core, &config);
    let id = config.id.clone();
    core.navigate(Screen::Settings(SettingsPage::Threads));
    let mut settings = SettingsController::default();
    settings.sync(&mut core);
    let target = SettingKey {
        instance: core.host(&id).unwrap().instance(),
        host: id.clone(),
        key: "suggestions",
    };
    assert!(dispatch(
        &mut settings,
        &mut core,
        ViewAction::SetHostSetting(id.clone(), target.instance, "suggestions", false)
    ));
    let sent = forge.take("PUT", "/settings/suggestions");
    assert_eq!(sent.json::<serde_json::Value>(), json!(false));
    sent.fail(
        StatusCode::SERVICE_UNAVAILABLE,
        "internal",
        "the host did not answer",
    );
    drain_settings(&mut settings, &mut core, "the failed setting");
    assert_ne!(
        core.host(&id).unwrap().setting("suggestions"),
        Some(&json!(false))
    );
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let mut app = render_settings(
        &settings,
        &core,
        Rc::new(move |action| sink.borrow_mut().push(action)),
    );
    let texts = test_support::editor::ui::painted_texts(&app);
    assert!(
        texts.iter().any(|text| text
            == "Couldn't save “Suggest the next message”. Forge on Desk ran into a problem."),
        "{texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| text.contains("/settings/suggestions") || text.contains("503")),
        "the request and status stay in the details, off the page: {texts:?}"
    );
    test_support::editor::ui::click(&mut app, "settings-retry-suggestions");
    let retry = actions.borrow_mut().pop().unwrap();
    assert!(matches!(&retry, ViewAction::RetryHostSetting(key) if *key == target));
    assert!(dispatch(&mut settings, &mut core, retry));
    assert_eq!(
        core.host(&id).unwrap().setting("suggestions"),
        Some(&json!(false)),
        "Try again sends the choice that failed"
    );
    assert_eq!(
        forge
            .take("PUT", "/settings/suggestions")
            .json::<serde_json::Value>(),
        json!(false),
        "Try again sends the choice that failed"
    );
    let texts = test_support::editor::ui::painted_texts(&render_settings(
        &settings,
        &core,
        Rc::new(|_| {}),
    ));
    assert!(!texts.iter().any(|text| text.starts_with("Couldn't save")));
}

#[test]
fn engine_sign_in_can_be_cancelled_while_busy_and_enter_submits_the_code() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use artisan_api::{EngineId, EngineStatus};
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{
        controller::SettingsController,
        view::{ViewAction, dispatch},
    };
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let (_silent, id) = silent_host(&mut core, "Desk");
    let engine = EngineId::Codex;
    let status: EngineStatus = serde_json::from_value(json!({
        "engine": engine,
        "install": {"state": "installed", "version": "1.0.0", "update": null},
        "sign_in": {"state": "logging_in", "url": null, "code": null, "accepts_code": true},
        "models": [],
        "default_model": null,
        "usage": null,
    }))
    .unwrap();
    core.host_mut(&id).unwrap().engines.insert(engine, status);
    core.navigate(Screen::Settings(SettingsPage::Engine(engine)));
    let mut settings = SettingsController::default();
    settings.sync(&mut core);
    settings.engines.busy.insert(engine);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let emit: Rc<dyn Fn(ViewAction)> = Rc::new(move |action| sink.borrow_mut().push(action));
    let mut app = render_settings(&settings, &core, Rc::clone(&emit));
    test_support::editor::ui::click(&mut app, &format!("settings-engine-cancel-login-{engine}"));
    for action in actions.borrow_mut().drain(..) {
        dispatch(&mut settings, &mut core, action);
    }
    assert!(settings.engines.cancelling.contains(&engine));
    assert!(
        !test_support::editor::ui::painted_texts(&render_settings(
            &settings,
            &core,
            Rc::clone(&emit),
        ))
        .iter()
        .any(|text| text == "Add an account")
    );

    settings.engines.cancelling.remove(&engine);
    settings.engines.busy.remove(&engine);
    settings
        .engines
        .login_codes
        .get(&engine)
        .unwrap()
        .borrow_mut()
        .set_text("abc-123");
    let mut app = render_settings(&settings, &core, emit);
    assert!(app.focus_key(format!("settings-engine-login-code-{engine}").as_str()));
    let enter = KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    let submitted: Vec<_> = actions.borrow_mut().drain(..).collect();
    assert!(
        submitted.iter().any(
            |action| matches!(action, ViewAction::EngineCode(submitted) if *submitted == engine)
        ),
        "{submitted:?}"
    );
    for action in submitted {
        dispatch(&mut settings, &mut core, action);
    }
    assert!(settings.engines.busy.contains(&engine));
    assert_eq!(
        settings
            .engines
            .login_codes
            .get(&engine)
            .unwrap()
            .borrow()
            .text(),
        ""
    );
}

#[test]
fn adding_an_account_stays_in_its_dialog_until_it_finishes_or_is_closed() {
    use artisan_api::{EngineId, EngineStatus};
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{
        controller::SettingsController,
        view::{ViewAction, dispatch},
    };
    use editor_aqua::ui::dialog::DialogDismissReason;
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let (_silent, id) = silent_host(&mut core, "Desk");
    let engine = EngineId::Claude;
    let url = "https://claude.ai/oauth/authorize?state=abc";
    let status: EngineStatus = serde_json::from_value(json!({
        "engine": engine,
        "install": {"state": "installed", "version": "1.0.0"},
        "sign_in": {"state": "signed_in", "account": "sam@example.com"},
        "accounts": [{
            "id": "second",
            "sign_in": {"state": "logging_in", "url": url, "accepts_code": true},
        }],
        "models": [],
    }))
    .unwrap();
    core.host_mut(&id).unwrap().engines.insert(engine, status);
    core.navigate(Screen::Settings(SettingsPage::Engine(engine)));
    let mut settings = SettingsController::default();
    settings.sync(&mut core);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let mut app = render_settings(
        &settings,
        &core,
        Rc::new(move |action| sink.borrow_mut().push(action)),
    );
    let texts = test_support::editor::ui::painted_texts(&app);
    assert_eq!(
        texts.iter().filter(|text| *text == "Active").count(),
        1,
        "{texts:?}"
    );
    test_support::editor::ui::click(&mut app, &format!("settings-engine-copy-link-{engine}"));
    test_support::editor::ui::click(&mut app, &format!("settings-engine-open-{engine}"));
    let sent: Vec<_> = actions.borrow_mut().drain(..).collect();
    assert!(
        matches!(
            sent.as_slice(),
            [ViewAction::CopyText(copied), ViewAction::OpenUrl(opened)]
                if copied == url && opened == url
        ),
        "{sent:?}"
    );

    dispatch(
        &mut settings,
        &mut core,
        ViewAction::DismissEngineAccount(engine, DialogDismissReason::Backdrop),
    );
    let emit: Rc<dyn Fn(ViewAction)> = Rc::new(|_| {});
    let shown = |settings: &SettingsController, core: &editor_aqua::core::Core| {
        test_support::editor::ui::painted_texts(&render_settings(settings, core, Rc::clone(&emit)))
            .iter()
            .any(|text| text == "Add an account")
    };
    assert!(
        shown(&settings, &core),
        "a stray press beside the dialog keeps the sign-in"
    );
    dispatch(
        &mut settings,
        &mut core,
        ViewAction::DismissEngineAccount(engine, DialogDismissReason::CloseButton),
    );
    assert!(settings.engines.cancelling.contains(&engine));
    assert!(!shown(&settings, &core), "closing the dialog cancels it");
}

#[test]
fn an_mcp_sign_in_that_is_still_opening_can_be_cancelled() {
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{controller::SettingsController, view::dispatch};
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let (_silent, id) = silent_host(&mut core, "Desk");
    core.host_mut(&id).unwrap().settings.replace(
        serde_json::Map::from_iter([(
            "mcp_servers".to_owned(),
            json!([{"name": "linear", "url": "https://mcp.linear.app/mcp"}]),
        )]),
        1,
    );
    core.navigate(Screen::Settings(SettingsPage::Extensions));
    let mut settings = SettingsController::default();
    settings.sync(&mut core);
    let _started = core.start_mcp_sign_in(&id, "linear", false);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let mut app = render_settings(
        &settings,
        &core,
        Rc::new(move |action| sink.borrow_mut().push(action)),
    );
    let texts = test_support::editor::ui::painted_texts(&app);
    assert!(texts.iter().any(|text| text == "Opening…"), "{texts:?}");
    test_support::editor::ui::click(&mut app, "mcp-cancel-sign-in-linear");
    for action in actions.borrow_mut().drain(..) {
        dispatch(&mut settings, &mut core, action);
    }
    assert!(core.mcp_sign_in(&id, "linear").is_none());
}

#[test]
fn signed_in_account_page_opens_the_terms_and_privacy_policy() {
    use editor_aqua::core::{AccountLink, Screen, SettingsPage};
    use editor_aqua::settings::{
        about::BuildInfo,
        controller::SettingsController,
        view::{ViewAction, build},
    };
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::{cell::RefCell, rc::Rc};
    use test_support::editor::ui::{click, mounted};
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    assert!(core.account().profile().is_some());
    core.navigate(Screen::Settings(SettingsPage::Account));
    let controller = SettingsController::default();
    let opened = Rc::new(RefCell::new(Vec::new()));
    for (key, link) in [
        ("account-terms", AccountLink::Terms),
        ("account-privacy", AccountLink::Privacy),
    ] {
        let sink = Rc::clone(&opened);
        let page = build(
            &controller,
            &core,
            &ArtisanTheme::resolved(),
            &BuildInfo::default(),
            aqua_core::Size::new(900.0, 3000.0),
            true,
            Rc::new(move |action| {
                if let ViewAction::OpenUrl(url) = action {
                    sink.borrow_mut().push(url);
                }
            }),
        );
        let mut app = mounted(900.0, 3000.0, page);
        click(&mut app, key);
        assert_eq!(opened.borrow_mut().pop(), Some(link.url()), "{key}");
    }
}

#[test]
fn settings_pages_expose_their_title_and_sections_as_headings() {
    use aqua::UiApp;
    use aqua_core::Role;
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{about::BuildInfo, controller::SettingsController, view::build};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::rc::Rc;

    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let controller = SettingsController::default();
    let mut headings = |page: SettingsPage| {
        core.navigate(Screen::Settings(page));
        let mut element = Some(build(
            &controller,
            &core,
            &ArtisanTheme::resolved(),
            &BuildInfo::default(),
            aqua_core::Size::new(900.0, 2000.0),
            true,
            Rc::new(|_| {}),
        ));
        let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.mount(move |_| element.take().expect("the page mounts once"))
            .expect("the settings page mounts");
        app.set_viewport(900.0, 2000.0, 1.0);
        app.build_frame().expect("the settings page lays out");
        app.tree()
            .emit_semantics()
            .into_iter()
            .filter_map(|node| {
                let Role::Heading(level) = node.role else {
                    return None;
                };
                Some((level, node.label))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        headings(SettingsPage::General),
        [
            (2, "Appearance".to_owned()),
            (2, "Interface & Models".to_owned()),
            (2, "Performance".to_owned()),
        ]
    );
    for (page, title) in [
        (SettingsPage::About, "Build"),
        (SettingsPage::Account, "Profile"),
        (SettingsPage::Hosts, "Computers"),
    ] {
        assert!(headings(page).contains(&(2, title.to_owned())));
    }
}

#[test]
fn general_settings_change_scaling_and_toggle_higher_contrast() {
    use editor_aqua::core::{Screen, SettingsPage};
    use editor_aqua::settings::{
        about::BuildInfo,
        controller::SettingsController,
        view::{ViewAction, build, dispatch, zoom_menu},
    };
    use editor_aqua::ui::preferences::{Preferences, SystemAccess};
    use editor_aqua::ui::theme::Contrast;
    use std::{cell::RefCell, rc::Rc};
    use test_support::editor::ui::{click, click_text, mounted};
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    core.navigate(Screen::Settings(SettingsPage::General));
    let mut settings = SettingsController::default();
    let system = SystemAccess {
        reduced_motion: false,
        text_scale: 1.25,
        ..SystemAccess::default()
    };
    let mut choose = |scaling: &str| {
        let actions = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&actions);
        let emit: Rc<dyn Fn(ViewAction)> = Rc::new(move |action| sink.borrow_mut().push(action));
        let theme = Preferences::from_core(&core, system).theme();
        let (menu, _) = zoom_menu(&settings, &core, &theme, Rc::clone(&emit)).into_parts();
        click_text(&mut mounted(400.0, 600.0, menu), scaling);
        let page = build(
            &settings,
            &core,
            &theme,
            &BuildInfo::default(),
            aqua_core::Size::new(900.0, 900.0),
            true,
            emit,
        );
        click(&mut mounted(900.0, 900.0, page), "settings-higher-contrast");
        for action in actions.take() {
            assert!(matches!(
                action,
                ViewAction::SetZoom(_) | ViewAction::SetHighContrast(_) | ViewAction::ZoomMenu(_)
            ));
            dispatch(&mut settings, &mut core, action);
        }
        let preferences = Preferences::from_core(&core, system);
        (preferences.zoom.percent(), preferences.theme())
    };
    let (zoom, chosen) = choose("110%");
    assert_eq!(zoom, 110);
    assert!(
        (chosen.typography.scale - 1.25).abs() < f32::EPSILON,
        "scaling zooms the window, so the text keeps the system's text size"
    );
    assert_eq!(chosen.colors.contrast, Contrast::High);
    let (zoom, disabled) = choose("75%");
    assert_eq!(zoom, 75);
    assert_eq!(disabled.colors.contrast, Contrast::Standard);
}

#[test]
fn a_forge_that_answers_a_save_without_a_revision_still_keeps_the_saved_value() {
    use artisan_api::Event;
    use editor_aqua::core::HostSwitch;
    use editor_aqua::settings::controller::SettingsController;
    use serde_json::json;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    let mut settings = SettingsController::default();
    let host = stubbed.host.clone();
    let instance = stubbed.host().instance();
    let key = HostSwitch::Suggestions.key();
    let suggestions =
        |stubbed: &StubbedHost| stubbed.host().settings.switch(HostSwitch::Suggestions);

    settings.set_host_setting_for(&mut stubbed.core, host, instance, key, json!(false));
    stubbed
        .take("PUT", &format!("/settings/{key}"))
        .no_content();
    test_support::wait::wait_until(
        "the save to be answered",
        std::time::Duration::from_secs(10),
        || {
            stubbed.core.drain_with(|_, _| {});
            settings.drain(&mut stubbed.core)
        },
    );
    assert!(
        !suggestions(&stubbed),
        "an older Forge's empty answer reads as a save, not as a failure"
    );
    stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(false),
    });
    stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(true),
    });
    stubbed.apply_published();
    assert!(
        suggestions(&stubbed),
        "a change Forge streams after the save shows"
    );
}

#[test]
fn an_older_forge_answering_late_never_hides_a_change_made_elsewhere() {
    use artisan_api::Event;
    use editor_aqua::core::HostSwitch;
    use editor_aqua::settings::controller::SettingsController;
    use serde_json::json;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    let mut settings = SettingsController::default();
    let host = stubbed.host.clone();
    let instance = stubbed.host().instance();
    let key = HostSwitch::Suggestions.key();
    let suggestions =
        |stubbed: &StubbedHost| stubbed.host().settings.switch(HostSwitch::Suggestions);

    settings.set_host_setting_for(&mut stubbed.core, host, instance, key, json!(false));
    let request = stubbed.take("PUT", &format!("/settings/{key}"));
    stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(false),
    });
    stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(true),
    });
    stubbed.apply_published();
    assert!(
        !suggestions(&stubbed),
        "the choice being saved shows until Forge answers"
    );
    request.no_content();
    test_support::wait::wait_until(
        "the save to be answered",
        std::time::Duration::from_secs(10),
        || {
            stubbed.core.drain_with(|_, _| {});
            settings.drain(&mut stubbed.core)
        },
    );
    assert!(
        suggestions(&stubbed),
        "another Editor's change streamed before the older Forge's empty answer stays on screen"
    );
}

#[test]
fn an_older_setting_echo_never_undoes_a_newer_toggle() {
    use artisan_api::Event;
    use editor_aqua::core::HostSwitch;
    use editor_aqua::settings::controller::SettingsController;
    use serde_json::json;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    stubbed.apply_published();
    let mut settings = SettingsController::default();
    let host = stubbed.host.clone();
    let instance = stubbed.host().instance();
    let key = HostSwitch::Suggestions.key();
    let path = format!("/settings/{key}");
    let suggestions =
        |stubbed: &StubbedHost| stubbed.host().settings.switch(HostSwitch::Suggestions);

    settings.set_host_setting_for(&mut stubbed.core, host.clone(), instance, key, json!(false));
    let off = stubbed.take("PUT", &path);
    settings.set_host_setting_for(&mut stubbed.core, host, instance, key, json!(true));
    let off_saved = stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(false),
    });
    stubbed.apply_published();
    assert!(
        suggestions(&stubbed),
        "Forge's echo of the first toggle leaves the second one on screen"
    );

    off.respond(artisan_api::SettingSaved {
        revision: off_saved,
    });
    let on = test_support::wait::wait_for(
        "the second toggle to be sent",
        std::time::Duration::from_secs(10),
        || {
            stubbed.core.drain_with(|_, _| {});
            settings.drain(&mut stubbed.core);
            stubbed.forge.try_take("PUT", &path)
        },
    );
    assert_eq!(on.json::<serde_json::Value>(), json!(true));
    assert!(
        suggestions(&stubbed),
        "the first toggle saving leaves the second one on screen"
    );

    let on_saved = stubbed.forge.head() + 1;
    on.respond(artisan_api::SettingSaved { revision: on_saved });
    test_support::wait::wait_until(
        "the second toggle saves",
        std::time::Duration::from_secs(10),
        || {
            stubbed.core.drain_with(|_, _| {});
            settings.drain(&mut stubbed.core)
        },
    );
    assert!(
        suggestions(&stubbed),
        "the saved toggle shows before Forge's echo of it arrives"
    );
    assert_eq!(
        stubbed.forge.publish(Event::Setting {
            key: key.into(),
            value: json!(true),
        }),
        on_saved
    );
    stubbed.apply_published();
    assert!(suggestions(&stubbed));

    stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(false),
    });
    stubbed.apply_published();
    assert!(
        !suggestions(&stubbed),
        "once nothing is saving, a change made elsewhere shows"
    );
}

#[test]
fn an_older_forge_answering_both_toggles_before_either_echo_keeps_the_last_choice() {
    use artisan_api::Event;
    use editor_aqua::core::HostSwitch;
    use editor_aqua::settings::controller::SettingsController;
    use serde_json::json;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    let mut settings = SettingsController::default();
    let host = stubbed.host.clone();
    let instance = stubbed.host().instance();
    let key = HostSwitch::Suggestions.key();
    let path = format!("/settings/{key}");
    let suggestions =
        |stubbed: &StubbedHost| stubbed.host().settings.switch(HostSwitch::Suggestions);

    settings.set_host_setting_for(&mut stubbed.core, host.clone(), instance, key, json!(false));
    let off = stubbed.take("PUT", &path);
    settings.set_host_setting_for(&mut stubbed.core, host, instance, key, json!(true));
    off.no_content();
    test_support::wait::wait_for(
        "the second toggle to be sent",
        std::time::Duration::from_secs(10),
        || {
            stubbed.core.drain_with(|_, _| {});
            settings.drain(&mut stubbed.core);
            stubbed.forge.try_take("PUT", &path)
        },
    )
    .no_content();
    test_support::wait::wait_until(
        "the second toggle to be answered",
        std::time::Duration::from_secs(10),
        || {
            stubbed.core.drain_with(|_, _| {});
            settings.drain(&mut stubbed.core)
        },
    );
    assert!(
        suggestions(&stubbed),
        "the last choice shows once both are saved"
    );
    for (value, after) in [(false, true), (true, true)] {
        stubbed.forge.publish(Event::Setting {
            key: key.into(),
            value: json!(value),
        });
        stubbed.apply_published();
        assert_eq!(
            suggestions(&stubbed),
            after,
            "each echo, delivered on its own, leaves the last choice on screen"
        );
    }
    stubbed.forge.publish(Event::Setting {
        key: key.into(),
        value: json!(false),
    });
    stubbed.apply_published();
    assert!(
        !suggestions(&stubbed),
        "after both echoes, a change made elsewhere shows"
    );
}

#[test]
fn a_queued_save_sent_after_a_change_elsewhere_shows_when_an_older_forge_answers_it() {
    use artisan_api::Event;
    use editor_aqua::settings::preferences::{SettingKey, SettingWrites};
    use serde_json::json;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::forge::empty_state;
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    let target = SettingKey {
        host: stubbed.host.clone(),
        instance: stubbed.host().instance(),
        key: "thread_note",
    };
    let mut writes = SettingWrites::default();
    let seven = writes
        .begin(stubbed.host_mut(), target.clone(), json!(7))
        .expect("the first choice is sent");
    assert!(
        writes
            .begin(stubbed.host_mut(), target.clone(), json!(14))
            .is_none(),
        "the second choice waits for the first"
    );
    stubbed.forge.publish(Event::Setting {
        key: target.key.into(),
        value: json!(30),
    });
    stubbed.apply_published();
    let fourteen = writes
        .complete(Some(stubbed.host_mut()), &seven, offline(&target))
        .expect("the queued choice is sent after the first fails");
    assert!(
        writes
            .complete(
                Some(stubbed.host_mut()),
                &fourteen,
                Ok(editor_aqua::core::client::SettingAck::Unversioned)
            )
            .is_none()
    );
    assert_eq!(
        stubbed.host().setting(target.key),
        Some(&json!(14)),
        "the queued save was sent after the other change, so Forge holds it"
    );
    stubbed.forge.publish(Event::Setting {
        key: target.key.into(),
        value: json!(14),
    });
    stubbed.apply_published();
    assert_eq!(stubbed.host().setting(target.key), Some(&json!(14)));
}

#[test]
fn a_second_writer_staging_the_same_setting_hands_over_instead_of_crashing() {
    use editor_aqua::settings::preferences::SettingWrites;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let target = retention_target(&mut core);
    let key = target.key;
    let host = core.host_mut(&target.host).unwrap();
    let mut first = SettingWrites::default();
    let mut second = SettingWrites::default();
    let seven = first
        .begin(host, target.clone(), json!(7))
        .expect("the first writer sends");
    let _fourteen = second
        .begin(host, target.clone(), json!(14))
        .expect("the second writer sends");
    assert!(
        first.begin(host, target.clone(), json!(30)).is_none(),
        "the first writer's next choice waits for its own save"
    );
    assert_eq!(
        host.setting(key),
        Some(&json!(30)),
        "the newest choice shows although another writer staged the setting in between"
    );
    assert!(
        first.complete(Some(host), &seven, Ok(saved(3))).is_some(),
        "the first writer sends its newest choice next"
    );
    assert_eq!(host.setting(key), Some(&json!(30)));
}

#[test]
fn curated_models_overrides_both_legacy_choices_with_one_setting() {
    use editor_aqua::settings::{
        controller::SettingsController,
        view::{ViewAction, dispatch},
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    core.set_setting(artisan_api::SHOW_ALL_MODELS_KEY, true.into())
        .unwrap();
    core.set_setting(artisan_api::HIDE_BAD_MODEL_OPTIONS_KEY, false.into())
        .unwrap();
    let mut controller = SettingsController::default();
    assert!(dispatch(
        &mut controller,
        &mut core,
        ViewAction::SetCuratedModels(true)
    ));
    let preferences = core.settings().preferences();
    assert!(!preferences.show_all_models.on());
    assert!(preferences.hide_bad_model_options.on());
    assert!(dispatch(
        &mut controller,
        &mut core,
        ViewAction::SetCuratedModels(false)
    ));
    let preferences = core.settings().preferences();
    assert!(preferences.show_all_models.on());
    assert!(!preferences.hide_bad_model_options.on());
}

#[test]
fn a_forge_backed_page_says_what_to_do_about_a_forge_that_refuses_this_editor() {
    use editor_aqua::core::client::ForgeFault;
    use editor_aqua::core::{ConnectionStatus, Problem, Screen, SettingsPage};
    use editor_aqua::settings::controller::SettingsController;
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let config = editor_aqua::core::HostConfig {
        id: editor_aqua::core::HostId("desk".into()),
        name: "Desk".into(),
        address: "10.255.255.1:47900".into(),
        fingerprint: "0".repeat(64),
        kind: editor_aqua::core::HostKind::Remote,
    };
    test_support::editor::core::connect(&mut core, &config);
    let render = |core: &mut editor_aqua::core::Core, fault: ForgeFault| {
        core.host_mut(&config.id).unwrap().status = ConnectionStatus::Offline {
            attempt: 1,
            reason: Problem::new("Lost the connection to Forge."),
            fault: Some(fault),
        };
        core.navigate(Screen::Settings(SettingsPage::Threads));
        let mut settings = SettingsController::default();
        settings.sync(core);
        test_support::editor::ui::painted_texts(&render_settings(
            &settings,
            core,
            std::rc::Rc::new(|_| {}),
        ))
    };
    let refused = render(&mut core, ForgeFault::Unauthorized);
    assert!(
        refused.iter().any(|text| text.contains("Pair it again")),
        "{refused:?}"
    );
    assert!(
        !refused.iter().any(|text| text.contains("reconnects")),
        "waiting won't fix a refused Editor: {refused:?}"
    );
    let away = render(&mut core, ForgeFault::Unreachable);
    assert!(
        away.iter()
            .any(|text| text.contains("comes back as soon as it reconnects")),
        "{away:?}"
    );
}

#[test]
fn subagent_selection_tracks_the_latest_choice_while_the_first_save_is_pending() {
    use editor_aqua::settings::controller::SettingsController;
    use editor_aqua::settings::view::{ViewAction, dispatch};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let forge = stub_forge();
    let config = test_support::editor::core::stub_host("subagents", "Test Forge", &forge);
    let mut core = test_support::editor::core::test_core(dir.path());
    connect_live(&mut core, &config);
    let instance = core.host(&config.id).unwrap().instance();
    let mut settings = SettingsController::default();
    for choice in [
        std::num::NonZeroU32::new(1),
        std::num::NonZeroU32::new(50),
        None,
    ] {
        dispatch(
            &mut settings,
            &mut core,
            ViewAction::SubagentLimit(config.id.clone(), instance, choice),
        );
        assert_eq!(
            core.host(&config.id)
                .unwrap()
                .setting(artisan_api::SUBAGENT_LIMIT_KEY),
            Some(&json!(choice)),
            "after {choice:?}"
        );
    }
    let _held = forge.take("PUT", "/settings/subagent_limit");
}
