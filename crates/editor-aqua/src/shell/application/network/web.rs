use super::Path;
use std::cell::RefCell;
use wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use web_sys::{EventTarget, Window, js_sys};

fn window() -> Window {
    web_sys::window().expect("invariant: the web Editor runs in a browser window")
}

pub(super) fn hidden() -> bool {
    window()
        .document()
        .is_some_and(|document| document.hidden())
}

fn interface(target: &EventTarget) -> Option<String> {
    match js_sys::Reflect::get(target, &JsValue::from_str("type")) {
        Ok(value) => value.as_string(),
        Err(error) => {
            web_sys::console::warn_1(&error);
            None
        }
    }
}

struct Binding {
    target: EventTarget,
    event: &'static str,
    handler: Closure<dyn FnMut()>,
}

impl Drop for Binding {
    fn drop(&mut self) {
        if let Err(error) = self
            .target
            .remove_event_listener_with_callback(self.event, self.handler.as_ref().unchecked_ref())
        {
            web_sys::console::warn_1(&error);
        }
    }
}

#[derive(Default)]
pub(super) struct Listener(Vec<Binding>);

impl Listener {
    pub(super) fn new(path: Path) -> Self {
        let mut listener = Self::default();
        let window = window();
        let navigator = window.navigator();
        path.update(navigator.on_line());
        for event in ["online", "offline"] {
            let path = path.clone();
            listener.bind(&window, event, move || path.update(event == "online"));
        }
        match js_sys::Reflect::get(&navigator, &JsValue::from_str("connection")) {
            Ok(value) => {
                if let Some(target) = value.dyn_ref::<EventTarget>() {
                    let last = RefCell::new(interface(target));
                    let source = target.clone();
                    listener.bind(target, "change", move || {
                        let next = interface(&source);
                        if *last.borrow() != next {
                            last.replace(next);
                            path.update(navigator.on_line());
                        }
                    });
                }
            }
            Err(error) => web_sys::console::warn_1(&error),
        }
        listener
    }

    fn bind(&mut self, target: &EventTarget, event: &'static str, apply: impl FnMut() + 'static) {
        let handler: Closure<dyn FnMut()> = Closure::new(apply);
        match target.add_event_listener_with_callback(event, handler.as_ref().unchecked_ref()) {
            Ok(()) => self.0.push(Binding {
                target: target.clone(),
                event,
                handler,
            }),
            Err(error) => web_sys::console::warn_1(&error),
        }
    }
}
