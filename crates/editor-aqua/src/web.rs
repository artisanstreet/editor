use crate::core::{ConnectionStatus, Core, EditorFiles, EntryGate};
use crate::gallery::GalleryViews;
use crate::shell::application::ShellApplication;
use crate::shell::host::{ShellResources, WINDOW_NAME};
use crate::shell::root::RootViews;
use aqua::web::BrowserApp;
use std::{cell::RefCell, sync::Arc};
use wasm_bindgen::{JsValue, prelude::wasm_bindgen};
use web_sys::HtmlCanvasElement;

thread_local! {
    static EDITOR: RefCell<Option<BrowserApp<ShellApplication<GalleryViews>>>> = const { RefCell::new(None) };
}

fn requested(flag: &str) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    match window.location().search() {
        Ok(search) => search
            .trim_start_matches('?')
            .split('&')
            .any(|part| part == flag || part.strip_suffix("=1") == Some(flag)),
        Err(error) => {
            web_sys::console::error_1(&error);
            false
        }
    }
}

mod sign_in_return;

#[wasm_bindgen]
#[expect(
    clippy::future_not_send,
    reason = "Editor startup awaits WebGPU and DOM objects on the window thread"
)]
pub async fn start(canvas: HtmlCanvasElement, module: Option<web_sys::Url>) -> Result<(), JsValue> {
    if let Some(returned) = sign_in_return::Returned::here()? {
        return returned.hand_over(&canvas).await;
    }
    let files = EditorFiles {
        dir: "browser".into(),
    };
    let (mut core, failures) = Core::init(files);
    let wake = Arc::new(tokio::sync::Notify::new());
    core.wake_mailbox().set_waker(Arc::new({
        let wake = Arc::clone(&wake);
        move || wake.notify_one()
    }));
    let target = canvas.clone();
    let mut surface = std::pin::pin!(async move {
        match module {
            Some(entry) => aqua::web::prepare_with_worker(target, &entry).await,
            None => aqua::web::prepare(target).await,
        }
    });
    let prepared = loop {
        tokio::select! {
            biased;
            result = &mut surface => break result?,
            () = wake.notified() => core.drain_with(|_, _| {}),
        }
    };

    let window = aqua::window::Window::new().title(WINDOW_NAME);
    let config = aqua::Config::new("com.artisanstreet.editor").window(window);
    let runtime = aqua::App::new()
        .config(config)
        .into_runtime()
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let resources = ShellResources::for_runtime(&runtime, 1.0)
        .ok_or_else(|| JsValue::from_str("prepare the Editor's layout and fonts"))?
        .with_color_profile(aqua_core::ColorProfile::EncodedSrgb);
    let app = ShellApplication::browser(
        core,
        &failures,
        resources,
        GalleryViews::new(RootViews::default(), requested("gallery")),
        canvas,
    );
    let app = prepared.run(runtime, app, WINDOW_NAME.to_owned())?;
    EDITOR.replace(Some(app));
    Ok(())
}

pub(crate) fn finish_startup(canvas: &HtmlCanvasElement, core: &Core, ui: &aqua::UiApp) -> bool {
    if core.account().browser_session_pending() {
        return false;
    }
    let state = match core.entry_gate() {
        EntryGate::Restoring => return false,
        EntryGate::SignedOut => "fallback",
        EntryGate::Ready { .. } | EntryGate::Local => {
            match core.active_host().map(|host| &host.status) {
                Some(ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. }) => {
                    return false;
                }
                Some(ConnectionStatus::Live)
                    if ui.find_debug_selector(crate::frame::seam::SHEET).is_some() =>
                {
                    "live"
                }
                Some(ConnectionStatus::Live) => return false,
                None if core.opening_forge() => return false,
                Some(ConnectionStatus::Offline { .. }) | None => "fallback",
            }
        }
    };
    if let Err(error) = canvas.set_attribute("data-startup-ready", state) {
        web_sys::console::error_1(&error);
    }
    true
}
