use super::{
    Intent, Message, NotificationCenter, Providers, Registration, Sender, Task, launch, send,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use editor_core::runtime::timeout;
use std::time::Duration;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    PushEncryptionKeyName, PushManager, PushSubscription, PushSubscriptionOptionsInit,
    ServiceWorkerRegistration,
    js_sys::{self, Uint8Array},
};

pub(super) type Config = u64;
pub(super) type Listener = Task;

#[derive(Debug, thiserror::Error)]
enum SubscribeError {
    #[error("decode the application server key")]
    Key(#[source] base64::DecodeError),
    #[error("wait for the service worker")]
    Worker,
    #[error("get the service worker push manager")]
    Manager,
    #[error("read the current push subscription")]
    Current,
    #[error("read the application server key on the current subscription")]
    Options,
    #[error("retire an obsolete push subscription")]
    Retire,
    #[error("subscribe with the application server key")]
    Subscribe,
    #[error("read the browser subscription's {name:?} key")]
    Read { name: PushEncryptionKeyName },
    #[error("the browser subscription lacks its {name:?} key")]
    Missing { name: PushEncryptionKeyName },
}

pub(super) fn intent(center: &NotificationCenter, wanted: bool) -> Option<Intent> {
    center.push_permission().map(|(granted, revision)| {
        if wanted && granted {
            Intent::Enable(revision)
        } else {
            Intent::Off
        }
    })
}

pub(super) fn listen(
    _revision: Config,
    providers: &Providers,
    to: Sender<Message>,
) -> Option<Listener> {
    let key = providers.web_key.clone()?;
    Some(launch(async move {
        match timeout(Duration::from_secs(30), subscribe(&key)).await {
            Ok(Ok(device)) => send(&to, Message::Update(device)),
            Ok(Err(error)) => tracing::warn!(
                error = diagnostics::chain(&error),
                "could not enable Web Push"
            ),
            Err(error) => tracing::warn!(%error, "timed out subscribing to Web Push"),
        }
    }))
}

async fn resolve(result: Result<js_sys::Promise, JsValue>) -> Result<JsValue, JsValue> {
    JsFuture::from(result?).await
}

fn rejected(source: &JsValue, error: SubscribeError) -> SubscribeError {
    if let Some(exception) = source.dyn_ref::<js_sys::Error>() {
        tracing::debug!(name = String::from(exception.name()), %error, "browser rejected Web Push operation");
    }
    error
}

async fn manager() -> Result<PushManager, SubscribeError> {
    let window = web_sys::window().expect("invariant: the web Editor runs in a window");
    let ready = resolve(window.navigator().service_worker().ready())
        .await
        .map_err(|source| rejected(&source, SubscribeError::Worker))?;
    let registration = ready
        .dyn_into::<ServiceWorkerRegistration>()
        .map_err(|source| rejected(&source, SubscribeError::Worker))?;
    registration
        .push_manager()
        .map_err(|source| rejected(&source, SubscribeError::Manager))
}

fn matches_key(subscription: &PushSubscription, key: &[u8]) -> Result<bool, SubscribeError> {
    let expires = js_sys::Reflect::get(subscription, &JsValue::from_str("expirationTime"))
        .map_err(|source| rejected(&source, SubscribeError::Options))?;
    if expires.as_f64().is_some_and(|at| at <= js_sys::Date::now()) {
        return Ok(false);
    }
    let current = subscription
        .options()
        .application_server_key()
        .map_err(|source| rejected(&source, SubscribeError::Options))?;
    Ok(current.is_some_and(|bytes| Uint8Array::new(&bytes).to_vec() == key))
}

async fn active(manager: &PushManager, key: &mut [u8]) -> Result<PushSubscription, SubscribeError> {
    let value = resolve(manager.get_subscription())
        .await
        .map_err(|source| rejected(&source, SubscribeError::Current))?;
    if !value.is_null() {
        let current = value
            .dyn_into::<PushSubscription>()
            .map_err(|source| rejected(&source, SubscribeError::Current))?;
        if matches_key(&current, key)? {
            return Ok(current);
        }
        resolve(current.unsubscribe())
            .await
            .map_err(|source| rejected(&source, SubscribeError::Retire))?;
    }
    let options = PushSubscriptionOptionsInit::new();
    options.set_user_visible_only(true);
    options.set_application_server_key_opt_u8_slice(Some(key));
    resolve(manager.subscribe_with_options(&options))
        .await
        .and_then(JsCast::dyn_into)
        .map_err(|source| rejected(&source, SubscribeError::Subscribe))
}

fn key(
    subscription: &PushSubscription,
    name: PushEncryptionKeyName,
) -> Result<String, SubscribeError> {
    let bytes = subscription
        .get_key(name)
        .map_err(|source| rejected(&source, SubscribeError::Read { name }))?
        .ok_or(SubscribeError::Missing { name })?;
    Ok(URL_SAFE_NO_PAD.encode(Uint8Array::new(&bytes).to_vec()))
}

async fn subscribe(encoded: &str) -> Result<Registration, SubscribeError> {
    let mut server_key = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(SubscribeError::Key)?;
    let manager = manager().await?;
    let subscription = active(&manager, &mut server_key).await?;
    Ok(Registration::Web {
        endpoint: subscription.endpoint(),
        auth: key(&subscription, PushEncryptionKeyName::Auth)?,
        p256dh: key(&subscription, PushEncryptionKeyName::P256dh)?,
    })
}
