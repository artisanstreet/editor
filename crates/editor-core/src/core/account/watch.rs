use super::{Account, Message, SessionEnd};
use crate::core::access;
use crate::core::runtime::{AbortOnDropHandle, runtime};
use crate::core::screen::{Screen, SettingsPage};
use artisan_account::network::MachineEntry;
use std::collections::BTreeSet;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WatchPace {
    #[default]
    Background,
    Watching,
}

impl WatchPace {
    pub(crate) const fn on(screen: &Screen) -> Self {
        match screen {
            Screen::Computers | Screen::Settings(SettingsPage::Hosts) => Self::Watching,
            Screen::Home
            | Screen::Thread { .. }
            | Screen::NewThread { .. }
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => Self::Background,
        }
    }

    const fn interval(self) -> Duration {
        match self {
            Self::Background => Duration::from_mins(1),
            Self::Watching => Duration::from_secs(3),
        }
    }
}

#[derive(Default)]
pub(super) struct MachineWatch {
    pace: WatchPace,
    generation: u64,
    task: Option<AbortOnDropHandle<()>>,
}

fn live_ids(machines: &[MachineEntry]) -> BTreeSet<&str> {
    machines
        .iter()
        .filter(|machine| machine.revoked_at.is_none())
        .map(|machine| machine.id.as_str())
        .collect()
}

impl Account {
    pub(crate) fn pace_machine_watch(&mut self, pace: WatchPace) {
        if self.watch.pace != pace {
            self.watch.pace = pace;
            self.check_machines();
        }
    }

    pub(crate) fn check_machines(&mut self) {
        self.watch_machines(Duration::ZERO);
    }

    pub(super) fn keep_watching_machines(&mut self) {
        self.watch_machines(self.watch.pace.interval());
    }

    pub(super) fn stop_watching_machines(&mut self) {
        self.watch.task = None;
        self.watch.generation += 1;
    }

    pub(super) fn machines_changed(&mut self, generation: u64) {
        if generation == self.watch.generation {
            self.watch.task = None;
            self.refresh();
        }
    }

    fn watch_machines(&mut self, first: Duration) {
        self.stop_watching_machines();
        if !self.network.online() {
            return;
        }
        let (Some(session), Some(profile)) = (self.session.clone(), self.profile()) else {
            return;
        };
        let known: BTreeSet<String> = access::live_machines(profile)
            .map(|machine| machine.id.clone())
            .collect();
        let (generation, interval) = (self.watch.generation, self.watch.pace.interval());
        let (http, sender) = (self.http.clone(), self.delivery.sender());
        self.watch.task = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let mut delay = first;
            loop {
                artisan_runtime::sleep(delay)
                    .await
                    .expect("invariant: Editor timers remain available");
                delay = interval;
                let changed = match http.machines(&session).await {
                    Ok(machines) => {
                        let listed = live_ids(&machines);
                        listed.len() != known.len() || !listed.iter().all(|id| known.contains(*id))
                    }
                    Err(error) if SessionEnd::of(&error).is_some() => true,
                    Err(error) => {
                        tracing::debug!(
                            generation,
                            error = %::diagnostics::chain(&error),
                            "couldn't check the account for new computers"
                        );
                        false
                    }
                };
                if changed {
                    sender.offer(Message::MachinesChanged(generation)).await;
                    return;
                }
            }
        })));
    }
}
