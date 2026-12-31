use super::PeerBrowser;
use artisan_account::ReachableMachine;
use artisan_api::{BrowserConnection, BrowserId, ThreadId, Timestamp};
use forge_runs::Refused;
use std::collections::HashMap;

const PIN_IDLE_MS: Timestamp = 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Peer {
    pub(crate) machine: ReachableMachine,
    pub(crate) browser: PeerBrowser,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Here(Option<BrowserId>),
    There(Peer),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Serving {
        browsers: Vec<PeerBrowser>,
        working_in: Option<BrowserId>,
    },
    Retired,
}

impl Standing {
    fn browsers(&self) -> &[PeerBrowser] {
        match self {
            Self::Serving { browsers, .. } => browsers,
            Self::Retired => &[],
        }
    }

    const fn working_in(&self) -> Option<&BrowserId> {
        match self {
            Self::Serving { working_in, .. } => working_in.as_ref(),
            Self::Retired => None,
        }
    }

    fn answers(&self) -> bool {
        match self {
            Self::Serving {
                browsers,
                working_in,
            } => {
                working_in.is_some()
                    || browsers
                        .iter()
                        .any(|browser| connected_since(browser).is_some())
            }
            Self::Retired => true,
        }
    }
}

#[derive(Debug)]
struct Pin {
    peer: Peer,
    used_at: Timestamp,
}

#[derive(Debug, Default)]
pub(crate) struct Routes {
    known: Vec<Peer>,
    pins: HashMap<ThreadId, Pin>,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Listed {
    name: String,
    id: BrowserId,
    connected: bool,
    in_use: bool,
}

fn connected_since(browser: &PeerBrowser) -> Option<Timestamp> {
    match &browser.connection {
        BrowserConnection::Connected { since, .. } => Some(*since),
        BrowserConnection::Offline { .. } => None,
    }
}

fn named(browser: &PeerBrowser, wanted: &str) -> bool {
    browser.id.as_str() == wanted || browser.name.eq_ignore_ascii_case(wanted)
}

impl Routes {
    pub(crate) fn learn(&mut self, known: Vec<Peer>) {
        self.known = known;
    }

    pub(crate) fn forget(&mut self, browser: &BrowserId) {
        self.known.retain(|peer| peer.browser.id != *browser);
        self.pins.retain(|_, pin| pin.peer.browser.id != *browser);
    }

    pub(crate) fn choose(
        &mut self,
        thread: &ThreadId,
        wanted: Option<&str>,
        here: &Standing,
        now: Timestamp,
    ) -> Result<Place, Refused> {
        self.pins
            .retain(|_, pin| now.saturating_sub(pin.used_at) < PIN_IDLE_MS);
        let place = match wanted {
            Some(wanted) => self.find(wanted.trim(), here)?,
            None => self.settle(thread, here)?,
        };
        match &place {
            Place::Here(_) => {
                self.pins.remove(thread);
            }
            Place::There(peer) => {
                self.pins.insert(
                    thread.clone(),
                    Pin {
                        peer: peer.clone(),
                        used_at: now,
                    },
                );
            }
        }
        Ok(place)
    }

    fn find(&self, wanted: &str, here: &Standing) -> Result<Place, Refused> {
        let local = here
            .browsers()
            .iter()
            .filter(|browser| named(browser, wanted))
            .map(|browser| (browser, Place::Here(Some(browser.id.clone()))));
        let remote = self
            .known
            .iter()
            .filter(|peer| named(&peer.browser, wanted))
            .map(|peer| (&peer.browser, Place::There(peer.clone())));
        let mut found = local.chain(remote);
        match (found.next(), found.next()) {
            (Some((browser, _)), None) if connected_since(browser).is_none() => Err(Refused(
                format!("{} is offline. Open that browser to use it.", browser.name),
            )),
            (Some((_, place)), None) => Ok(place),
            (Some(_), Some(_)) => Err(Refused(format!(
                "More than one browser is called {wanted:?}. Pass the id that tabs lists."
            ))),
            (None, _) => Err(Refused(format!(
                "No browser is called {wanted:?}. Paired browsers: {}.",
                self.names(here)
            ))),
        }
    }

    fn settle(&self, thread: &ThreadId, here: &Standing) -> Result<Place, Refused> {
        if let Some(pin) = self.pins.get(thread) {
            return Ok(Place::There(pin.peer.clone()));
        }
        if here.answers() {
            return Ok(Place::Here(None));
        }
        if let Some(peer) = self
            .known
            .iter()
            .filter(|peer| connected_since(&peer.browser).is_some())
            .max_by_key(|peer| connected_since(&peer.browser))
        {
            return Ok(Place::There(peer.clone()));
        }
        Err(Refused(
            if here.browsers().is_empty() && self.known.is_empty() {
                "No browser is paired. Ask the user to install Artisan Editor for Browsers and pair it in Settings → Browser.".to_owned()
            } else {
                format!(
                    "No paired browser is connected: {}. Ask the user to open one; the extension connects by itself.",
                    self.names(here)
                )
            },
        ))
    }

    fn names(&self, here: &Standing) -> String {
        let names: Vec<&str> = here
            .browsers()
            .iter()
            .chain(self.known.iter().map(|peer| &peer.browser))
            .map(|browser| browser.name.as_str())
            .collect();
        if names.is_empty() {
            "none".to_owned()
        } else {
            names.join(", ")
        }
    }

    pub(crate) fn listed(&self, thread: &ThreadId, here: &Standing) -> Vec<Listed> {
        let there = self.pins.get(thread).map(|pin| &pin.peer.browser.id);
        let in_use = there.or_else(|| here.working_in());
        here.browsers()
            .iter()
            .chain(self.known.iter().map(|peer| &peer.browser))
            .map(|browser| Listed {
                name: browser.name.clone(),
                id: browser.id.clone(),
                connected: connected_since(browser).is_some(),
                in_use: in_use == Some(&browser.id),
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "../../tests/peers/route.rs"]
mod tests;
