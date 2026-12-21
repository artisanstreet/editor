use aqua::{
    AppCtx, UiApp,
    mailbox::{Mailbox, SendError, Sender},
};
use aqua_core::{ImeEvent, InputEvent, NodeId};
use aqua_ui::tree::NodeKind;
use std::{cell::Cell, num::NonZeroUsize, rc::Rc};
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};
use web_sys::{
    Event, EventTarget, HtmlCanvasElement, HtmlElement, KeyboardEvent, MouseEvent, js_sys,
};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = HtmlElement, js_name = HTMLTextAreaElement)]
    #[derive(Clone)]
    type TextArea;

    #[wasm_bindgen(method, getter)]
    fn value(this: &TextArea) -> String;

    #[wasm_bindgen(method, setter)]
    fn set_value(this: &TextArea, value: &str);

    #[wasm_bindgen(extends = Event, js_name = CompositionEvent)]
    type Composition;

    #[wasm_bindgen(method, getter)]
    fn data(this: &Composition) -> String;

    #[wasm_bindgen(extends = Event, js_name = InputEvent)]
    type TextInput;

    #[wasm_bindgen(method, getter, js_name = inputType)]
    fn input_type(this: &TextInput) -> String;

    #[wasm_bindgen(extends = Event, js_name = FocusEvent)]
    type FocusChange;

    #[wasm_bindgen(constructor, catch, js_class = "FocusEvent")]
    fn new(name: &str, init: &JsValue) -> Result<FocusChange, JsValue>;

    #[wasm_bindgen(method, getter, js_name = relatedTarget)]
    fn related_target(this: &FocusChange) -> Option<EventTarget>;

    #[wasm_bindgen(extends = Event, js_name = KeyboardEvent)]
    type ForwardedKey;

    #[wasm_bindgen(constructor, catch, js_class = "KeyboardEvent")]
    fn new(name: &str, original: &JsValue) -> Result<ForwardedKey, JsValue>;
}

#[derive(Clone, Copy)]
enum Phase {
    Capture,
    Bubble,
}

pub(in crate::shell) struct Listener {
    target: EventTarget,
    name: &'static str,
    phase: Phase,
    callback: Closure<dyn FnMut(Event)>,
}

impl Listener {
    pub(in crate::shell) fn install(
        target: &EventTarget,
        name: &'static str,
        callback: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        Self::install_in(Phase::Bubble, target, name, callback)
    }

    fn install_in(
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

struct Proxy(TextArea);

impl Drop for Proxy {
    fn drop(&mut self) {
        self.0.remove();
    }
}

pub(super) struct BrowserInput {
    canvas: HtmlCanvasElement,
    proxy: Proxy,
    focus: Rc<Cell<Option<NodeId>>>,
    queue: Mailbox<(NodeId, InputEvent)>,
    _listeners: Vec<Listener>,
}

impl BrowserInput {
    #[expect(
        clippy::too_many_lines,
        reason = "one place wires every browser listener the canvas input needs"
    )]
    pub(super) fn install(canvas: HtmlCanvasElement) -> Result<Self, JsValue> {
        let document = canvas
            .owner_document()
            .ok_or_else(|| JsValue::from_str("Editor canvas has no document"))?;
        let parent = canvas
            .parent_element()
            .ok_or_else(|| JsValue::from_str("Editor canvas has no parent"))?;
        let proxy = Proxy(document.create_element("textarea")?.unchecked_into());
        proxy.0.set_attribute("tabindex", "-1")?;
        proxy.0.set_attribute("aria-label", "Artisan text input")?;
        proxy.0.set_attribute("autocomplete", "off")?;
        proxy.0.set_attribute("spellcheck", "false")?;
        proxy.0.set_attribute("style", "position:fixed;left:0;top:0;width:1px;height:1px;padding:0;opacity:0;pointer-events:none;font-size:16px")?;
        parent.append_child(&proxy.0)?;
        let focus = Rc::new(Cell::new(None));
        let composing = Rc::new(Cell::new(false));
        let queue = Mailbox::new(
            NonZeroUsize::new(128).expect("invariant: text input queue capacity is nonzero"),
        );
        let mut listeners = Vec::new();
        let target = proxy.0.unchecked_ref();
        for name in [
            "compositionstart",
            "compositionupdate",
            "compositionend",
            "input",
        ] {
            let focused = Rc::clone(&focus);
            let composing = Rc::clone(&composing);
            let sender = queue.sender();
            let proxy = proxy.0.clone();
            listeners.push(Listener::install(target, name, move |event| {
                let Some(node) = focused.get() else { return };
                let input = match name {
                    "compositionstart" => {
                        composing.set(true);
                        InputEvent::Ime(ImeEvent::Start)
                    }
                    "compositionupdate" => InputEvent::Ime(ImeEvent::Update {
                        clauses: Vec::new(),
                        marked: event.unchecked_ref::<Composition>().data(),
                        cursor: None,
                    }),
                    "compositionend" => {
                        composing.set(false);
                        proxy.set_value("");
                        let text = event.unchecked_ref::<Composition>().data();
                        InputEvent::Ime(if text.is_empty() {
                            ImeEvent::Cancel
                        } else {
                            ImeEvent::Commit { text }
                        })
                    }
                    "input" => {
                        if composing.get() {
                            return;
                        }
                        let text = proxy.value();
                        proxy.set_value("");
                        let kind = event.unchecked_ref::<TextInput>().input_type();
                        if text.is_empty()
                            || matches!(
                                kind.as_str(),
                                "insertCompositionText" | "insertFromComposition"
                            )
                        {
                            return;
                        }
                        InputEvent::TextInput { text }
                    }
                    _ => unreachable!("invariant: known browser text event"),
                };
                send(&sender, node, input);
            })?);
        }
        for name in ["keydown", "keyup"] {
            let canvas = canvas.clone();
            listeners.push(Listener::install(target, name, move |event| {
                let key = event.unchecked_ref::<KeyboardEvent>();
                if key.is_composing() || key.key_code() == 229 || key.get_modifier_state("AltGraph")
                {
                    return;
                }
                let alias = shortcut_key(key);
                let label = key.key();
                let inserts = !key.ctrl_key()
                    && !key.meta_key()
                    && (label == "Dead" || label.chars().count() == 1);
                if inserts && alias.is_none() {
                    return;
                }
                forward(&canvas, name, key, alias);
            })?);
        }
        listeners.push(Listener::install(canvas.unchecked_ref(), "keydown", {
            let canvas = canvas.clone();
            move |event| {
                let key = event.unchecked_ref::<KeyboardEvent>();
                if let Some(alias) = shortcut_key(key)
                    && key.key() != alias
                {
                    event.stop_immediate_propagation();
                    forward(&canvas, "keydown", key, Some(alias));
                }
            }
        })?);
        listeners.push(Listener::install(canvas.unchecked_ref(), "focusout", {
            let proxy: EventTarget = proxy.0.clone().unchecked_into();
            move |event| {
                if event
                    .dyn_ref::<FocusChange>()
                    .and_then(FocusChange::related_target)
                    .as_ref()
                    == Some(&proxy)
                {
                    event.stop_immediate_propagation();
                }
            }
        })?);
        listeners.push(Listener::install(target, "focus", {
            let canvas = canvas.clone();
            move |event| {
                let canvas_target: &EventTarget = canvas.unchecked_ref();
                let previous = event.unchecked_ref::<FocusChange>().related_target();
                if previous.as_ref() != Some(canvas_target)
                    && let Err(error) = cross_host(&canvas, "focusin", previous.as_ref())
                {
                    web_sys::console::warn_1(&error);
                }
            }
        })?);
        listeners.push(Listener::install(target, "blur", {
            let canvas = canvas.clone();
            let focused = Rc::clone(&focus);
            let sender = queue.sender();
            let proxy = proxy.0.clone();
            move |event| {
                if composing.replace(false) {
                    if let Some(node) = focused.get() {
                        send(&sender, node, InputEvent::Ime(ImeEvent::Cancel));
                    }
                    proxy.set_value("");
                }
                let canvas_target: &EventTarget = canvas.unchecked_ref();
                let next = event.unchecked_ref::<FocusChange>().related_target();
                if next.as_ref() != Some(canvas_target)
                    && let Err(error) = cross_host(&canvas, "focusout", next.as_ref())
                {
                    web_sys::console::warn_1(&error);
                }
            }
        })?);
        listeners.extend(drop_clicks_already_taken_as_taps(document.unchecked_ref())?);
        Ok(Self {
            canvas,
            proxy,
            focus,
            queue,
            _listeners: listeners,
        })
    }

    pub(super) fn clipboard_target(&self) -> &EventTarget {
        self.proxy.0.unchecked_ref()
    }

    pub(super) fn bind(&self, ctx: &AppCtx<'_>, id: aqua::prelude::AquaWindowId) {
        ctx.bind_mailbox(id, &self.queue);
    }

    pub(super) fn drain(&mut self) -> Vec<(NodeId, InputEvent)> {
        self.queue.drain()
    }

    pub(super) fn sync(&self, ui: &UiApp) {
        let tree = ui.tree();
        let focused = tree.focused().filter(|node| {
            tree.get(*node).is_some_and(
                |record| matches!(&record.kind, NodeKind::Text(text) if text.is_editable()),
            )
        });
        self.focus.set(focused);
        let Some(document) = self.canvas.owner_document() else {
            return;
        };
        let active = document.active_element();
        let canvas: &web_sys::Element = self.canvas.unchecked_ref();
        let proxy: &web_sys::Element = self.proxy.0.unchecked_ref();
        if active.as_ref() == Some(canvas) && focused.is_some()
            || active.as_ref() == Some(proxy) && focused.is_none()
        {
            let canvas = self.canvas.clone();
            let proxy = self.proxy.0.clone();
            let focus = Rc::clone(&self.focus);
            wasm_bindgen_futures::spawn_local(async move {
                let active = document.active_element();
                let canvas_element: &web_sys::Element = canvas.unchecked_ref();
                let proxy_element: &web_sys::Element = proxy.unchecked_ref();
                let result = match focus.get() {
                    Some(_) if active.as_ref() == Some(canvas_element) => proxy.focus(),
                    None if active.as_ref() == Some(proxy_element) => canvas.focus(),
                    _ => return,
                };
                if let Err(error) = result {
                    web_sys::console::warn_1(&error);
                }
            });
        }
    }
}

fn drop_clicks_already_taken_as_taps(document: &EventTarget) -> Result<[Listener; 3], JsValue> {
    let place = |event: &Event| {
        let mouse = event.unchecked_ref::<MouseEvent>();
        (mouse.client_x(), mouse.client_y())
    };
    let taken = Rc::new(Cell::new(None));
    Ok([
        Listener::install_in(Phase::Capture, document, "pointerdown", {
            let taken = Rc::clone(&taken);
            move |_| taken.set(None)
        })?,
        Listener::install(document, "pointerup", {
            let taken = Rc::clone(&taken);
            move |event| taken.set(event.default_prevented().then(|| place(&event)))
        })?,
        Listener::install_in(Phase::Capture, document, "click", move |event| {
            if taken.take() == Some(place(&event)) {
                event.prevent_default();
                event.stop_propagation();
            }
        })?,
    ])
}

fn send(sender: &Sender<(NodeId, InputEvent)>, node: NodeId, event: InputEvent) {
    match sender.send((node, event)) {
        Ok(()) | Err(SendError::Closed(_)) => {}
        Err(SendError::Full(_)) => tracing::warn!("browser text input queue is full"),
    }
}

fn cross_host(
    canvas: &HtmlCanvasElement,
    name: &str,
    other: Option<&EventTarget>,
) -> Result<bool, JsValue> {
    let init = js_sys::Object::new();
    js_sys::Reflect::set(&init, &JsValue::from_str("bubbles"), &JsValue::TRUE)?;
    if let Some(other) = other {
        js_sys::Reflect::set(&init, &JsValue::from_str("relatedTarget"), other)?;
    }
    let crossing = FocusChange::new(name, init.as_ref())?;
    canvas.dispatch_event(&crossing)
}

fn shortcut_key(key: &KeyboardEvent) -> Option<&'static str> {
    if !key.alt_key()
        || !(key.ctrl_key() || key.meta_key())
        || key.get_modifier_state("AltGraph")
        || key.is_composing()
    {
        return None;
    }
    Some(match key.code().as_str() {
        "KeyN" => "n",
        "KeyK" => "k",
        "KeyF" => "f",
        "KeyB" => "b",
        "Comma" => ",",
        "Equal" => "=",
        "Minus" => "-",
        "Digit0" => "0",
        "Digit1" => "1",
        "Digit2" => "2",
        "Digit3" => "3",
        "Digit4" => "4",
        "Digit5" => "5",
        "Digit6" => "6",
        "Digit7" => "7",
        "Digit8" => "8",
        "Digit9" => "9",
        _ => return None,
    })
}

fn forward(canvas: &HtmlCanvasElement, name: &str, key: &KeyboardEvent, alias: Option<&str>) {
    let dispatch = || {
        let Some(alias) = alias else {
            let forwarded = ForwardedKey::new(name, key.as_ref())?;
            return canvas.dispatch_event(&forwarded);
        };
        let init = js_sys::Object::new();
        for (property, value) in [
            ("key", JsValue::from_str(alias)),
            ("code", JsValue::from_str(&key.code())),
            ("ctrlKey", JsValue::from_bool(key.ctrl_key())),
            ("altKey", JsValue::from_bool(key.alt_key())),
            ("metaKey", JsValue::from_bool(key.meta_key())),
            ("shiftKey", JsValue::from_bool(key.shift_key())),
            ("repeat", JsValue::from_bool(key.repeat())),
            ("cancelable", JsValue::TRUE),
        ] {
            js_sys::Reflect::set(&init, &JsValue::from_str(property), &value)?;
        }
        let forwarded = ForwardedKey::new(name, init.as_ref())?;
        canvas.dispatch_event(&forwarded)
    };
    match dispatch() {
        Ok(false) => key.prevent_default(),
        Ok(true) => {}
        Err(error) => web_sys::console::warn_1(&error),
    }
}
