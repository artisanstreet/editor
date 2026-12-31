use aqua_ui::element::Container;
use axum::{
    Json, Router,
    extract::Path,
    routing::{get, post},
};
use editor_aqua::core::{
    Ae, Clock, Core, EditorFiles, RelayRoute, Screen, Services, SettingsPage, Wsl, runtime::runtime,
};
use editor_aqua::settings::{
    about::BuildInfo,
    controller::SettingsController,
    form_dialog::{FormDialog, OWNER},
    management::{Action, Edit},
    view::{ViewAction, build, dispatch},
};
use editor_aqua::ui::theme::ArtisanTheme;
use serde_json::{Value, json};
use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};
use test_support::{
    editor::{
        account::ScriptedAe,
        ui::{mounted, node_with_key, painted_texts},
        wsl::RecordedWsl,
    },
    http::StubServer,
    wait::{LIVENESS, wait_until},
};

const OTHERS: usize = 30;

fn session(index: usize) -> Value {
    json!({
        "id": format!("session-{index}"), "is_current": index == 0,
        "device_name": format!("Device {index}"),
        "created_at": "2026-12-01T12:00:00Z", "expires_at": "2099-01-01T00:00:00Z"
    })
}

fn account_server() -> Router {
    let username = post(|| async { "{}" });
    let sessions: Arc<Mutex<Vec<Value>>> =
        Arc::new(Mutex::new((0..=OTHERS).map(session).collect()));
    let listed = Arc::clone(&sessions);
    let profile = json!({
        "account_id": "acc", "email": "user@example.test", "display_name": "User",
        "totp_enrolled": false
    });
    Router::new()
        .route("/v1/account/profile/username", username)
        .route("/v1/me", get(move || async move { Json(profile) }))
        .route(
            "/v1/account/profile",
            get(|| async { r#"{"phone":"+4712345678"}"# }),
        )
        .route(
            "/v1/account/sign-in-methods",
            get(|| async {
                r#"{"legacy_email":true,"methods":[
                    {"kind":"email","created_at":"2026-12-01T12:00:00Z"},
                    {"kind":"github","created_at":"2026-12-01T12:00:00Z"}
                ]}"#
            }),
        )
        .route(
            "/v1/account/passkeys",
            get(|| async { r#"{"passkeys":[]}"# }),
        )
        .route(
            "/v1/account/deletion",
            get(|| async { r#"{"status":"none"}"# }),
        )
        .route(
            "/v1/sessions",
            get(move || async move {
                Json(json!({"sessions": *listed.lock().expect("the stub keeps its sessions")}))
            }),
        )
        .route(
            "/v1/sessions/{id}/revoke",
            post(move |Path(id): Path<String>| async move {
                sessions
                    .lock()
                    .expect("the stub keeps its sessions")
                    .retain(|session| session["id"] != id.as_str());
                "{}"
            }),
        )
}

struct Page {
    core: Core,
    settings: SettingsController,
    _server: StubServer,
    _directory: tempfile::TempDir,
}

impl Page {
    fn open() -> Self {
        let server = runtime().block_on(StubServer::serve(account_server()));
        let directory = tempfile::tempdir().expect("create the test's Editor folder");
        let saved = json!({
            "base_url": server.url(), "session_token": "session",
            "profile": {
                "account_id": "acc", "email": "user@example.test", "display_name": "User",
                "totp_enrolled": false
            }
        });
        std::fs::write(directory.path().join("account.json"), saved.to_string())
            .expect("save the signed-in account");
        let mut core = Core::with_services(
            EditorFiles {
                dir: directory.path().to_owned(),
            },
            Services::new(
                server.url(),
                Ae::new(ScriptedAe::new(|_| {
                    Ok(r#"{"enrolled":false,"status":"none"}"#.to_owned())
                })),
                RelayRoute::Off,
                Clock::system(),
                Wsl::new(RecordedWsl),
            ),
        )
        .expect("open the signed-in Core");
        core.navigate(Screen::Settings(SettingsPage::Account));
        let mut settings = SettingsController::default();
        settings.sync(&mut core);
        Self {
            core,
            settings,
            _server: server,
            _directory: directory,
        }
    }

    fn sessions(&self) -> Option<usize> {
        let settings = self.core.account().management().settings()?;
        Some(settings.sessions.len())
    }

    fn wait_for_sessions(&mut self, count: usize) {
        wait_until("the account details arrive", LIVENESS, || {
            self.core.drain_with(|_, _| {});
            self.settings.sync(&mut self.core);
            self.sessions() == Some(count) && !self.core.account().management().busy()
        });
    }

    fn act(&mut self, action: Action) {
        dispatch(
            &mut self.settings,
            &mut self.core,
            ViewAction::Manage(action),
        );
    }

    fn draw(&self) -> aqua::UiApp {
        mounted(
            900.0,
            3000.0,
            build(
                &self.settings,
                &self.core,
                &ArtisanTheme::resolved(),
                &BuildInfo::default(),
                aqua_core::Size::new(900.0, 3000.0),
                true,
                Rc::new(|_| {}),
            ),
        )
    }
}

#[test]
fn the_account_page_stays_put_when_its_details_arrive() {
    let last = |app: &aqua::UiApp| app.tree().rect(node_with_key(app, "account-delete"));
    let mut page = Page::open();
    assert_eq!(page.sessions(), None);
    let loading = page.draw();
    page.wait_for_sessions(OTHERS + 1);
    let loaded = page.draw();
    assert_eq!(page.core.account().last_error(), None);
    assert!(
        painted_texts(&loaded)
            .iter()
            .any(|text| *text == OTHERS.to_string())
    );
    assert_eq!(last(&loading), last(&loaded));
}

#[test]
fn reopening_the_account_page_shows_the_details_it_already_had() {
    let mut page = Page::open();
    page.wait_for_sessions(OTHERS + 1);
    for screen in [SettingsPage::General, SettingsPage::Account] {
        page.core.navigate(Screen::Settings(screen));
        page.settings.sync(&mut page.core);
    }
    assert!(page.core.account().management().busy());
    assert_eq!(page.sessions(), Some(OTHERS + 1));
}

#[test]
fn signing_out_one_session_keeps_the_list_open_for_the_next() {
    let mut page = Page::open();
    page.wait_for_sessions(OTHERS + 1);
    page.act(Action::Open(Edit::Sessions));
    let mut app = mounted(
        900.0,
        800.0,
        Container::new()
            .width(900.0)
            .height(800.0)
            .build()
            .with_key(OWNER),
    );
    let mut dialog = FormDialog::default();
    let mut shown = |page: &Page| {
        let emit: Rc<dyn Fn(ViewAction)> = Rc::new(|_| {});
        let _mounting = dialog.mount(
            &mut app,
            &page.settings,
            &page.core,
            &ArtisanTheme::resolved(),
            &emit,
        );
        painted_texts(&app)
    };
    assert!(shown(&page).iter().any(|text| text == "Device 1"));

    let settings = page.core.account().management().settings().unwrap();
    let first = settings
        .sessions
        .iter()
        .find(|session| session.device_name == "Device 1")
        .unwrap()
        .id
        .clone();
    page.act(Action::Revoke(first));
    page.wait_for_sessions(OTHERS);
    let texts = shown(&page);
    assert!(texts.iter().any(|text| text == "Other sessions"));
    assert!(!texts.iter().any(|text| text == "Device 1"));

    page.act(Action::Open(Edit::SignOutAll));
    page.act(Action::Cancel);
    assert!(shown(&page).iter().any(|text| text == "Other sessions"));
    page.act(Action::Dismiss);
    assert!(!shown(&page).iter().any(|text| text == "Other sessions"));
}

#[test]
fn a_save_that_finishes_late_leaves_the_next_form_open() {
    let mut page = Page::open();
    page.wait_for_sessions(OTHERS + 1);
    let field = |page: &Page| {
        page.settings
            .account_field()
            .map(|field| field.borrow().text().to_owned())
    };
    page.act(Action::Open(Edit::Username));
    let username = page.settings.account_field().expect("a username field");
    username.borrow_mut().set_text("artist");
    page.act(Action::Save);
    page.act(Action::Dismiss);
    page.act(Action::Open(Edit::Name));
    assert_eq!(field(&page).as_deref(), Some("User"));
    let saved = page.core.account().management().revision();
    wait_until("the username is saved", LIVENESS, || {
        page.core.drain_with(|_, _| {});
        page.settings.sync(&mut page.core);
        page.core.account().management().revision() > saved
    });
    assert_eq!(field(&page).as_deref(), Some("User"));

    page.act(Action::Dismiss);
    assert_eq!(field(&page), None);
}
