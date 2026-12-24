use super::{Intent, Message, NotificationCenter, Providers, Registration, Sender, Shell, send};
use crate::core::{HostId, Screen};
use crate::shell::notifications::tag;
use aqua::platform::push;
use artisan_account::network::push::Environment;
use artisan_api::ThreadId;
use objc2_foundation::{NSBundle, NSString, ns_string};
use std::sync::OnceLock;

pub(super) type Config = Environment;
pub(super) type Listener = push::Registration;

fn environment() -> Option<Environment> {
    let value =
        NSBundle::mainBundle().objectForInfoDictionaryKey(ns_string!("ArtisanPushEnvironment"))?;
    let name = value.downcast_ref::<NSString>()?.to_string();
    match name.as_str() {
        "development" => Some(Environment::Sandbox),
        "production" => Some(Environment::Production),
        _ => {
            tracing::warn!("unknown push environment in the Editor bundle");
            None
        }
    }
}

pub(super) fn intent(_center: &NotificationCenter, wanted: bool) -> Option<Intent> {
    static ENVIRONMENT: OnceLock<Option<Environment>> = OnceLock::new();
    ENVIRONMENT.get_or_init(environment).map(|mode| {
        if wanted {
            Intent::Enable(mode)
        } else {
            Intent::Off
        }
    })
}

pub(super) fn listen(
    environment: Environment,
    providers: &Providers,
    to: Sender<Message>,
) -> Option<Listener> {
    if !providers.apple {
        return None;
    }
    match push::register(move |result| match result {
        Ok(push::Authorization::Granted(token)) => send(
            &to,
            Message::Update(Registration::apple(&token, environment)),
        ),
        Ok(push::Authorization::Denied) => send(&to, Message::Update(Registration::Disable)),
        Err(error) => tracing::warn!(%error, "could not obtain the Apple notification token"),
    }) {
        Ok(listener) => Some(listener),
        Err(error) => {
            tracing::warn!(%error, "could not register for Apple notifications");
            None
        }
    }
}

#[derive(Default)]
pub(super) enum Filter {
    #[default]
    Initial,
    Off,
    All,
    Reading(HostId, ThreadId),
}

impl Filter {
    pub(super) fn update(&mut self, center: &NotificationCenter, shell: &Shell, wanted: bool) {
        if !wanted || shell.core.account().profile().is_none() {
            if !matches!(self, Self::Off) {
                *self = Self::Off;
                center.set_remote_filter(|_| false);
            }
            return;
        }
        if let Screen::Thread { host, thread } = shell.core.screen()
            && shell.core.network_available()
        {
            if !matches!(self, Self::Reading(h, t) if h == host && t == thread) {
                let current = tag(host, thread);
                center.withdraw_remote(&current);
                center.set_remote_filter(move |incoming| incoming != current);
                *self = Self::Reading(host.clone(), thread.clone());
            }
        } else if !matches!(self, Self::All) {
            *self = Self::All;
            center.set_remote_filter(|_| true);
        }
    }
}
