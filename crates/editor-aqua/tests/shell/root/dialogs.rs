use super::RootViews;
use crate::core::{EditorFiles, Screen, SettingsPage, SettingsSection};
use crate::shell::application::{NotificationStart, ShellApplication};
use crate::shell::host::{Shell, ShellResources};
use aqua::prelude::{InputEvent, ObservedWindowState, WindowEvent, WindowOptions};
use aqua_core::{Point, PointerButton, PointerEvent, PointerKind};
use test_support::clock::ManualClock;
use test_support::editor::{
    core::StubbedHost,
    forge::empty_state,
    ui::{node_with_key, painted_texts},
};

const START: i64 = 1_800_000_000_000;

struct Window {
    runtime: aqua::Aqua,
    app: ShellApplication<RootViews>,
    id: aqua::prelude::AquaWindowId,
    _forge: test_support::editor::forge::StubForge,
    _directory: tempfile::TempDir,
}

impl Window {
    fn showing(show: impl FnOnce(&mut Shell, &crate::core::HostId)) -> Self {
        let clock = ManualClock::starting_at(START);
        let stub =
            StubbedHost::start_on_this_computer(empty_state(), axum::Router::new(), clock.clock());
        let mut app = ShellApplication::new(
            EditorFiles {
                dir: stub.directory.path().join("editor"),
            },
            ShellResources::new(1.0).expect("load the shell resources"),
            RootViews::default(),
        );
        app.initial = None;
        app.notifications_start = NotificationStart::Disabled;
        app.shell.core = stub.core;
        app.shell.core.set_image_assets(app.shell.images().clone());
        app.shell.core.navigate(Screen::NewThread {
            host: stub.host.clone(),
            project: None,
        });
        app.shell.entry.sync(&app.shell.core);
        let id = test_support::editor::shell::window_id();
        let mut size = WindowOptions::default().inner_size;
        size.width = 1200.0;
        size.height = 800.0;
        let mut runtime = test_support::editor::shell::headless(ObservedWindowState::new(
            id,
            "dialogs".into(),
            size,
        ));
        app.ui.ui_mut().set_viewport(1200.0, 800.0, 1.0);
        runtime.dispatch_start(&mut app, id);
        app.ui.ui_mut().build_frame().expect("draw the window");
        show(&mut app.shell, &stub.host);
        for focused in [true, false] {
            runtime.dispatch_window_event(&mut app, id, &WindowEvent::Focused(id, focused));
            app.ui.ui_mut().build_frame().expect("draw the window");
        }
        Self {
            runtime,
            app,
            id,
            _forge: stub.forge,
            _directory: stub.directory,
        }
    }

    fn shows(&self, title: &str) -> bool {
        painted_texts(self.app.ui.ui())
            .iter()
            .any(|text| text == title)
    }

    fn press(&mut self, at: Point) {
        let held = PointerEvent {
            contact: 1,
            kind: PointerKind::Mouse,
            position: at,
            buttons: 1,
            detail: aqua_core::PointerDetail::NOT_REPORTED,
        };
        let released = PointerEvent { buttons: 0, ..held };
        for event in [
            InputEvent::PointerDown(held, PointerButton::Primary),
            InputEvent::PointerUp(released, PointerButton::Primary),
        ] {
            self.runtime.dispatch_input(&mut self.app, self.id, &event);
        }
        self.app.ui.ui_mut().build_frame().expect("draw the window");
    }

    fn press_control(&mut self, key: &str) {
        let ui = self.app.ui.ui();
        let at = ui
            .tree()
            .visual_rect(node_with_key(ui, key))
            .expect("the control is laid out")
            .center();
        self.press(at);
    }
}

fn file_failure() -> Window {
    Window::showing(|shell, _| {
        shell.failures.file(
            "previews/gone.wav",
            &std::io::Error::other("previews/gone.wav doesn't exist anymore"),
        );
    })
}

fn command_palette() -> Window {
    Window::showing(|shell, _| {
        shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell has a workspace")
            .open_palette(&shell.core);
    })
}

fn rename_thread() -> Window {
    Window::showing(|shell, host| {
        let instance = shell
            .core
            .host(host)
            .expect("the stub host stays connected")
            .instance();
        let sidebar = &mut shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell has a workspace")
            .sidebar;
        sidebar.rename = Some(crate::sidebar::controller::ThreadTarget {
            host: host.clone(),
            instance,
            thread: "thread".into(),
        });
        sidebar.rename_generation += 1;
    })
}

fn browser_pairing() -> Window {
    let mut window = Window::showing(|shell, _| {
        shell.core.navigate(Screen::Settings(SettingsPage::Section(
            SettingsSection::Browser,
        )));
    });
    window.press_control("settings-browser-pair");
    window
}

fn settings_form(page: SettingsPage, add: &str) -> Window {
    let mut window = Window::showing(|shell, host| {
        let codex = artisan_api::EngineId::Codex;
        let status = serde_json::from_value(serde_json::json!({
            "engine": codex,
            "install": {"state": "installed", "version": "1.0.0"},
            "sign_in": {"state": "signed_out"},
            "models": [],
        }))
        .expect("an installed engine");
        shell
            .core
            .host_mut(host)
            .expect("the stub host stays connected")
            .engines
            .insert(codex, status);
        shell.core.navigate(Screen::Settings(page));
    });
    window.press_control(add);
    window
}

fn add_account() -> Window {
    settings_form(
        SettingsPage::Engine(artisan_api::EngineId::Codex),
        "settings-add-account-codex",
    )
}

fn add_api_key() -> Window {
    let mut window = add_account();
    window.press_control("settings-codex-use-key");
    assert!(window.shows("API Key"), "the same dialog asks for the key");
    window
}

fn add_mcp_server() -> Window {
    settings_form(
        SettingsPage::Section(SettingsSection::McpServers),
        "mcp-add",
    )
}

fn add_model_rule() -> Window {
    settings_form(
        SettingsPage::Section(SettingsSection::ModelOptions),
        "model-option-add",
    )
}

fn account_name() -> Window {
    settings_form(SettingsPage::Account, "account-name")
}

type Open = fn() -> Window;

const DIALOGS: [(&str, Open); 9] = [
    (
        "How people see your name across Artisan Street.",
        account_name,
    ),
    ("Add an account", add_account),
    ("Add an account", add_api_key),
    ("Add an MCP server", add_mcp_server),
    ("Add a rule", add_model_rule),
    ("Couldn't open the file", file_failure),
    ("Search threads and commands", command_palette),
    ("Rename Thread", rename_thread),
    ("Add a browser", browser_pairing),
];

#[test]
fn every_dialog_closes_from_its_x_and_stays_closed() {
    for (title, open) in DIALOGS {
        let mut window = open();
        assert!(window.shows(title), "{title} opens");
        window.press_control("dialog-close");
        assert!(!window.shows(title), "the X closes {title}");
        window.press(Point::new(1.0, 799.0));
        assert!(!window.shows(title), "{title} stays closed");
    }
}

#[test]
fn every_dialog_closes_from_a_press_beside_it() {
    for (title, open) in DIALOGS {
        let mut window = open();
        assert!(window.shows(title), "{title} opens");
        window.press(Point::new(5.0, 400.0));
        assert!(!window.shows(title), "pressing beside {title} closes it");
    }
}

#[test]
fn opening_settings_onto_a_pending_sign_in_shows_it_without_cancelling_it() {
    let engine = artisan_api::EngineId::Claude;
    let window = Window::showing(|shell, host| {
        let status = serde_json::from_value(serde_json::json!({
            "engine": engine,
            "install": {"state": "installed", "version": "1.0.0"},
            "sign_in": {
                "state": "logging_in",
                "url": "https://claude.ai/oauth/authorize?state=abc",
                "accepts_code": true,
            },
            "models": [],
        }))
        .expect("an engine that is signing in");
        shell
            .core
            .host_mut(host)
            .expect("the stub host stays connected")
            .engines
            .insert(engine, status);
        shell
            .core
            .navigate(Screen::Settings(SettingsPage::Engine(engine)));
    });
    assert!(window.shows("Add an account"));
    let settings = &window
        .app
        .shell
        .entry
        .workspace()
        .expect("a signed-in shell has a workspace")
        .settings;
    assert!(settings.engines.cancelling.is_empty());
}
