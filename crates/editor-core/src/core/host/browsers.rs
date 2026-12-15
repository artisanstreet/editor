use super::{HostCompletion, HostData, HostEvent, HostMessage};
use crate::core::Problem;
use crate::core::client::CallError;
use crate::core::hosts::{self, HostKind};
use crate::core::runtime::AbortOnDropHandle;
use artisan_api::{BrowserId, BrowserPairCode, Browsers, ExtensionFailure, Failure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
enum Pairing {
    #[default]
    Idle,
    Requesting {
        generation: u64,
        _task: AbortOnDropHandle<()>,
    },
    Showing {
        generation: u64,
        code: BrowserPairCode,
        known: BTreeSet<BrowserId>,
        _expiry: AbortOnDropHandle<()>,
    },
    Expired,
    Failed(Problem),
}

enum Removal {
    Pending {
        generation: u64,
        _task: AbortOnDropHandle<()>,
    },
    Failed(Problem),
}

#[derive(Default)]
pub(super) struct BrowserPanel {
    forge: ForgeLocation,
    list: Option<Browsers>,
    pairing: Pairing,
    removals: BTreeMap<BrowserId, Removal>,
    generation: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForgeLocation {
    #[default]
    AnotherComputer,
    ThisComputer,
}

impl ForgeLocation {
    fn of(kind: &HostKind, address: &str) -> Self {
        match kind {
            HostKind::Local | HostKind::Wsl { .. } => Self::ThisComputer,
            HostKind::Remote if hosts::is_loopback(address) => Self::ThisComputer,
            HostKind::Remote | HostKind::Account { .. } => Self::AnotherComputer,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserPairing {
    Idle,
    Requesting,
    Showing(BrowserPairCode),
    Expired,
    Failed(Problem),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserRemoval {
    Idle,
    Removing,
    Failed(Problem),
}

fn ids(browsers: Option<&Browsers>) -> BTreeSet<BrowserId> {
    browsers
        .into_iter()
        .flat_map(Browsers::paired)
        .map(|browser| browser.id.clone())
        .collect()
}

impl BrowserPanel {
    fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
}

impl HostData {
    #[must_use]
    pub const fn forge_location(&self) -> ForgeLocation {
        self.browsers.forge
    }

    pub(super) fn locate_forge(&mut self, kind: &HostKind, address: &str) {
        self.browsers.forge = ForgeLocation::of(kind, address);
    }

    #[must_use]
    pub const fn browsers(&self) -> Option<&Browsers> {
        self.browsers.list.as_ref()
    }

    #[must_use]
    pub fn browser_pairing(&self) -> BrowserPairing {
        match &self.browsers.pairing {
            Pairing::Idle => BrowserPairing::Idle,
            Pairing::Requesting { .. } => BrowserPairing::Requesting,
            Pairing::Showing { code, .. } if code.expires_at <= self.clock.timestamp() => {
                BrowserPairing::Expired
            }
            Pairing::Expired => BrowserPairing::Expired,
            Pairing::Showing { code, .. } => BrowserPairing::Showing(code.clone()),
            Pairing::Failed(problem) => BrowserPairing::Failed(problem.clone()),
        }
    }

    #[must_use]
    pub fn browser_removal(&self, browser: &BrowserId) -> BrowserRemoval {
        match self.browsers.removals.get(browser) {
            None => BrowserRemoval::Idle,
            Some(Removal::Pending { .. }) => BrowserRemoval::Removing,
            Some(Removal::Failed(problem)) => BrowserRemoval::Failed(problem.clone()),
        }
    }

    pub fn dismiss_browser_pairing(&mut self) {
        if !matches!(self.browsers.pairing, Pairing::Idle) {
            self.browsers.pairing = Pairing::Idle;
            self.pending_events.push(HostEvent::Changed);
        }
    }

    pub fn pair_browser(&mut self) {
        if matches!(self.browser_pairing(), BrowserPairing::Requesting)
            || !self.is_live()
            || self.browsers.forge == ForgeLocation::AnotherComputer
        {
            return;
        }
        let generation = self.browsers.next_generation();
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.pair_browser().await;
            sender
                .offer(HostCompletion::BrowserPairCode(generation, result))
                .await;
        });
        self.browsers.pairing = Pairing::Requesting {
            generation,
            _task: AbortOnDropHandle::new(task),
        };
        self.pending_events.push(HostEvent::Changed);
    }

    pub fn remove_browser(&mut self, browser: &BrowserId) {
        if matches!(self.browser_removal(browser), BrowserRemoval::Removing) || !self.is_live() {
            return;
        }
        let generation = self.browsers.next_generation();
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let target = browser.clone();
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.remove_browser(&target).await;
            sender
                .offer(HostCompletion::BrowserRemoved(target, generation, result))
                .await;
        });
        self.browsers.removals.insert(
            browser.clone(),
            Removal::Pending {
                generation,
                _task: AbortOnDropHandle::new(task),
            },
        );
        self.pending_events.push(HostEvent::Changed);
    }

    pub(super) fn forget_browsers(&mut self) {
        self.browsers.list = None;
        self.browsers.pairing = Pairing::Idle;
        self.browsers.removals.clear();
    }

    pub(super) fn learn_browsers(&mut self, browsers: Browsers) {
        let listed = ids(Some(&browsers));
        if let Pairing::Showing { known, .. } = &self.browsers.pairing
            && !listed.is_subset(known)
        {
            self.browsers.pairing = Pairing::Idle;
        }
        self.browsers.removals.retain(|id, removal| match removal {
            Removal::Pending { .. } => true,
            Removal::Failed(_) => listed.contains(id),
        });
        self.browsers.list = Some(browsers);
    }

    pub(super) fn finish_browser_pairing(
        &mut self,
        generation: u64,
        result: Result<BrowserPairCode, CallError>,
    ) -> bool {
        if !matches!(&self.browsers.pairing, Pairing::Requesting { generation: current, .. } if *current == generation)
        {
            return false;
        }
        self.browsers.pairing = match result {
            Ok(code) => {
                let remaining = code.expires_at.saturating_sub(self.clock.timestamp());
                let wait = std::time::Duration::from_millis(remaining.max(0).unsigned_abs());
                let sender = self.delivery.sender().map(HostMessage::completion);
                let expiry = crate::core::runtime::runtime().spawn(async move {
                    artisan_runtime::sleep(wait)
                        .await
                        .expect("invariant: Editor timers remain available");
                    sender
                        .offer(HostCompletion::BrowserPairCodeExpired(generation))
                        .await;
                });
                Pairing::Showing {
                    generation,
                    code,
                    known: ids(self.browsers.list.as_ref()),
                    _expiry: AbortOnDropHandle::new(expiry),
                }
            }
            Err(error) => {
                tracing::warn!(host = %self.id, "pairing a browser failed: {}", ::diagnostics::chain(&error));
                Pairing::Failed(Problem::calling_forge(
                    "Couldn't start pairing a browser.",
                    &error,
                ))
            }
        };
        true
    }

    pub(super) fn expire_browser_pair_code(&mut self, generation: u64) -> bool {
        if !matches!(&self.browsers.pairing, Pairing::Showing { generation: current, .. } if *current == generation)
        {
            return false;
        }
        self.browsers.pairing = Pairing::Expired;
        true
    }

    pub(super) fn finish_browser_removal(
        &mut self,
        browser: BrowserId,
        generation: u64,
        result: Result<(), CallError>,
    ) -> bool {
        if !matches!(self.browsers.removals.get(&browser), Some(Removal::Pending { generation: current, .. }) if *current == generation)
        {
            return false;
        }
        let already_gone = result.as_ref().err().is_some_and(|error| {
            matches!(
                error.refused(),
                Some(Failure::Extension(ExtensionFailure::UnknownBrowser { .. }))
            )
        });
        match result {
            Err(error) if !already_gone => {
                tracing::warn!(host = %self.id, %browser, "removing a browser failed: {}", ::diagnostics::chain(&error));
                self.browsers.removals.insert(
                    browser,
                    Removal::Failed(Problem::calling_forge(
                        "Couldn't remove the browser.",
                        &error,
                    )),
                );
            }
            Ok(()) | Err(_) => {
                self.browsers.removals.remove(&browser);
                if let Some(
                    Browsers::Listening { paired, .. } | Browsers::Unavailable { paired, .. },
                ) = &mut self.browsers.list
                {
                    paired.retain(|listed| listed.id != browser);
                }
            }
        }
        true
    }
}
