use crate::core::{HostId, Screen};
use crate::shell::application::browser_input::Listener;
use aqua::mailbox::{SendError, Sender};
use aqua::prelude::{AppIdentity, Notification, NotificationError, NotificationResponse};
use artisan_api::ThreadId;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    MessageEvent, NotificationOptions, NotificationPermission, ServiceWorkerContainer,
    ServiceWorkerRegistration, Window, js_sys,
};

type Respond = Arc<dyn Fn(NotificationResponse) + Send + Sync>;

#[derive(Debug, thiserror::Error)]
enum WorkerError {
    #[error("find the Editor's service worker: {0:?}")]
    Find(JsValue),
    #[error("the Editor's service worker is not installed")]
    Missing,
    #[error("show a notification from the service worker: {0:?}")]
    Show(JsValue),
    #[error("list the service worker's notifications: {0:?}")]
    List(JsValue),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asking {
    Unwanted,
    Wanted,
    Asked,
}

struct PageNotification {
    shown: web_sys::Notification,
    _opened: Listener,
}

type Reading = Rc<RefCell<Option<(HostId, ThreadId)>>>;

fn answer(event: &MessageEvent, reading: &Reading) {
    let Some(port) = event
        .ports()
        .get(0)
        .dyn_ref::<web_sys::MessagePort>()
        .cloned()
    else {
        tracing::warn!("missing reply port for notification query");
        return;
    };
    let current = reading.borrow();
    let value = current.as_ref().map_or(JsValue::NULL, |(host, thread)| {
        JsValue::from_str(&format!("{host}/{}", thread.0))
    });
    if let Err(error) = port.post_message(&value) {
        tracing::warn!(?error, "could not report the visible thread");
    }
    port.close();
}

struct Page {
    icon: Option<String>,
    window: Window,
    worker: Option<ServiceWorkerContainer>,
    shown: HashMap<String, PageNotification>,
    asking: Rc<Cell<Asking>>,
    subscription: Rc<Cell<u64>>,
    reading: Reading,
    respond: Respond,
    _asks: [Listener; 2],
    _answers: Option<Listener>,
}

enum Support {
    Available(Page),
    Missing,
}

pub(super) struct NotificationCenter(Support);

fn failed(error: &JsValue) -> NotificationError {
    NotificationError::Native(format!("{error:?}"))
}

fn has(target: &JsValue, name: &str) -> bool {
    js_sys::Reflect::has(target, &JsValue::from_str(name))
        .expect("invariant: the window and navigator are objects")
}

fn icon(window: &Window) -> Result<Option<String>, JsValue> {
    let Some(document) = window.document() else {
        return Ok(None);
    };
    let Some(base) = document.base_uri()? else {
        return Ok(None);
    };
    Ok(Some(
        web_sys::Url::new_with_base("./favicon.ico", &base)?.href(),
    ))
}

fn changed(wake: &Sender<()>) {
    match wake.send(()) {
        Ok(()) | Err(SendError::Full(())) => {}
        Err(SendError::Closed(())) => {
            tracing::debug!("Editor closed before notification state changed");
        }
    }
}

fn ask_when_wanted(window: &Window, asking: &Cell<Asking>, wake: &Sender<()>) {
    let undecided = web_sys::Notification::permission() == NotificationPermission::Default;
    if !undecided || asking.get() != Asking::Wanted {
        return;
    }
    asking.set(Asking::Asked);
    let asked = match web_sys::Notification::request_permission() {
        Ok(asked) => asked,
        Err(error) => {
            tracing::warn!(?error, "could not ask for notification permission");
            return;
        }
    };
    let origin = window.location().origin();
    let wake = wake.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match JsFuture::from(asked).await {
            Ok(answer) => tracing::info!(?answer, ?origin, "notification permission answered"),
            Err(error) => tracing::warn!(?error, "could not ask for notification permission"),
        }
        changed(&wake);
    });
}

#[expect(
    clippy::future_not_send,
    reason = "Service worker registration awaits a JavaScript Promise"
)]
async fn registration(
    worker: &ServiceWorkerContainer,
) -> Result<ServiceWorkerRegistration, WorkerError> {
    let found = JsFuture::from(worker.get_registration())
        .await
        .map_err(WorkerError::Find)?;
    if found.is_undefined() {
        return Err(WorkerError::Missing);
    }
    Ok(found.unchecked_into())
}

#[expect(
    clippy::future_not_send,
    reason = "The notification belongs to this browser context"
)]
async fn show_from_worker(
    worker: ServiceWorkerContainer,
    title: String,
    options: NotificationOptions,
) -> Result<(), WorkerError> {
    let shown = registration(&worker)
        .await?
        .show_notification_with_options(&title, &options)
        .map_err(WorkerError::Show)?;
    JsFuture::from(shown)
        .await
        .map(drop)
        .map_err(WorkerError::Show)
}

#[expect(
    clippy::future_not_send,
    reason = "The service worker registration belongs to this browser context"
)]
async fn withdraw_from_worker(
    worker: ServiceWorkerContainer,
    tag: String,
) -> Result<(), WorkerError> {
    let listed = match registration(&worker).await {
        Err(WorkerError::Missing) => return Ok(()),
        found => found?.get_notifications().map_err(WorkerError::List)?,
    };
    let listed = JsFuture::from(listed).await.map_err(WorkerError::List)?;
    js_sys::Array::from(&listed)
        .iter()
        .map(JsCast::unchecked_into::<web_sys::Notification>)
        .filter(|shown| shown.tag().as_ref() == Some(&tag))
        .for_each(|shown| shown.close());
    Ok(())
}

fn follow(work: impl Future<Output = Result<(), WorkerError>> + 'static) {
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = work.await {
            tracing::warn!(error = %diagnostics::chain(&error), "a browser notification failed");
        }
    });
}

impl Page {
    fn install(window: Window, respond: Respond, wake: &Sender<()>) -> Result<Self, JsValue> {
        let asking = Rc::new(Cell::new(Asking::Unwanted));
        let ask = |name| {
            let window_handle = window.clone();
            let asking = Rc::clone(&asking);
            let wake = wake.clone();
            Listener::install(window.unchecked_ref(), name, move |_| {
                ask_when_wanted(&window_handle, &asking, &wake);
            })
        };
        let asks = [ask("pointerup")?, ask("keydown")?];
        let navigator = window.navigator();
        let worker = (window.location().hostname()? != "127.0.0.1"
            && has(&navigator, "serviceWorker"))
        .then(|| navigator.service_worker());
        let subscription = Rc::new(Cell::new(0_u64));
        let reading = Reading::default();
        let answers = worker
            .as_ref()
            .map(|worker| {
                let respond = Arc::clone(&respond);
                let subscription = Rc::clone(&subscription);
                let reading = Rc::clone(&reading);
                let wake = wake.clone();
                Listener::install(worker.unchecked_ref(), "message", move |event| {
                    let message = event.unchecked_into::<MessageEvent>();
                    let data = message.data();
                    if data.is_object() && has(&data, "currentThread") {
                        answer(&message, &reading);
                        return;
                    }
                    if data.is_object() && has(&data, "refreshPush") {
                        subscription.set(subscription.get() + 1);
                        changed(&wake);
                    }
                    let tag = data.is_object().then(|| {
                        js_sys::Reflect::get(&data, &JsValue::from_str("activatedNotification"))
                            .expect("invariant: the message was checked to be an object")
                    });
                    if let Some(tag) = tag.and_then(|tag| tag.as_string()) {
                        respond(NotificationResponse {
                            tag,
                            action_id: None,
                        });
                    }
                })
            })
            .transpose()?;
        let icon = icon(&window)?;
        Ok(Self {
            window,
            icon,
            worker,
            shown: HashMap::new(),
            asking,
            subscription,
            reading,
            respond,
            _asks: asks,
            _answers: answers,
        })
    }

    fn options(&self, notification: &Notification) -> NotificationOptions {
        let options = NotificationOptions::new();
        options.set_body(&notification.body);
        options.set_tag(&notification.tag);
        if let Some(icon) = &self.icon {
            options.set_icon(icon);
        }
        options
    }

    fn opened(
        &self,
        shown: &web_sys::Notification,
        tag: &str,
    ) -> Result<Listener, NotificationError> {
        let window = self.window.clone();
        let respond = Arc::clone(&self.respond);
        let tag = tag.to_owned();
        let notification = shown.clone();
        Listener::install(shown.unchecked_ref(), "click", move |_| {
            if let Err(error) = window.focus() {
                tracing::warn!(?error, "could not bring the Editor's tab forward");
            }
            notification.close();
            respond(NotificationResponse {
                tag: tag.clone(),
                action_id: None,
            });
        })
        .map_err(|error| failed(&error))
    }

    fn show(&mut self, notification: Notification) -> Result<(), NotificationError> {
        if web_sys::Notification::permission() != NotificationPermission::Granted {
            return Err(NotificationError::Native(
                "the browser has no permission to show notifications".to_owned(),
            ));
        }
        let options = self.options(&notification);
        match web_sys::Notification::new_with_options(&notification.title, &options) {
            Ok(shown) => {
                let opened = self.opened(&shown, &notification.tag)?;
                self.shown.insert(
                    notification.tag,
                    PageNotification {
                        shown,
                        _opened: opened,
                    },
                );
                Ok(())
            }
            Err(error) => {
                let worker = self.worker.clone().ok_or_else(|| failed(&error))?;
                follow(show_from_worker(worker, notification.title, options));
                Ok(())
            }
        }
    }

    fn withdraw(&mut self, tag: &str) {
        match (self.shown.remove(tag), &self.worker) {
            (Some(notification), _) => notification.shown.close(),
            (None, Some(worker)) => follow(withdraw_from_worker(worker.clone(), tag.to_owned())),
            (None, None) => {}
        }
    }
}

impl NotificationCenter {
    pub(super) fn new(
        _identity: AppIdentity,
        respond: Respond,
        wake: &Sender<()>,
    ) -> Result<Self, NotificationError> {
        let window = web_sys::window().ok_or(NotificationError::Unsupported)?;
        if !has(&window, "Notification") {
            return Ok(Self(Support::Missing));
        }
        Page::install(window, respond, wake)
            .map(|page| Self(Support::Available(page)))
            .map_err(|error| failed(&error))
    }

    pub(super) fn push_permission(&self) -> Option<(bool, u64)> {
        let Support::Available(page) = &self.0 else {
            return None;
        };
        (page.worker.is_some() && has(&page.window, "PushManager")).then(|| {
            (
                web_sys::Notification::permission() == NotificationPermission::Granted,
                page.subscription.get(),
            )
        })
    }

    pub(super) fn want(&self, wanted: bool, screen: &Screen) {
        let Support::Available(page) = &self.0 else {
            return;
        };
        let mut reading = page.reading.borrow_mut();
        if let Screen::Thread { host, thread } = screen {
            if !matches!(&*reading, Some((h,t)) if h == host && t == thread) {
                *reading = Some((host.clone(), thread.clone()));
            }
        } else {
            *reading = None;
        }
        page.asking.set(match (page.asking.get(), wanted) {
            (Asking::Asked, _) => Asking::Asked,
            (_, true) => Asking::Wanted,
            (_, false) => Asking::Unwanted,
        });
    }

    pub(super) fn show(&mut self, notification: Notification) -> Result<(), NotificationError> {
        notification.validate()?;
        match &mut self.0 {
            Support::Available(page) => page.show(notification),
            Support::Missing => Err(NotificationError::Unsupported),
        }
    }

    pub(super) fn withdraw(&mut self, tag: &str) {
        if let Support::Available(page) = &mut self.0 {
            page.withdraw(tag);
        }
    }
}
