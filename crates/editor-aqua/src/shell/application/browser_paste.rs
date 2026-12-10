use aqua_ui::input::PasteImage;
use std::io::Cursor;

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(super) enum DecodeError {
    #[error("clipboard image exceeds the byte limit")]
    TooLarge,
    #[error("detect clipboard image format")]
    Format(#[source] std::io::Error),
    #[error("read clipboard image dimensions")]
    Dimensions(#[source] image::ImageError),
    #[error("clipboard image dimensions {width}×{height} exceed the pixel limit")]
    PixelLimit { width: u32, height: u32 },
    #[error("decode clipboard image")]
    Pixels(#[source] image::ImageError),
}

pub(super) fn decode(bytes: &[u8]) -> Result<PasteImage, DecodeError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let reader = || image::ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    let (width, height) = reader()
        .map_err(DecodeError::Format)?
        .into_dimensions()
        .map_err(DecodeError::Dimensions)?;
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(DecodeError::PixelLimit { width, height });
    }
    let mut reader = reader().map_err(DecodeError::Format)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    let pixels = reader.decode().map_err(DecodeError::Pixels)?.into_rgba8();
    Ok(
        PasteImage::new(width as usize, height as usize, pixels.into_raw().into())
            .expect("invariant: decoded clipboard image has its declared RGBA dimensions"),
    )
}

#[cfg(target_arch = "wasm32")]
pub(super) use browser::BrowserPaste;

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::super::browser_input::Listener;
    use super::{MAX_FILE_BYTES, decode};
    use aqua::mailbox::{Mailbox, SendError, Sender};
    use aqua::prelude::NodeId;
    use aqua_ui::input::ClipboardPaste;
    use std::{cell::RefCell, num::NonZeroUsize, rc::Rc};
    use tokio::sync::mpsc;
    use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{Event, EventTarget, js_sys};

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

        #[wasm_bindgen(method, getter)]
        fn size(this: &ClipboardFile) -> f64;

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

    enum Request {
        Paste {
            target: NodeId,
            text: Option<String>,
            images: Vec<ClipboardFile>,
        },
        Drop {
            text: Option<String>,
            images: Vec<ClipboardFile>,
        },
        Cut(CutTarget),
    }

    enum Delivery {
        Paste {
            target: NodeId,
            pastes: Vec<ClipboardPaste>,
        },
        Drop(Vec<ClipboardPaste>),
        Cut(CutTarget),
    }

    fn carries_content(transfer: &Transfer) -> bool {
        transfer.types().iter().any(|kind| {
            kind.as_string()
                .is_some_and(|kind| kind == "Files" || kind == "text/plain")
        })
    }

    fn images_of(transfer: &Transfer) -> Vec<ClipboardFile> {
        let files = transfer.files();
        (0..files.length())
            .filter_map(|index| files.item(index))
            .filter(|file| file.mime().starts_with("image/"))
            .collect()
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
        pub(crate) fn install(targets: &[&EventTarget]) -> Result<Self, JsValue> {
            let snapshot = Rc::new(RefCell::new(Snapshot::default()));
            let ready = Mailbox::new(
                NonZeroUsize::new(16).expect("invariant: nonzero clipboard queue capacity"),
            );
            let (requests, receiver) = mpsc::channel(16);
            let mut listeners = Vec::new();
            for target in targets {
                let snapshot = Rc::clone(&snapshot);
                let requests = requests.clone();
                listeners.push(Listener::install(target, "paste", move |event| {
                    let data = event.unchecked_ref::<PasteEvent>().data();
                    let (Some(node), Some(data)) = (snapshot.borrow().focus, data) else {
                        return;
                    };
                    let text = text_of(&data);
                    let images = images_of(&data);
                    if images.is_empty() && text.is_none() {
                        return;
                    }
                    match requests.try_send(Request::Paste {
                        target: node,
                        text,
                        images,
                    }) {
                        Ok(()) => event.prevent_default(),
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            tracing::warn!("browser paste request queue is full");
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                    }
                })?);
            }
            for target in targets {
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
            if let Some(canvas) = targets.first() {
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
                    let images = images_of(&transfer);
                    let text = images.is_empty().then(|| text_of(&transfer)).flatten();
                    if images.is_empty() && text.is_none() {
                        return;
                    }
                    match requests.try_send(Request::Drop { text, images }) {
                        Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            tracing::warn!("browser drop request queue is full");
                        }
                    }
                })?);
            }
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

        pub(crate) fn deliver(&mut self, ui: &mut aqua::UiApp) -> bool {
            let mut changed = false;
            for delivery in self.ready.drain() {
                match delivery {
                    Delivery::Paste { target, pastes } if ui.tree().focused() == Some(target) => {
                        for paste in pastes {
                            changed |= ui.paste_clipboard(paste);
                        }
                    }
                    Delivery::Drop(pastes) => {
                        let Some(target) = composer_editor(ui) else {
                            tracing::warn!("dropped content has no composer to land in");
                            continue;
                        };
                        changed |= ui.tree_mut().set_focused(Some(target));
                        for paste in pastes {
                            changed |= ui.paste_clipboard(paste);
                        }
                    }
                    Delivery::Cut(target) if target.matches(ui) => {
                        changed |= ui
                            .cut_external_selection()
                            .unwrap_or_else(|| ui.delete_selected_text());
                    }
                    Delivery::Paste { .. } | Delivery::Cut(_) => {}
                }
            }
            changed
        }
    }

    async fn read_in_order(mut requests: mpsc::Receiver<Request>, ready: Sender<Delivery>) {
        while let Some(request) = requests.recv().await {
            let delivery = match request {
                Request::Cut(target) => Delivery::Cut(target),
                Request::Drop { text, images } => Delivery::Drop(read_paste(text, images).await),
                Request::Paste {
                    target,
                    text,
                    images,
                } => Delivery::Paste {
                    target,
                    pastes: read_paste(text, images).await,
                },
            };
            match ready.send(delivery) {
                Ok(()) => {}
                Err(SendError::Closed(_)) => break,
                Err(SendError::Full(_)) => tracing::warn!("browser paste delivery queue is full"),
            }
        }
    }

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
        #[error("clipboard image exceeds the byte limit")]
        TooLarge,
        #[error("read clipboard image from the browser: {0:?}")]
        Browser(JsValue),
        #[error(transparent)]
        Decode(#[from] super::DecodeError),
    }

    async fn decode_file(file: &ClipboardFile) -> Result<aqua_ui::input::PasteImage, ReadError> {
        #[expect(
            clippy::cast_precision_loss,
            reason = "the 32 MiB limit is exact in an f64"
        )]
        let limit = MAX_FILE_BYTES as f64;
        if file.size() > limit {
            return Err(ReadError::TooLarge);
        }
        let buffer = JsFuture::from(file.read().map_err(ReadError::Browser)?)
            .await
            .map_err(ReadError::Browser)?;
        Ok(decode(&js_sys::Uint8Array::new(&buffer).to_vec())?)
    }
}
