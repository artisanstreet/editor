use artisan_api::{EngineCommand, EngineId, EngineStatus, SignInState, Timestamp, TokenBucket};
use editor_core::{
    Core, HostId, HostInstance, Screen, client::CallError, delivery::Delivery, runtime::runtime,
};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
};

pub const CLOCK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(60);

#[must_use]
pub fn stale(status: &EngineStatus, now: Timestamp) -> bool {
    std::iter::once((&status.sign_in, status.usage.as_ref()))
        .chain(
            status
                .accounts
                .iter()
                .map(|account| (&account.sign_in, account.usage.as_ref())),
        )
        .filter(|(sign_in, _)| matches!(sign_in, SignInState::SignedIn { .. }))
        .any(|(_, usage)| {
            usage.is_none_or(|usage| {
                std::time::Duration::from_millis(now.abs_diff(usage.read_at)) >= FRESH_FOR
            })
        })
}

struct Completion {
    host: HostId,
    instance: HostInstance,
    result: Fetch,
}

enum Fetch {
    History(Result<Vec<TokenBucket>, CallError>),
    Limits(EngineId, Result<(), CallError>),
}

#[derive(Debug)]
pub(super) enum History {
    Loading,
    Ready(Vec<TokenBucket>),
    Failed(editor_core::Problem),
}

#[derive(Debug)]
pub struct UsagePage {
    shown: bool,
    pub(super) selected: Option<EngineId>,
    pub(super) day: Option<usize>,
    pub(super) history: HashMap<(HostId, HostInstance), History>,
    loading: HashSet<(HostId, HostInstance)>,
    refreshing: HashSet<(HostId, HostInstance, EngineId)>,
    errors: HashMap<(HostId, HostInstance), editor_core::Problem>,
    completions: Delivery<Completion>,
}

impl Default for UsagePage {
    fn default() -> Self {
        Self {
            shown: false,
            selected: None,
            day: None,
            history: HashMap::new(),
            loading: HashSet::new(),
            refreshing: HashSet::new(),
            errors: HashMap::new(),
            completions: Delivery::new(
                NonZeroUsize::new(64).expect("invariant: the completion capacity is non-zero"),
            ),
        }
    }
}

impl UsagePage {
    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.completions.wake_mailbox()
    }
    pub fn sync(&mut self, core: &Core) {
        self.refreshing
            .retain(|(host, instance, _)| core.host_if_instance(host, *instance).is_some());
        self.errors
            .retain(|(host, instance), _| core.host_if_instance(host, *instance).is_some());
        self.history
            .retain(|(host, instance), _| core.host_if_instance(host, *instance).is_some());
        self.loading
            .retain(|(host, instance)| core.host_if_instance(host, *instance).is_some());
        let shown = matches!(core.screen(), Screen::Usage);
        if shown {
            for (_, host) in core.hosts() {
                if host.is_live()
                    && (!self.shown
                        || !self
                            .history
                            .contains_key(&(host.id.clone(), host.instance())))
                {
                    self.refresh_host(core, &host.id);
                }
            }
        } else {
            self.day = None;
        }
        self.shown = shown;
    }
    pub fn poll(&mut self, core: &Core) {
        for (_, host) in core.hosts().filter(|(_, host)| host.is_live()) {
            self.load(host);
        }
    }

    fn load(&mut self, host: &editor_core::HostData) {
        let id = host.id.clone();
        let instance = host.instance();
        let key = (id.clone(), instance);
        if !self.loading.insert(key.clone()) {
            return;
        }
        self.history.entry(key).or_insert(History::Loading);
        let sender = self.completions.sender();
        let client = host.client.clone();
        runtime().spawn(async move {
            let result = Fetch::History(client.token_history().await);
            sender
                .offer(Completion {
                    host: id,
                    instance,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn refresh_host(&mut self, core: &Core, id: &HostId) -> bool {
        let Some(host) = core.host(id) else {
            return false;
        };
        let instance = host.instance();
        let was_refreshing = self.refreshing(id, instance);
        self.load(host);
        let cleared_error = self.errors.remove(&(id.clone(), instance)).is_some();
        for status in host.engines.values().filter(|status| {
            matches!(status.sign_in, SignInState::SignedIn { .. })
                || status.usage.is_some()
                || !status.accounts.is_empty()
        }) {
            self.request(host, status.engine, EngineCommand::Refresh {});
        }
        cleared_error || was_refreshing != self.refreshing(id, instance)
    }

    pub fn refresh_stale(&mut self, core: &Core) {
        let Some(host) = core.active_host().filter(|host| host.is_live()) else {
            return;
        };
        let now = core.clock().timestamp();
        for status in host.engines.values().filter(|status| stale(status, now)) {
            self.request(host, status.engine, EngineCommand::RefreshUsage {});
        }
    }

    fn request(&mut self, host: &editor_core::HostData, engine: EngineId, command: EngineCommand) {
        let id = host.id.clone();
        let instance = host.instance();
        if !self.refreshing.insert((id.clone(), instance, engine)) {
            return;
        }
        let client = host.client.clone();
        let sender = self.completions.sender();
        runtime().spawn(async move {
            let result = client.engine_action(engine, &command).await.map(drop);
            sender
                .offer(Completion {
                    host: id,
                    instance,
                    result: Fetch::Limits(engine, result),
                })
                .await;
        });
    }
    pub fn drain(&mut self, core: &Core) -> bool {
        let mut changed = false;
        for completion in self.completions.drain() {
            let key = (completion.host, completion.instance);
            if core.host_if_instance(&key.0, key.1).is_none() {
                continue;
            }
            changed = true;
            match completion.result {
                Fetch::History(result) => {
                    self.loading.remove(&key);
                    let history = match result {
                        Ok(rows) => History::Ready(rows),
                        Err(error) => History::Failed(editor_core::Problem::calling_forge(
                            "Token history unavailable. Check the connection and Forge version.",
                            &error,
                        )),
                    };
                    self.history.insert(key, history);
                }
                Fetch::Limits(engine, result) => {
                    self.refreshing.remove(&(key.0.clone(), key.1, engine));
                    if let Err(error) = result {
                        self.errors.insert(
                            key,
                            editor_core::Problem::calling_forge(
                                &format!("Couldn't refresh {}'s limits.", engine.display_name()),
                                &error,
                            ),
                        );
                    }
                }
            }
        }
        changed
    }
    pub(crate) fn refreshing(&self, host: &HostId, instance: HostInstance) -> bool {
        self.loading.contains(&(host.clone(), instance))
            || self
                .refreshing
                .iter()
                .any(|(id, current, _)| id == host && *current == instance)
    }
    pub(crate) fn error(
        &self,
        host: &HostId,
        instance: HostInstance,
    ) -> Option<&editor_core::Problem> {
        self.errors.get(&(host.clone(), instance))
    }
}
