use super::{Action, Edit, picture::Encoded};
use editor_core::Problem;
use std::rc::Rc;
use wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::HtmlInputElement;

const INPUT_ID: &str = "artisan-profile-picture";

pub(super) fn open(announce: Rc<dyn Fn(Action)>) -> Result<(), JsValue> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("the page has no document"))?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("the page has no body"))?;
    if let Some(stale) = document.get_element_by_id(INPUT_ID) {
        stale.remove();
    }
    let input: HtmlInputElement = document.create_element("input")?.unchecked_into();
    input.set_id(INPUT_ID);
    input.set_type("file");
    input.set_accept("image/png,image/jpeg,image/webp");
    input.set_hidden(true);
    body.append_child(&input)?;
    let changed = Closure::once_into_js({
        let input = input.clone();
        move || {
            let file = input.files().and_then(|files| files.get(0));
            input.remove();
            if let Some(file) = file {
                announce(Action::Open(Edit::Picture));
                spawn_local(async move {
                    let read = JsFuture::from(file.array_buffer())
                        .await
                        .map(|buffer| Encoded::new(js_sys::Uint8Array::new(&buffer).to_vec()))
                        .map_err(|error| {
                            Problem::detailed("Couldn’t open the picture.", format!("{error:?}"))
                        });
                    announce(Action::Picked(read));
                });
            }
        }
    });
    input.add_event_listener_with_callback("change", changed.unchecked_ref())?;
    let cancelled = Closure::once_into_js({
        let input = input.clone();
        move || input.remove()
    });
    input.add_event_listener_with_callback("cancel", cancelled.unchecked_ref())?;
    input.click();
    Ok(())
}
