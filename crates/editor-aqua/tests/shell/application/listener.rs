#![cfg(target_arch = "wasm32")]

mod browser;
#[path = "../../../src/shell/application/listener.rs"]
mod listener;

use listener::Listener;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::JsCast as _;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{ClipboardEvent, ClipboardEventInit, DataTransfer, File, HtmlCanvasElement, js_sys};

wasm_bindgen_test_configure!(run_in_browser);

fn clipboard_event(name: &str, transfer: &DataTransfer) -> ClipboardEvent {
    let init = ClipboardEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_clipboard_data(Some(transfer));
    ClipboardEvent::new_with_event_init_dict(name, &init).expect("create clipboard event")
}

#[wasm_bindgen_test]
fn files_pasted_into_the_focused_mirror_reach_the_editor_once_and_text_stays_native() {
    let document = web_sys::window()
        .expect("browser window")
        .document()
        .expect("browser document");
    let body = document.body().expect("document body");
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .expect("create canvas")
        .unchecked_into();
    body.append_child(&canvas).expect("attach canvas");
    let received = Rc::new(RefCell::new(Vec::new()));
    let listener = Listener::paste(&canvas, None, {
        let received = Rc::clone(&received);
        move |data| {
            let files = data.files().expect("install file paste listener");
            let mut received = received.borrow_mut();
            for index in 0..files.length() {
                received.push(files.item(index).expect("files from the clipboard").name());
            }
            true
        }
    })
    .expect("pasted file");
    let host = document.create_element("div").expect("create host");
    host.set_attribute("data-aqua-host", "")
        .expect("mark the Aqua host");
    body.append_child(&host).expect("attach host");
    host.append_child(&canvas).expect("place canvas under host");
    let field: web_sys::HtmlElement = document
        .create_element("textarea")
        .expect("create text field")
        .unchecked_into();
    host.append_child(&field).expect("attach text field");
    field.focus().expect("focus the field");
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let _native = Listener::install(host.unchecked_ref(), "paste", {
        let delivered = Rc::clone(&delivered);
        move |event| {
            let data = event
                .unchecked_ref::<ClipboardEvent>()
                .clipboard_data()
                .expect("install the text listener");
            delivered
                .borrow_mut()
                .push(data.get_data("text/plain").expect("native clipboard data"));
        }
    })
    .expect("read pasted text");
    let text = DataTransfer::new().expect("create text transfer");
    text.set_data("text/plain", "March release")
        .expect("fill text transfer");
    assert!(
        field
            .dispatch_event(&clipboard_event("paste", &text))
            .expect("paste text into the field"),
        "ordinary text reaches the native control"
    );
    let files = DataTransfer::new().expect("create file transfer");
    let parts = js_sys::Array::of1(&"March".into());
    for name in ["notes.txt", "dates.csv"] {
        let file = File::new_with_str_sequence(&parts, name).expect("create pasted file");
        files
            .items()
            .add_with_file(&file)
            .expect("add file to clipboard");
    }
    assert!(
        body.dispatch_event(&clipboard_event("paste", &files))
            .expect("paste outside the Editor"),
        "the listener ignores unrelated targets"
    );
    assert!(
        !field
            .dispatch_event(&clipboard_event("paste", &files))
            .expect("paste files into field"),
        "the listener takes ownership of files"
    );
    assert_eq!(
        &*received.borrow(),
        &["notes.txt", "dates.csv"],
        "the Editor receives each file once in order"
    );
    assert_eq!(
        &*delivered.borrow(),
        &["March release"],
        "only the plain text bubbles to the native listener"
    );
    drop(listener);
    assert!(
        field
            .dispatch_event(&clipboard_event("paste", &files))
            .expect("paste after removing the listener"),
        "dropping the listener stops interception"
    );
    host.remove();
}
