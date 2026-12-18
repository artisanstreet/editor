use crate::core::{Core, HostData, HostId, Screen};
use crate::shell::lost::GRACE;
use std::collections::{BTreeMap, BTreeSet};
use web_time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Live,
    Waiting,
    Out,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Stay {
    #[default]
    Chosen,
    Moved {
        from: Screen,
        to: Screen,
    },
}

#[derive(Debug, Default)]
pub struct Departures {
    out: BTreeMap<HostId, Instant>,
    live: Vec<HostId>,
    gone: BTreeSet<HostId>,
    stay: Stay,
}

impl Departures {
    pub fn observe(&mut self, hosts: impl IntoIterator<Item = (HostId, Standing)>, now: Instant) {
        let previous = std::mem::take(&mut self.out);
        self.live.clear();
        for (host, standing) in hosts {
            match standing {
                Standing::Live => self.live.push(host),
                Standing::Waiting => {}
                Standing::Out => {
                    let since = previous.get(&host).copied().unwrap_or(now);
                    self.out.insert(host, since);
                }
            }
        }
        if self.live.is_empty() {
            self.gone.retain(|host| self.out.contains_key(host));
        } else {
            self.gone = self
                .out
                .iter()
                .filter(|(_, since)| now >= **since + GRACE)
                .map(|(host, _)| host.clone())
                .collect();
        }
    }

    #[must_use]
    pub const fn gone(&self) -> &BTreeSet<HostId> {
        &self.gone
    }

    #[must_use]
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        self.out
            .values()
            .map(|since| *since + GRACE)
            .filter(|deadline| *deadline > now)
            .min()
    }

    #[must_use]
    pub fn next(&mut self, shown: &Screen, drafting: bool) -> Option<Screen> {
        let from = match std::mem::take(&mut self.stay) {
            Stay::Moved { from, to } if to == *shown => Some(from),
            Stay::Moved { .. } | Stay::Chosen => None,
        };
        if let Some(screen) = &from
            && screen.host().is_some_and(|host| self.live.contains(host))
        {
            return (!drafting).then(|| screen.clone());
        }
        let stranded = match shown {
            Screen::Thread { host, .. } | Screen::NewThread { host, .. } => {
                self.gone.contains(host)
            }
            Screen::Home
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => false,
        };
        if stranded && let Some(host) = self.live.first() {
            let to = Screen::NewThread {
                host: host.clone(),
                project: None,
            };
            self.stay = Stay::Moved {
                from: from.unwrap_or_else(|| shown.clone()),
                to: to.clone(),
            };
            return Some(to);
        }
        if let Some(from) = from {
            self.stay = Stay::Moved {
                from,
                to: shown.clone(),
            };
        }
        None
    }

    pub(crate) fn dispatch(&mut self, core: &mut Core, drafting: bool) -> bool {
        self.observe(
            core.hosts()
                .map(|(_, host)| (host.id.clone(), standing(host))),
            core.clock().now(),
        );
        let Some(screen) = self.next(core.workspace_screen(), drafting) else {
            return false;
        };
        core.show_behind_settings(screen);
        true
    }
}

fn standing(host: &HostData) -> Standing {
    if host.is_live() {
        Standing::Live
    } else if host.outage().is_some() {
        Standing::Out
    } else {
        Standing::Waiting
    }
}
