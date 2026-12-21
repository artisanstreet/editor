#![cfg(target_arch = "wasm32")]

#[path = "../../../src/shell/application/listener.rs"]
mod listener;

use listener::Listener;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::JsCast as _;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{ClipboardEvent, ClipboardEventInit, DataTransfer, File, HtmlCanvasElement, js_sys};

wasm_bindgen_test_configure!(run_in_browser);

fn paste(transfer: &DataTransfer) -> ClipboardEvent {
    let init = ClipboardEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_clipboard_data(Some(transfer));
    ClipboardEvent::new_with_event_init_dict("paste", &init).unwrap()
}

#[wasm_bindgen_test]
fn files_pasted_into_the_focused_mirror_reach_the_editor_once_and_text_stays_native() {
    let document = web_sys::window().unwrap().document().unwrap();
    let body = document.body().unwrap();
    let canvas: HtmlCanvasElement = document.create_element("canvas").unwrap().unchecked_into();
    body.append_child(&canvas).unwrap();
    let received = Rc::new(RefCell::new(Vec::new()));
    let listener = Listener::paste(&canvas, None, {
        let received = Rc::clone(&received);
        move |data| {
            let files = data.files().unwrap();
            let mut received = received.borrow_mut();
            for index in 0..files.length() {
                received.push(files.item(index).unwrap().name());
            }
            true
        }
    })
    .unwrap();
    let host = document.create_element("div").unwrap();
    host.set_attribute("data-aqua-host", "").unwrap();
    body.append_child(&host).unwrap();
    host.append_child(&canvas).unwrap();
    let field: web_sys::HtmlElement = document
        .create_element("textarea")
        .unwrap()
        .unchecked_into();
    host.append_child(&field).unwrap();
    field.focus().unwrap();
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let _native = Listener::install(host.unchecked_ref(), "paste", {
        let delivered = Rc::clone(&delivered);
        move |event| {
            let data = event
                .unchecked_ref::<ClipboardEvent>()
                .clipboard_data()
                .unwrap();
            delivered
                .borrow_mut()
                .push(data.get_data("text/plain").unwrap());
        }
    })
    .unwrap();
    let text = DataTransfer::new().unwrap();
    text.set_data("text/plain", "March release").unwrap();
    assert!(field.dispatch_event(&paste(&text)).unwrap());
    let files = DataTransfer::new().unwrap();
    let parts = js_sys::Array::of1(&"March".into());
    for name in ["notes.txt", "dates.csv"] {
        let file = File::new_with_str_sequence(&parts, name).unwrap();
        files.items().add_with_file(&file).unwrap();
    }
    assert!(body.dispatch_event(&paste(&files)).unwrap());
    assert!(!field.dispatch_event(&paste(&files)).unwrap());
    assert_eq!(&*received.borrow(), &["notes.txt", "dates.csv"]);
    assert_eq!(&*delivered.borrow(), &["March release"]);
    drop(listener);
    assert!(field.dispatch_event(&paste(&files)).unwrap());
    host.remove();
}
