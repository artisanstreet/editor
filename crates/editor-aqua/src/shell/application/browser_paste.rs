pub(super) use editor_composer::encode::{EncodeError as DecodeError, clipboard as decode};

#[cfg(target_arch = "wasm32")]
pub(super) use browser::BrowserPaste;

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::super::listener::Listener;
    use super::decode;
    use aqua::mailbox::{Mailbox, SendError, Sender};
    use aqua::prelude::NodeId;
    use aqua_ui::input::ClipboardPaste;
    use std::{cell::RefCell, num::NonZeroUsize, rc::Rc};
    use tokio::sync::mpsc;
    use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{Event, EventTarget, HtmlCanvasElement, js_sys};

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(extends = Event, js_name = ClipboardEvent)]
        type PasteEvent;

        #[wasm_bindgen(method, getter, js_name = clipboardData)]
        fn data(this: &PasteEvent) -> Option<Transfer>;

        #[wasm_bindgen(extends = Event, js_name = DragEvent)]
        type DropEvent;

        #[wasm_bindgen(method, getter, js_name = dataTransfer)]
        fn transfer(this: &DropEvent) -> Option<Transfer>;

        #[wasm_bindgen(js_name = DataTransfer)]
        type Transfer;

        #[wasm_bindgen(method, getter)]
        fn types(this: &Transfer) -> js_sys::Array;

        #[wasm_bindgen(method, setter, js_name = dropEffect)]
        fn set_drop_effect(this: &Transfer, effect: &str);

        #[wasm_bindgen(method, catch, js_name = getData)]
        fn text(this: &Transfer, format: &str) -> Result<String, JsValue>;

        #[wasm_bindgen(method, catch, js_name = setData)]
        fn set_text(this: &Transfer, format: &str, value: &str) -> Result<(), JsValue>;

        #[wasm_bindgen(method, getter)]
        fn files(this: &Transfer) -> Files;

        #[wasm_bindgen(js_name = FileList)]
        type Files;

        #[wasm_bindgen(method, getter)]
        fn length(this: &Files) -> u32;

        #[wasm_bindgen(method)]
        fn item(this: &Files, index: u32) -> Option<ClipboardFile>;

        #[wasm_bindgen(js_name = File)]
        type ClipboardFile;

        #[wasm_bindgen(method, getter, js_name = type)]
        fn mime(this: &ClipboardFile) -> String;

        #[wasm_bindgen(method, catch, js_name = arrayBuffer)]
        fn read(this: &ClipboardFile) -> Result<js_sys::Promise, JsValue>;
    }

    pub(crate) struct BrowserPaste {
        _listeners: Vec<Listener>,
        snapshot: Rc<RefCell<Snapshot>>,
        ready: Mailbox<Delivery>,
    }

    #[derive(Default)]
    struct Snapshot {
        focus: Option<NodeId>,
        selection: Option<String>,
        cut: Option<CutTarget>,
    }

    #[derive(Clone)]
    struct CutTarget {
        node: NodeId,
        selection: aqua_text::Selection,
        value: std::sync::Arc<str>,
    }

    impl CutTarget {
        fn current(ui: &aqua::UiApp) -> Option<Self> {
            use aqua_ui::tree::{NodeKind, TextBacking};
            let tree = ui.tree();
            let node = tree.focused()?;
            let NodeKind::Text(text) = &tree.get(node)?.kind else {
                return None;
            };
            let TextBacking::Editable(editor) = &text.backing else {
                return None;
            };
            let selection = editor.selection();
            (!selection.is_caret()).then(|| Self {
                node,
                selection,
                value: editor.text().into(),
            })
        }

        fn matches(&self, ui: &aqua::UiApp) -> bool {
            Self::current(ui).is_some_and(|current| {
                self.node == current.node
                    && self.selection == current.selection
                    && self.value == current.value
            })
        }
    }

    struct Carried {
        text: Option<String>,
        images: Vec<ClipboardFile>,
        files: Vec<web_sys::File>,
    }

    impl Carried {
        fn of(transfer: &Transfer) -> Self {
            let carried = transfer.files();
            let (images, files): (Vec<_>, Vec<_>) = (0..carried.length())
                .filter_map(|index| carried.item(index))
                .partition(|file| editor_composer::file_upload::is_picture(&file.mime()));
            Self {
                text: files.is_empty().then(|| text_of(transfer)).flatten(),
                images,
                files: files.into_iter().map(JsCast::unchecked_into).collect(),
            }
        }

        fn is_empty(&self) -> bool {
            self.text.is_none() && self.images.is_empty() && self.files.is_empty()
        }
    }

    enum Request {
        Paste { target: NodeId, carried: Carried },
        Drop(Carried),
        Cut(CutTarget),
    }

    enum Delivery {
        Paste {
            target: NodeId,
            pastes: Vec<ClipboardPaste>,
            files: Vec<web_sys::File>,
        },
        Drop {
            pastes: Vec<ClipboardPaste>,
            files: Vec<web_sys::File>,
        },
        Cut(CutTarget),
    }

    #[derive(Default)]
    pub(crate) struct Delivered {
        pub(crate) changed: bool,
        pub(crate) files: Vec<web_sys::File>,
    }

    fn carries_content(transfer: &Transfer) -> bool {
        transfer.types().iter().any(|kind| {
            kind.as_string()
                .is_some_and(|kind| kind == "Files" || kind == "text/plain")
        })
    }

    fn text_of(transfer: &Transfer) -> Option<String> {
        match transfer.text("text/plain") {
            Ok(text) if !text.is_empty() => Some(text),
            Ok(_) => None,
            Err(error) => {
                web_sys::console::warn_1(&error);
                None
            }
        }
    }

    fn composer_editor(ui: &aqua::UiApp) -> Option<NodeId> {
        use aqua_ui::tree::NodeKind;
        let tree = ui.tree();
        let editable = |node: NodeId| {
            tree.get(node).is_some_and(
                |record| matches!(&record.kind, NodeKind::Text(text) if text.is_editable()),
            )
        };
        if let Some(focused) = tree.focused().filter(|node| editable(*node)) {
            return Some(focused);
        }
        let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("composer"));
        let mut pending = vec![tree.sole_node_with_key(key)?];
        while let Some(node) = pending.pop() {
            if editable(node) {
                return Some(node);
            }
            if let Some(record) = tree.get(node) {
                pending.extend(record.children.iter().rev().copied());
            }
        }
        None
    }

    impl BrowserPaste {
        pub(crate) fn install(
            canvas: &HtmlCanvasElement,
            proxy: Option<&EventTarget>,
        ) -> Result<Self, JsValue> {
            let snapshot = Rc::new(RefCell::new(Snapshot::default()));
            let ready = Mailbox::new(
                NonZeroUsize::new(16).expect("invariant: nonzero clipboard queue capacity"),
            );
            let (requests, receiver) = mpsc::channel(16);
            let mut listeners = Vec::new();
            listeners.push(Listener::paste(canvas, proxy, {
                let snapshot = Rc::clone(&snapshot);
                let requests = requests.clone();
                move |data| {
                    let Some(node) = snapshot.borrow().focus else {
                        return false;
                    };
                    let carried = Carried::of(data.unchecked_ref());
                    if carried.is_empty() {
                        return false;
                    }
                    match requests.try_send(Request::Paste {
                        target: node,
                        carried,
                    }) {
                        Ok(()) => true,
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            tracing::warn!("browser paste request queue is full");
                            false
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => false,
                    }
                }
            })?);
            let canvas = canvas.unchecked_ref::<EventTarget>();
            for target in std::iter::once(canvas).chain(proxy) {
                for name in ["copy", "cut"] {
                    let snapshot = Rc::clone(&snapshot);
                    let requests = requests.clone();
                    listeners.push(Listener::install(target, name, move |event| {
                        let snapshot = snapshot.borrow();
                        let (Some(text), Some(data)) = (
                            snapshot.selection.as_ref(),
                            event.unchecked_ref::<PasteEvent>().data(),
                        ) else {
                            return;
                        };
                        if let Err(error) = data.set_text("text/plain", text) {
                            web_sys::console::warn_1(&error);
                            return;
                        }
                        event.prevent_default();
                        event.stop_propagation();
                        if name == "cut"
                            && let Some(target) = &snapshot.cut
                        {
                            match requests.try_send(Request::Cut(target.clone())) {
                                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    tracing::warn!("browser clipboard request queue is full");
                                }
                            }
                        }
                    })?);
                }
            }
            listeners.push(Listener::install(canvas, "dragover", move |event| {
                let Some(transfer) = event.unchecked_ref::<DropEvent>().transfer() else {
                    return;
                };
                if carries_content(&transfer) {
                    event.prevent_default();
                    transfer.set_drop_effect("copy");
                }
            })?);
            listeners.push(Listener::install(canvas, "drop", move |event| {
                event.prevent_default();
                let Some(transfer) = event.unchecked_ref::<DropEvent>().transfer() else {
                    return;
                };
                let mut carried = Carried::of(&transfer);
                if !carried.images.is_empty() {
                    carried.text = None;
                }
                if carried.is_empty() {
                    return;
                }
                match requests.try_send(Request::Drop(carried)) {
                    Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        tracing::warn!("browser drop request queue is full");
                    }
                }
            })?);
            spawn_local(read_in_order(receiver, ready.sender()));
            Ok(Self {
                _listeners: listeners,
                snapshot,
                ready,
            })
        }

        pub(crate) fn bind(&self, ctx: &aqua::AppCtx<'_>, id: aqua::prelude::AquaWindowId) {
            ctx.bind_mailbox(id, &self.ready);
        }

        pub(crate) fn sync(&self, ui: &aqua::UiApp) {
            *self.snapshot.borrow_mut() = Snapshot {
                focus: ui.tree().focused(),
                selection: ui.selected_text(),
                cut: CutTarget::current(ui),
            };
        }

        pub(crate) fn deliver(&mut self, ui: &mut aqua::UiApp) -> Delivered {
            let mut delivered = Delivered::default();
            for delivery in self.ready.drain() {
                match delivery {
                    Delivery::Paste {
                        target,
                        pastes,
                        files,
                    } if ui.tree().focused() == Some(target) => {
                        for paste in pastes {
                            delivered.changed |= ui.paste_clipboard(paste);
                        }
                        delivered.files.extend(files);
                    }
                    Delivery::Drop { pastes, files } => {
                        delivered.files.extend(files);
                        if pastes.is_empty() {
                            continue;
                        }
                        let Some(target) = composer_editor(ui) else {
                            tracing::warn!("dropped content has no composer to land in");
                            continue;
                        };
                        delivered.changed |= ui.tree_mut().set_focused(Some(target));
                        for paste in pastes {
                            delivered.changed |= ui.paste_clipboard(paste);
                        }
                    }
                    Delivery::Cut(target) if target.matches(ui) => {
                        delivered.changed |= ui
                            .cut_external_selection()
                            .unwrap_or_else(|| ui.delete_selected_text());
                    }
                    Delivery::Paste { .. } | Delivery::Cut(_) => {}
                }
            }
            delivered
        }
    }

    #[expect(
        clippy::future_not_send,
        reason = "Clipboard file requests hold browser Blob handles"
    )]
    async fn read_in_order(mut requests: mpsc::Receiver<Request>, ready: Sender<Delivery>) {
        while let Some(request) = requests.recv().await {
            let delivery = match request {
                Request::Cut(target) => Delivery::Cut(target),
                Request::Drop(carried) => Delivery::Drop {
                    pastes: read_paste(carried.text, carried.images).await,
                    files: carried.files,
                },
                Request::Paste { target, carried } => Delivery::Paste {
                    target,
                    pastes: read_paste(carried.text, carried.images).await,
                    files: carried.files,
                },
            };
            match ready.send(delivery) {
                Ok(()) => {}
                Err(SendError::Closed(_)) => break,
                Err(SendError::Full(_)) => tracing::warn!("browser paste delivery queue is full"),
            }
        }
    }

    #[expect(
        clippy::future_not_send,
        reason = "The pasted image list contains browser File handles"
    )]
    async fn read_paste(text: Option<String>, images: Vec<ClipboardFile>) -> Vec<ClipboardPaste> {
        let mut pastes = Vec::new();
        for file in images {
            match decode_file(&file).await {
                Ok(image) => pastes.push(ClipboardPaste {
                    image: Some(image),
                    ..ClipboardPaste::default()
                }),
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not paste browser image");
                }
            }
        }
        if let Some(text) = text {
            if pastes.is_empty() {
                pastes.push(ClipboardPaste::default());
            }
            pastes[0].text = Some(text.into());
        }
        pastes
    }

    #[derive(Debug, thiserror::Error)]
    enum ReadError {
        #[error("allocate {bytes} bytes for the clipboard image")]
        Allocate {
            bytes: usize,
            #[source]
            source: std::collections::TryReserveError,
        },
        #[error("read clipboard image from the browser: {0:?}")]
        Browser(JsValue),
        #[error(transparent)]
        Decode(#[from] super::DecodeError),
    }

    #[expect(
        clippy::future_not_send,
        reason = "The browser file read awaits a JavaScript Promise"
    )]
    async fn decode_file(file: &ClipboardFile) -> Result<aqua_ui::input::PasteImage, ReadError> {
        let buffer = JsFuture::from(file.read().map_err(ReadError::Browser)?)
            .await
            .map_err(ReadError::Browser)?;
        let source = js_sys::Uint8Array::new(&buffer);
        let bytes = source.length() as usize;
        let mut image = Vec::new();
        image
            .try_reserve_exact(bytes)
            .map_err(|source| ReadError::Allocate { bytes, source })?;
        image.resize(bytes, 0);
        source.copy_to(&mut image);
        Ok(decode(&image)?)
    }
}
