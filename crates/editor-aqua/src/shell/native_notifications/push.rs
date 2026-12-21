use super::{NotificationCenter, Shell, parse_tag};
use aqua::AppCtx;
use aqua::mailbox::{Mailbox, SendError, Sender};
use aqua::prelude::AquaWindowId;
use artisan_account::network::{
    NetworkError,
    push::{Providers, Registration},
};
use editor_core::account::PushSession;
use editor_core::runtime::{AbortOnDropHandle, TaskFuture, defer, runtime};
use std::{num::NonZeroUsize, time::Duration};

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
use ios as platform;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
use web as platform;

type Task = AbortOnDropHandle<()>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent {
    Off,
    Enable(platform::Config),
}

enum Message {
    Providers(Providers),
    Update(Registration),
    Saved(Registration),
}

enum Publication {
    Waiting,
    Saving { device: Registration, _task: Task },
    Saved(Registration),
}

enum Phase {
    Discovering {
        _task: Task,
    },
    Listening {
        _listener: platform::Listener,
        publication: Publication,
    },
    Disabling {
        _task: Task,
    },
    Unsupported,
}

struct Binding {
    session: PushSession,
    intent: Intent,
    inbox: Mailbox<Message>,
    phase: Phase,
}

#[derive(Default)]
pub(super) struct Push {
    binding: Option<Binding>,
    #[cfg(target_os = "ios")]
    filter: ios::Filter,
}

fn send(to: &Sender<Message>, message: Message) {
    match to.send(message) {
        Ok(()) => {}
        Err(SendError::Closed(_)) => tracing::debug!("notification session has ended"),
        Err(SendError::Full(_)) => tracing::warn!("too many changes to the notification token"),
    }
}

fn launch(work: impl TaskFuture<()>) -> Task {
    AbortOnDropHandle::new(runtime().spawn(work))
}

async fn request<T, F: Future<Output = Result<T, NetworkError>>>(
    mut action: impl FnMut() -> F,
) -> Option<T> {
    let mut delays = [1, 5, 30].into_iter();
    loop {
        match action().await {
            Ok(value) => return Some(value),
            Err(error) if error.status() == Some(404) => return None,
            Err(error) => {
                if matches!(error.status(), None | Some(429 | 500..=599))
                    && let Some(seconds) = delays.next()
                {
                    tracing::debug!(
                        error = diagnostics::chain(&error),
                        "retrying notification registration"
                    );
                    defer(Duration::from_secs(seconds)).await;
                    continue;
                }
                tracing::warn!(
                    error = diagnostics::chain(&error),
                    "could not configure notifications"
                );
                return None;
            }
        }
    }
}

impl Binding {
    fn new(session: PushSession, intent: Intent, ctx: &AppCtx<'_>, window: AquaWindowId) -> Self {
        let inbox = Mailbox::new(
            NonZeroUsize::new(16).expect("invariant: registration capacity is positive"),
        );
        ctx.bind_mailbox(window, &inbox);
        let target = session.clone();
        let to = inbox.sender();
        let phase = match intent {
            Intent::Off => Phase::Disabling {
                _task: launch(async move {
                    request(|| target.register(&Registration::Disable)).await;
                }),
            },
            Intent::Enable(_) => Phase::Discovering {
                _task: launch(async move {
                    if let Some(providers) = request(|| target.providers()).await {
                        send(&to, Message::Providers(providers));
                    }
                }),
            },
        };
        Self {
            session,
            intent,
            inbox,
            phase,
        }
    }

    fn drain(&mut self) {
        for event in self.inbox.drain() {
            match event {
                Message::Providers(providers) => {
                    let Intent::Enable(config) = self.intent else {
                        unreachable!("only enabled notifications discover a provider");
                    };
                    self.phase = match platform::listen(config, &providers, self.inbox.sender()) {
                        Some(listener) => Phase::Listening {
                            _listener: listener,
                            publication: Publication::Waiting,
                        },
                        None => Phase::Unsupported,
                    };
                }
                Message::Update(device) => {
                    let Phase::Listening { publication, .. } = &mut self.phase else {
                        unreachable!("only an active token listener can publish a token");
                    };
                    if matches!(publication, Publication::Saving { device: current, .. } | Publication::Saved(current) if current == &device)
                    {
                        continue;
                    }
                    let target = self.session.clone();
                    let to = self.inbox.sender();
                    *publication = Publication::Saving {
                        device: device.clone(),
                        _task: launch(async move {
                            if request(|| target.register(&device)).await.is_some() {
                                send(&to, Message::Saved(device));
                            }
                        }),
                    };
                }
                Message::Saved(device) => {
                    if let Phase::Listening { publication, .. } = &mut self.phase
                        && matches!(publication, Publication::Saving { device: current, .. } if current == &device)
                    {
                        *publication = Publication::Saved(device);
                    }
                }
            }
        }
    }
}

impl Push {
    pub(super) fn suspend(&mut self) {
        self.binding = None;
        #[cfg(target_os = "ios")]
        {
            self.filter = ios::Filter::default();
        }
    }

    pub(super) fn drain(
        &mut self,
        shell: &Shell,
        ctx: &AppCtx<'_>,
        window: AquaWindowId,
        center: &NotificationCenter,
    ) {
        let account = shell.core.account();
        let wanted = shell.core.settings().preferences().notifications.on();
        #[cfg(target_os = "ios")]
        self.filter.update(center, shell, wanted);
        let Some(intent) = platform::intent(center, wanted) else {
            self.binding = None;
            return;
        };
        if self
            .binding
            .as_ref()
            .is_none_or(|current| !current.session.is_current(account) || current.intent != intent)
        {
            self.binding = account
                .push_session()
                .map(|session| Binding::new(session, intent, ctx, window));
        }
        if let Some(binding) = &mut self.binding {
            binding.drain();
        }
    }

    pub(super) fn registered(&self, shell: &Shell, tag: &str) -> bool {
        let account = shell.core.account();
        self.binding.as_ref().is_some_and(|binding| {
            matches!(
                &binding.phase,
                Phase::Listening {
                    publication: Publication::Saved(
                        Registration::Apple { .. } | Registration::Web { .. }
                    ),
                    ..
                }
            ) && binding.session.is_current(account)
                && parse_tag(tag).is_some_and(|(host, _)| {
                    account.has_machine(&host.0)
                        && shell
                            .core
                            .host(&host)
                            .is_some_and(editor_core::HostData::sends_notifications)
                })
        })
    }
}
