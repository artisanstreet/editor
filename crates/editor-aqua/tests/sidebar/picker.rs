#[cfg(feature = "qualification")]
mod paired;

use super::{add_this_folder, connect_live, drain_until, folder, picker_action, stub_forge};
use artisan_api::{CreateProject, Project, ProjectId};
use artisan_folders::{Failure, Folder, Opened, Selection, SessionId};
use axum::{Json, Router, extract::Path, http::StatusCode, routing::post};
use editor_aqua::{
    core::{Core, Screen, runtime::runtime},
    sidebar::{
        controller::Sidebar,
        picker::FolderPicker,
        view::{ViewAction, dispatch},
    },
};
use test_support::editor::{
    core::{stub_host, test_core},
    forge::{StubForge, empty_state},
};

pub(super) fn legacy(forge: &StubForge) {
    forge.take("POST", "/fs/folders/open").fail(
        StatusCode::NOT_FOUND,
        "not_found",
        "No such route",
    );
}

fn open(core: &mut Core, forge: &StubForge) -> Sidebar {
    let config = stub_host("other", "Studio", forge);
    connect_live(core, &config);
    core.navigate(Screen::NewThread {
        host: config.id,
        project: None,
    });
    let mut sidebar = Sidebar::new();
    sidebar.sync(core, 0);
    sidebar.add_project(core);
    sidebar
}

fn wait_for(sidebar: &mut Sidebar, core: &mut Core, path: &str) {
    drain_until(sidebar, core, path, |sidebar| {
        sidebar.picker.as_ref().and_then(FolderPicker::current) == Some(path)
    });
}

#[test]
fn legacy_picker_retries_same_identity_until_successful_browse() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(&directory.path().join("editor"));
    let forge = stub_forge();
    let mut sidebar = open(&mut core, &forge);
    legacy(&forge);
    forge.take("GET", "/fs/list").respond(folder("/work"));
    wait_for(&mut sidebar, &mut core, "/work");
    let create = add_this_folder(&sidebar, &core);
    let home = picker_action(&sidebar, &core, "sidebar-folder-home");
    let mut ids = Vec::new();
    for _ in 0..2 {
        dispatch(&mut sidebar, &mut core, create.clone());
        dispatch(&mut sidebar, &mut core, home.clone());
        let pending = forge.take("POST", "/projects");
        let selected: CreateProject = pending.json();
        assert_eq!(selected.path, "/work");
        ids.push(selected.id);
        pending.fail(StatusCode::INTERNAL_SERVER_ERROR, "internal", "disk full");
        drain_until(&mut sidebar, &mut core, "the add failure", |sidebar| {
            sidebar
                .picker
                .as_ref()
                .is_some_and(|picker| !picker.creating())
        });
        assert!(!forge.asked("GET", "/fs/list"));
    }
    assert_eq!(ids[0], ids[1]);
    dispatch(&mut sidebar, &mut core, home);
    forge.take("GET", "/fs/list").respond(folder("/other"));
    wait_for(&mut sidebar, &mut core, "/other");
    let create = add_this_folder(&sidebar, &core);
    dispatch(&mut sidebar, &mut core, create);
    let pending = forge.take("POST", "/projects");
    let selected: CreateProject = pending.json();
    assert_eq!(selected.path, "/other");
    assert_ne!(selected.id, ids[0]);
    pending.fail(StatusCode::INTERNAL_SERVER_ERROR, "internal", "disk full");
}

fn selection(session: &Opened, folder: &Folder) -> Selection {
    Selection {
        session: session.session,
        folder: folder.id,
    }
}

fn opened() -> Opened {
    let id = [5_u8; 16];
    serde_json::from_value(serde_json::json!({
        "session": id,
        "root": "directory",
        "home": [{"id": 72, "name": "workspace", "modified": 0}]
    }))
    .unwrap()
}

fn list(forge: &StubForge, expected: Selection, folders: Result<Vec<Folder>, Failure>) {
    let request = forge.take("POST", "/fs/folders/list");
    assert_eq!(request.json::<Selection>(), expected);
    request.respond(folders);
}

fn released(forge: &StubForge, session: SessionId) {
    let close = forge.take("POST", "/fs/folders/close");
    assert_eq!(close.json::<SessionId>(), session);
    close.no_content();
}

#[test]
fn phone_picker_opens_a_remote_child_and_registers_its_id_on_the_same_forge() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(&directory.path().join("editor"));
    let session = opened();
    let child: Folder = serde_json::from_value(serde_json::json!({
        "id": 814, "name": "projects", "modified": 0
    }))
    .unwrap();
    let selected = selection(&session, &child);
    let project = Router::new().route(
        "/projects/{id}/folder",
        post(
            move |Path(id): Path<ProjectId>, Json(request): Json<Selection>| async move {
                assert_eq!(request, selected);
                Json(Ok::<Project, Failure>(Project {
                    id,
                    path: "/workspace/projects".into(),
                    name: "projects".into(),
                    seq: 10,
                    created_at: 0,
                    removed: false,
                    web_url: None,
                }))
            },
        ),
    );
    let forge = runtime().block_on(StubForge::serve(empty_state(), project));
    let mut sidebar = open(&mut core, &forge);
    forge
        .take("POST", "/fs/folders/open")
        .respond(Ok::<_, Failure>(&session));
    list(
        &forge,
        selection(&session, &session.home[0]),
        Ok(vec![child]),
    );
    wait_for(&mut sidebar, &mut core, "workspace");
    let action = picker_action(&sidebar, &core, "folder-row-0");
    dispatch(&mut sidebar, &mut core, action);
    list(&forge, selected, Ok(Vec::new()));
    wait_for(&mut sidebar, &mut core, "projects");
    let create = add_this_folder(&sidebar, &core);
    dispatch(&mut sidebar, &mut core, create);
    drain_until(&mut sidebar, &mut core, "the new project", |sidebar| {
        sidebar.picker.is_none()
    });
    released(&forge, session.session);
    assert!(
        matches!(core.screen(), Screen::NewThread { host, project: Some(_) } if host.0 == "other")
    );
}

#[test]
fn an_expired_listing_cannot_submit_the_previous_folder() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(&directory.path().join("editor"));
    let forge = stub_forge();
    let mut sidebar = open(&mut core, &forge);
    let session = opened();
    forge
        .take("POST", "/fs/folders/open")
        .respond(Ok::<_, Failure>(&session));
    let home = selection(&session, &session.home[0]);
    list(&forge, home, Ok(Vec::new()));
    wait_for(&mut sidebar, &mut core, "workspace");
    let add = add_this_folder(&sidebar, &core);
    let reload = picker_action(&sidebar, &core, "sidebar-folder-home");
    dispatch(&mut sidebar, &mut core, reload);
    list(&forge, home, Err(Failure::Expired));
    drain_until(&mut sidebar, &mut core, "expiry", |sidebar| {
        sidebar
            .picker
            .as_ref()
            .is_some_and(|picker| picker.current().is_none())
    });
    released(&forge, session.session);
    dispatch(&mut sidebar, &mut core, add);
    assert!(!sidebar.picker.as_ref().unwrap().creating());
    let reopen = picker_action(&sidebar, &core, "sidebar-folder-restart");
    dispatch(&mut sidebar, &mut core, reopen);
    forge
        .take("POST", "/fs/folders/open")
        .respond(Ok::<_, Failure>(&session));
    list(&forge, home, Ok(Vec::new()));
    wait_for(&mut sidebar, &mut core, "workspace");
    let ViewAction::CreateProject(identity) = add_this_folder(&sidebar, &core) else {
        panic!("a fresh session should allow project creation")
    };
    dispatch(
        &mut sidebar,
        &mut core,
        ViewAction::DismissProjectPicker(identity),
    );
    released(&forge, session.session);
}

fn swipe_folders(app: &mut aqua::UiApp) {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
    use editor_aqua::{shell::wheel::PickerPan, sidebar::view::FOLDER_SCROLL};
    use test_support::editor::ui::node_with_key;

    let list = node_with_key(app, FOLDER_SCROLL);
    let bounds = app.tree().visual_rect(list).unwrap();
    let footer = node_with_key(app, "sidebar-folder-add");
    let fixed = app.tree().visual_rect(footer);
    let contact = 3;
    let finger = |distance, buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact,
        kind: PointerKind::Touch,
        position: Point::new(bounds.x + 40.0, bounds.bottom() - 30.0 - distance),
        buttons,
    };
    let mut pan = PickerPan::default();
    let mut send = |event| {
        app.handle_input(&event);
        pan.offer(app, &event);
        app.build_frame().unwrap();
        app.tree().scroll_offset(list).unwrap().y
    };
    assert_eq!(
        send(InputEvent::PointerDown(
            finger(0.0, 1),
            PointerButton::Primary
        )),
        0.0
    );
    assert_eq!(send(InputEvent::PointerMove(finger(3.0, 1))), 0.0);
    assert!(send(InputEvent::PointerMove(finger(80.0, 1))) > 70.0);
    let moved = send(InputEvent::PointerMove(finger(260.0, 1)));
    assert!(moved > 250.0);
    send(InputEvent::PointerUp(
        finger(260.0, 0),
        PointerButton::Primary,
    ));
    assert_eq!(send(InputEvent::PointerMove(finger(292.0, 0))), moved);
    assert_eq!(fixed, app.tree().visual_rect(footer));
}

fn assert_controls_fit(app: &aqua::UiApp) {
    use test_support::editor::ui::node_with_key;

    let aqua_core::Size {
        w: width,
        h: height,
    } = app.viewport();
    let panel = app
        .tree()
        .visual_rect(node_with_key(app, "sidebar-add-project"))
        .unwrap();
    for key in [
        "dialog-close",
        "sidebar-folder-search",
        "folder-row-30",
        "sidebar-folder-add",
    ] {
        let bounds = app.tree().visual_rect(node_with_key(app, key)).unwrap();
        assert!(
            bounds.x >= 0.0
                && bounds.right() <= width
                && bounds.y >= panel.y
                && bounds.bottom() <= panel.bottom().min(height),
            "{key} fell outside the {width} by {height} viewport, {bounds:?}"
        );
    }
    assert_eq!(
        app.tree().focused(),
        Some(node_with_key(app, "sidebar-folder-search"))
    );
}

#[test]
fn filtering_and_rotating_keep_the_controls_visible_and_open_the_matching_child() {
    use aqua_ui::element::Container;
    use editor_aqua::sidebar::overlay::SidebarOverlays;
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::{cell::RefCell, rc::Rc};
    use test_support::editor::ui::{click, mounted, node_with_key};

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(&directory.path().join("editor"));
    let forge = stub_forge();
    let mut sidebar = open(&mut core, &forge);
    let session = opened();
    forge
        .take("POST", "/fs/folders/open")
        .respond(Ok::<_, Failure>(&session));
    let children = (1..=32)
        .map(|id| {
            let name = if id == 31 {
                "Mélange".to_owned()
            } else {
                format!("Project {id}")
            };
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "modified": 0
            }))
            .unwrap()
        })
        .collect::<Vec<_>>();
    let target = selection(&session, &children[30]);
    let parent: Vec<Folder> = (41..=72)
        .map(|id| {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": format!("Parent {id}"), "modified": 0
            }))
            .unwrap()
        })
        .collect();
    let nested = selection(&session, &parent[9]);
    list(&forge, selection(&session, &session.home[0]), Ok(parent));
    wait_for(&mut sidebar, &mut core, "workspace");

    let mut app = mounted(390.0, 844.0, Container::new().build());
    let owner = app.tree().root().unwrap();
    let mut overlays = SidebarOverlays::default();
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&emitted);
    let emit: Rc<dyn Fn(ViewAction)> = Rc::new(move |action| sink.borrow_mut().push(action));
    let theme = ArtisanTheme::resolved();
    overlays
        .sync(&mut app, owner, &sidebar, &core, &theme, 0.0, &emit)
        .unwrap();
    app.build_frame().unwrap();
    swipe_folders(&mut app);
    assert!(emitted.borrow().is_empty(), "a swipe opened a folder");
    click(&mut app, "folder-row-9");
    for action in emitted.take() {
        dispatch(&mut sidebar, &mut core, action);
    }
    list(&forge, nested, Ok(children));
    wait_for(&mut sidebar, &mut core, "Parent 50");
    overlays
        .sync(&mut app, owner, &sidebar, &core, &theme, 0.0, &emit)
        .unwrap();
    app.build_frame().unwrap();
    let scroll = node_with_key(&app, editor_aqua::sidebar::view::FOLDER_SCROLL);
    assert_eq!(
        app.tree().scroll_offset(scroll).unwrap().y,
        0.0,
        "opening a child inherited the parent folder's scroll position"
    );
    assert!(app.focus_key("sidebar-folder-search"));
    app.handle_input(&aqua_core::InputEvent::TextInput {
        text: "MÉL".into()
    });
    for action in emitted.take() {
        dispatch(&mut sidebar, &mut core, action);
    }
    for (width, height) in [
        (390.0, 844.0),
        (844.0, 390.0),
        (816.0, 280.0),
        (640.0, 240.0),
        (320.0, 568.0),
    ] {
        app.set_viewport(width, height, 1.0);
        overlays
            .sync(&mut app, owner, &sidebar, &core, &theme, 0.0, &emit)
            .unwrap();
        app.build_frame().unwrap();
        assert_controls_fit(&app);
    }
    click(&mut app, "folder-row-30");
    for action in emitted.take() {
        dispatch(&mut sidebar, &mut core, action);
    }
    list(&forge, target, Ok(Vec::new()));
    wait_for(&mut sidebar, &mut core, "Mélange");
    drop(overlays);
    drop(sidebar);
    released(&forge, session.session);
}
