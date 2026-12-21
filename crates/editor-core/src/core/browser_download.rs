use web_sys::{
    js_sys,
    wasm_bindgen::{JsCast as _, JsValue, closure::Closure},
};

const RELEASE_AFTER_MS: i32 = 60_000;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("the page has no window or document")]
    NoDocument,
    #[error("assemble the file: {0}")]
    Assemble(String),
    #[error("address the file: {0}")]
    Address(String),
    #[error("create the download link: {0}")]
    Link(String),
    #[error("schedule the release of the file: {0}")]
    Release(String),
}

pub fn text(name: &str, parts: &js_sys::Array) -> Result<(), DownloadError> {
    let window = web_sys::window().ok_or(DownloadError::NoDocument)?;
    let document = window.document().ok_or(DownloadError::NoDocument)?;
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("text/plain;charset=utf-8");
    let blob = web_sys::Blob::new_with_str_sequence_and_options(parts, &options)
        .map_err(|error| DownloadError::Assemble(described(&error)))?;
    let address = web_sys::Url::create_object_url_with_blob(&blob)
        .map_err(|error| DownloadError::Address(described(&error)))?;
    let link: web_sys::HtmlAnchorElement = document
        .create_element("a")
        .map_err(|error| DownloadError::Link(described(&error)))?
        .unchecked_into();
    link.set_href(&address);
    link.set_download(name);
    link.click();
    let release = Closure::once_into_js(move || {
        if let Err(error) = web_sys::Url::revoke_object_url(&address) {
            web_sys::console::warn_1(&error);
        }
    });
    window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            release.unchecked_ref(),
            RELEASE_AFTER_MS,
        )
        .map(drop)
        .map_err(|error| DownloadError::Release(described(&error)))
}

fn described(error: &JsValue) -> String {
    format!("{error:?}")
}
