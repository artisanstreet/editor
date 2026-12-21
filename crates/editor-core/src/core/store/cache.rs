mod seal;
mod writer;

use super::{Core, EntryGate, HostId, Screen};
use crate::core::host::{ThreadSnapshot, ThreadUnavailable};
use artisan_api::{ItemsPage, Seq, ThreadId};
use seal::{Seal, Slot};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::sync::Arc;
use writer::{Save, Writer};

#[derive(Serialize, Deserialize)]
struct Recent {
    host: HostId,
    pin: String,
    thread: ThreadId,
    head: Seq,
    page: ItemsPage,
}

pub(super) struct Cache {
    owner: Option<EntryGate>,
    seal: Option<Seal>,
    recent: RefCell<Option<Arc<Recent>>>,
    writer: Writer,
}

impl Cache {
    pub(super) fn new() -> Self {
        Self {
            owner: None,
            seal: None,
            recent: RefCell::new(None),
            writer: Writer::new(),
        }
    }
}

impl Core {
    fn machine_pin(&self, id: &HostId) -> Option<&str> {
        match &self.gate {
            EntryGate::Ready { .. } => {
                crate::core::access::live_machine(self.account.profile()?, &id.0)
                    .filter(|machine| {
                        self.account
                            .trusts_machine_key(&machine.id, &machine.public_key.x)
                    })
                    .map(|machine| machine.public_key.x.as_str())
            }
            EntryGate::Local => self
                .hosts_file
                .hosts
                .iter()
                .find(|host| &host.id == id)
                .map(|host| host.fingerprint.as_str()),
            EntryGate::Restoring | EntryGate::SignedOut => None,
        }
    }

    fn sidebar_slot(&self, id: &HostId) -> Option<Slot> {
        let key = self.cache.seal.as_ref()?;
        let pin = self.machine_pin(id)?;
        Some(key.slot(self.files.snapshot_path(id), format!("sidebar/{id}/{pin}")))
    }

    fn recent_slot(&self) -> Option<Slot> {
        let key = self.cache.seal.as_ref()?;
        Some(key.slot(
            self.files.dir.join("last-conversation.json"),
            "conversation".to_owned(),
        ))
    }

    pub(super) fn reconcile_cache(&mut self) {
        if self.cache.owner.as_ref() == Some(&self.gate) {
            if self
                .cache
                .recent
                .borrow()
                .as_ref()
                .is_some_and(|recent| self.machine_pin(&recent.host) != Some(recent.pin.as_str()))
            {
                self.forget_recent();
            }
            return;
        }
        if self.cache.seal.is_some() {
            self.forget_recent();
            self.hosts.keys().for_each(|host| self.erase_sidebar(host));
        }
        self.cache.owner = Some(self.gate.clone());
        self.cache.seal = match Seal::open(self) {
            Ok(key) => key,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not unlock the saved workspace");
                None
            }
        };
        let Some(slot) = self.recent_slot() else {
            return;
        };
        let recent = match slot.read::<Recent>() {
            Ok(Some(recent)) => recent,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not restore the last conversation");
                self.forget_recent();
                return;
            }
        };
        if self.machine_pin(&recent.host) != Some(recent.pin.as_str())
            || recent
                .page
                .items
                .iter()
                .any(|item| item.thread_id != recent.thread)
            || recent
                .page
                .runs
                .iter()
                .any(|run| run.thread_id != recent.thread)
        {
            self.forget_recent();
            return;
        }
        if self.pending_screen.is_none()
            && self.screen == Screen::Home
            && (self.account.relay_enabled()
                || self.dials_directly(&recent.host)
                || self.paired_directly(&recent.host))
        {
            self.show(Screen::Thread {
                host: recent.host.clone(),
                thread: recent.thread.clone(),
            });
            self.events.push(super::CoreEvent::ScreenChanged);
        }
        self.cache.recent.replace(Some(Arc::new(recent)));
    }

    pub(super) fn load_snapshot(&self, id: &HostId) -> ThreadSnapshot {
        let Some(slot) = self.sidebar_slot(id) else {
            return ThreadSnapshot::default();
        };
        match slot.read() {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => ThreadSnapshot::default(),
            Err(error) => {
                tracing::warn!(host = %id, error = %diagnostics::chain(&error), "could not restore the sidebar");
                self.erase_sidebar(id);
                ThreadSnapshot::default()
            }
        }
    }

    pub(super) fn save_snapshot(&self, id: &HostId, snapshot: Arc<ThreadSnapshot>) {
        if let Some(slot) = self.sidebar_slot(id) {
            self.cache.writer.queue(Save::Sidebar(slot, snapshot));
        }
    }

    fn erase_sidebar(&self, id: &HostId) {
        self.cache
            .writer
            .queue(Save::Erase(self.files.snapshot_path(id)));
    }

    fn forget_recent(&self) {
        self.cache.recent.replace(None);
        self.cache
            .writer
            .queue(Save::Erase(self.files.dir.join("last-conversation.json")));
    }

    pub(super) fn forget_cached_host(&self, id: &HostId) {
        self.erase_sidebar(id);
        if self
            .cache
            .recent
            .borrow()
            .as_ref()
            .is_some_and(|recent| &recent.host == id)
        {
            self.forget_recent();
        }
    }

    pub(super) fn check_cached_thread(&self, id: &HostId, thread: &ThreadId) {
        if self
            .cache
            .recent
            .borrow()
            .as_ref()
            .is_some_and(|recent| &recent.host == id && &recent.thread == thread)
            && self.host(id).is_some_and(|host| {
                matches!(
                    host.thread_unavailable(thread),
                    Some(ThreadUnavailable::Deleted | ThreadUnavailable::Missing)
                ) || host
                    .confirmed_thread(thread)
                    .is_some_and(|data| data.archived)
            })
        {
            self.forget_recent();
        }
    }

    #[must_use]
    pub fn opening_saved_conversation(&self) -> bool {
        let Screen::Thread { host, thread } = self.workspace_screen() else {
            return false;
        };
        self.cache.recent.borrow().as_ref().is_some_and(|saved| {
            &saved.host == host
                && &saved.thread == thread
                && self.host(host).is_some_and(|data| {
                    data.status == crate::core::ConnectionStatus::Connecting
                        && data
                            .confirmed_thread(thread)
                            .is_some_and(|data| !data.archived)
                })
        })
    }

    #[must_use]
    pub fn cached_conversation(&self, id: &HostId, thread: &ThreadId) -> Option<(Seq, ItemsPage)> {
        let cache = self.cache.recent.borrow();
        let recent = cache.as_ref()?;
        let host = self.host(id)?;
        (&recent.host == id
            && &recent.thread == thread
            && self.machine_pin(id) == Some(recent.pin.as_str())
            && !host.is_provisional(thread)
            && host
                .confirmed_thread(thread)
                .is_some_and(|data| !data.archived))
        .then(|| (recent.head, recent.page.clone()))
    }

    pub fn remember_conversation(
        &self,
        id: &HostId,
        thread: &ThreadId,
        validated: Option<Seq>,
        page: ItemsPage,
    ) {
        if !matches!(self.workspace_screen(), Screen::Thread { host, thread: shown } if host == id && shown == thread)
        {
            return;
        }
        let Some(host) = self.host(id) else { return };
        if host.is_provisional(thread)
            || host
                .confirmed_thread(thread)
                .is_none_or(|data| data.archived)
            || page.items.is_empty()
        {
            return;
        }
        let (Some(slot), Some(pin), Some(head)) =
            (self.recent_slot(), self.machine_pin(id), validated)
        else {
            return;
        };
        let recent = Arc::new(Recent {
            host: id.clone(),
            pin: pin.to_owned(),
            thread: thread.clone(),
            head,
            page,
        });
        self.cache.recent.replace(Some(Arc::clone(&recent)));
        self.cache.writer.queue(Save::Conversation(slot, recent));
    }
}
