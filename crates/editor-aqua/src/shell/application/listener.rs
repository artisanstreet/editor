use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{ClipboardEvent, DataTransfer, Event, EventTarget, HtmlCanvasElement, Node};

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Capture,
    Bubble,
}

pub(crate) struct Listener {
    target: EventTarget,
    name: &'static str,
    phase: Phase,
    callback: Closure<dyn FnMut(Event)>,
}

impl Listener {
    pub(super) fn paste(
        canvas: &HtmlCanvasElement,
        proxy: Option<&EventTarget>,
        mut accept: impl FnMut(&DataTransfer) -> bool + 'static,
    ) -> Result<Self, JsValue> {
        let document = canvas
            .owner_document()
            .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
        let canvas = canvas.clone();
        let proxy = proxy.cloned();
        Self::install_in(
            Phase::Capture,
            document.unchecked_ref(),
            "paste",
            move |event| {
                let (Some(target), Some(data)) = (
                    event.target(),
                    event.unchecked_ref::<ClipboardEvent>().clipboard_data(),
                ) else {
                    return;
                };
                let editor = target == *canvas.unchecked_ref::<EventTarget>()
                    || proxy.as_ref() == Some(&target);
                let mirrored_file = || {
                    canvas.parent_element().is_some_and(|host| {
                        host.has_attribute("data-aqua-host")
                            && host.contains(target.dyn_ref::<Node>())
                    }) && data.files().is_some_and(|files| files.length() > 0)
                };
                if !event.default_prevented() && (editor || mirrored_file()) && accept(&data) {
                    event.prevent_default();
                    event.stop_propagation();
                }
            },
        )
    }

    pub(crate) fn install(
        target: &EventTarget,
        name: &'static str,
        callback: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        Self::install_in(Phase::Bubble, target, name, callback)
    }

    pub(super) fn install_in(
        phase: Phase,
        target: &EventTarget,
        name: &'static str,
        callback: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        let callback = Closure::new(callback);
        target.add_event_listener_with_callback_and_bool(
            name,
            callback.as_ref().unchecked_ref(),
            matches!(phase, Phase::Capture),
        )?;
        Ok(Self {
            target: target.clone(),
            name,
            phase,
            callback,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Err(error) = self.target.remove_event_listener_with_callback_and_bool(
            self.name,
            self.callback.as_ref().unchecked_ref(),
            matches!(self.phase, Phase::Capture),
        ) {
            web_sys::console::warn_1(&error);
        }
    }
}
