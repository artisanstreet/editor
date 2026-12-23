use aqua::prelude::{AquaWindowId, InputEvent, ObservedWindowState};
use aqua::{AppCtx, UiApp};
use aqua_ui::element::Element;
use editor_aqua::core::{Core, EditorFiles};
use editor_aqua::shell::application::{BuildError, SectionViews, ShellApplication};
use editor_aqua::shell::host::{Shell, ShellResources};
use editor_aqua::shell::refresh::Invalidation;
use editor_ui::text::editor::{Editor, Mode};
use editor_ui::text::mount::EditorController;
use editor_ui::theme::ArtisanTheme;
use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::{DataTransfer, HtmlCanvasElement, HtmlElement};

struct Message {
    editor: EditorController,
}

impl SectionViews for Message {
    fn build(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &ObservedWindowState,
    ) -> Result<Element, BuildError> {
        Ok(self
            .editor
            .element(Mode::Prompt, &ArtisanTheme::resolved(), "Message"))
    }

    fn input(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: &InputEvent,
        _: bool,
    ) -> Invalidation {
        Invalidation::default()
    }

    fn wake(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
    ) -> Invalidation {
        Invalidation::default()
    }
}

#[wasm_bindgen_test]
#[expect(
    clippy::future_not_send,
    reason = "The browser drives WebGPU on the window thread"
)]
async fn clipboard_commands_edit_the_focused_browser_field_once() {
    let document = web_sys::window()
        .expect("browser window")
        .document()
        .expect("browser document");
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .expect("create canvas")
        .unchecked_into();
    canvas.set_width(1024);
    canvas.set_height(650);
    document
        .body()
        .expect("document body")
        .append_child(&canvas)
        .expect("attach canvas");
    let surface = aqua::web::prepare(canvas.clone())
        .await
        .expect("prepare the WebGPU canvas");
    let runtime = aqua::App::new()
        .into_runtime()
        .expect("create Aqua runtime");
    let resources = ShellResources::for_runtime(&runtime, 1.0).expect("create Editor resources");
    let (core, failures) = Core::init(EditorFiles {
        dir: "browser".into(),
    });
    let editor = EditorController::new(Editor::new("", Mode::Prompt), |_| {});
    let shell = ShellApplication::browser(
        core,
        &failures,
        resources,
        Message {
            editor: editor.clone(),
        },
        canvas.clone(),
    );
    let app = surface
        .run(runtime, shell, "Message".to_owned())
        .expect("start the Editor shell");
    app.tick_for_test();
    let host = canvas.parent_element().expect("browser host");
    let field: HtmlElement = host
        .query_selector("input, textarea")
        .expect("query the mirrored field")
        .expect("mirrored message field")
        .dyn_into()
        .expect("mirrored field is an HTML control");
    field.focus().expect("focus the mirrored field");
    app.tick_for_test();
    let field = document.active_element().expect("active element");
    assert!(host.contains(Some(&field)), "focus stays inside the Editor");
    let clipboard = |name: &str, contents: &str| {
        let data = DataTransfer::new().expect("create clipboard data");
        data.set_data("text/plain", contents)
            .expect("supply clipboard text");
        let event = super::clipboard_event(name, &data);
        assert!(
            !field
                .dispatch_event(&event)
                .expect("dispatch clipboard event"),
            "the Editor must handle {name}"
        );
        data.get_data("text/plain")
            .expect("read text from clipboard")
    };
    let text = "Latest paste\nRésumé ✓";
    clipboard("paste", text);
    assert_eq!(
        editor.state().borrow().text(),
        text,
        "paste must insert the full clipboard text once"
    );
    editor.state().borrow_mut().select_all();
    app.with_app(|shell, _, _| {
        let ui = shell.ui.ui_mut();
        let focused = ui.tree().focused().expect("focused Editor node");
        editor.sync(ui.tree_mut(), focused);
    });
    assert_eq!(clipboard("copy", ""), text, "copy must write the selection");
    assert_eq!(
        editor.state().borrow().text(),
        text,
        "copy must leave the selection intact"
    );
    assert_eq!(clipboard("cut", ""), text, "cut must write the selection");
    assert_eq!(
        editor.state().borrow().text(),
        "",
        "cut must remove the selected text"
    );
    assert!(editor.state().borrow_mut().undo(), "cut must be reversible");
    assert_eq!(
        editor.state().borrow().text(),
        text,
        "one undo must restore the draft"
    );
    drop(app);
    canvas.remove();
}
