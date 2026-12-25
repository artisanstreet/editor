use super::{
    encode,
    file_upload::{Intake, PickRefusal, PickedFile},
};
use editor_core::delivery::{Delivery, DeliverySender};
use std::num::NonZeroUsize;
use wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{File, HtmlInputElement};

pub(crate) struct BrowserFiles {
    input: HtmlInputElement,
    _changed: Closure<dyn FnMut()>,
    picked: Delivery<PickedFile>,
}

impl Drop for BrowserFiles {
    fn drop(&mut self) {
        self.input.remove();
    }
}

impl BrowserFiles {
    pub(crate) fn install() -> Result<Self, JsValue> {
        let body = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.body())
            .ok_or_else(|| JsValue::from_str("the page has no body"))?;
        let input: HtmlInputElement = body
            .owner_document()
            .ok_or_else(|| JsValue::from_str("the page body has no document"))?
            .create_element("input")?
            .unchecked_into();
        input.set_type("file");
        input.set_multiple(true);
        input.set_hidden(true);
        body.append_child(&input)?;
        let picked = Delivery::new(
            NonZeroUsize::new(32).expect("invariant: the picked file capacity is non-zero"),
        );
        let changed = Closure::new({
            let input = input.clone();
            let sender = picked.sender();
            move || {
                let files = chosen(&input);
                input.set_value("");
                spawn_local(read_each(files, sender.clone()));
            }
        });
        input.add_event_listener_with_callback("change", changed.as_ref().unchecked_ref())?;
        Ok(Self {
            input,
            _changed: changed,
            picked,
        })
    }

    pub(crate) fn opener(&self) -> impl Fn() + 'static {
        let input = self.input.clone();
        move || input.click()
    }

    pub(crate) fn read(&self, files: Vec<File>) {
        spawn_local(read_each(files, self.picked.sender()));
    }

    pub(crate) fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.picked.wake_mailbox()
    }

    pub(crate) fn drain(&mut self) -> Vec<PickedFile> {
        self.picked.drain()
    }
}

fn chosen(input: &HtmlInputElement) -> Vec<File> {
    input.files().map_or_else(Vec::new, |files| {
        (0..files.length())
            .filter_map(|index| files.get(index))
            .collect()
    })
}

async fn read_each(files: Vec<File>, sender: DeliverySender<PickedFile>) {
    for file in files {
        sender.offer(read(&file).await).await;
    }
}

async fn read(file: &File) -> PickedFile {
    let name = file.name();
    let bytes = whole_bytes(file.size());
    let intake = Intake::of(&file.type_(), bytes);
    if intake == Intake::TooLarge {
        return PickedFile::Refused {
            name,
            reason: PickRefusal::TooLarge { bytes },
        };
    }
    let contents = match JsFuture::from(file.array_buffer()).await {
        Ok(buffer) => js_sys::Uint8Array::new(&buffer).to_vec(),
        Err(error) => {
            return PickedFile::Refused {
                name,
                reason: PickRefusal::Unreadable {
                    reason: format!("{error:?}"),
                },
            };
        }
    };
    if matches!(intake, Intake::Picture | Intake::OversizedPicture) {
        match encode::clipboard(&contents) {
            Ok(image) => return PickedFile::Image { name, image },
            Err(error) => {
                tracing::debug!(error = %diagnostics::chain(&error), "attaching an image the Editor can't show as a file");
            }
        }
    }
    match intake.undecoded() {
        Intake::File => PickedFile::File { name, contents },
        Intake::TooLarge => PickedFile::Refused {
            name,
            reason: PickRefusal::TooLarge { bytes },
        },
        Intake::Picture | Intake::OversizedPicture => {
            unreachable!("invariant: an undecoded file is attached or refused")
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the browser reports a file's size as a whole, non-negative double"
)]
const fn whole_bytes(size: f64) -> u64 {
    size as u64
}
