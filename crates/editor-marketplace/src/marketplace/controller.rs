use std::collections::HashMap;
use std::num::NonZeroUsize;
use web_time::Instant;

use artisan_api::{CatalogSkill, Listing, McpServer};

use editor_core::delivery::OwnedDelivery;
use editor_core::{
    CompletionKey, CompletionSlot, Core, CoreEvent, HostEvent, HostId, HostInstance, Problem,
    Screen, runtime,
};
use editor_ui::text::mount::{EditorController, EditorEvent};
use editor_ui::text::{Editor, ListKey as EditorListKey, Mode};
use std::rc::Rc;

use super::{
    Action, ListKey, Marketplace, Operation, OperationError, OperationRequest, SearchRequest,
};
use editor_core::client::CallError;

#[derive(Debug)]
enum Completion {
    Search(
        CompletionKey,
        SearchRequest,
        Result<Vec<Listing>, CallError>,
    ),
    Operation(
        HostId,
        HostInstance,
        editor_core::CatalogMark,
        OperationRequest,
        Result<Vec<CatalogSkill>, OperationError>,
    ),
}

#[derive(PartialEq, Eq)]
enum CatalogState {
    Idle,
    Loading,
    Failed(Problem),
}

impl CatalogState {
    fn of(load: &editor_core::ProjectionLoad) -> Self {
        match (&load.error, load.loading) {
            (Some(error), _) => Self::Failed(error.clone()),
            (None, true) => Self::Loading,
            (None, false) => Self::Idle,
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct ViewSnapshot {
    screen: Screen,
    shown: bool,
    host: Option<HostId>,
    host_instance: Option<HostInstance>,
    query: String,
    kind: super::presentation::Kind,
    entries: Vec<super::Entry>,
    items: Vec<super::presentation::Item>,
    pending: Vec<Operation>,
    notices: Vec<Problem>,
    found_open: bool,
    prompt_hovered: bool,
    catalog: CatalogState,
    prompt_error: Option<Problem>,
    prompt_attention: Option<String>,
}

pub struct MarketplaceController {
    pub page: Marketplace,
    pub search: EditorController,
    completion: OwnedDelivery<Completion>,
    remote_search: CompletionSlot,
    host_instance: Option<HostInstance>,
    write_instances: HashMap<HostId, HostInstance>,
    loading_started: Option<Instant>,
    pub reduced_motion: bool,
    pub(crate) prompt_hovered: bool,
}

impl Default for MarketplaceController {
    fn default() -> Self {
        Self::new(Rc::new(|_| {}))
    }
}

impl MarketplaceController {
    pub fn new(emit: Rc<dyn Fn(super::view::ViewAction)>) -> Self {
        let search =
            EditorController::new(
                Editor::new("", Mode::SingleLine),
                move |event| match event {
                    EditorEvent::Changed => emit(super::view::ViewAction::SearchChanged),
                    EditorEvent::List(key) => emit(super::view::ViewAction::SearchKey(key)),
                    EditorEvent::PresentationChanged
                    | EditorEvent::SelectionChanged { .. }
                    | EditorEvent::Submitted
                    | EditorEvent::PastedFiles { .. } => {}
                },
            );
        Self {
            page: Marketplace::default(),
            search,
            completion: OwnedDelivery::new(
                NonZeroUsize::new(64)
                    .expect("invariant: the marketplace delivery capacity is non-zero"),
            ),
            remote_search: CompletionSlot::default(),
            host_instance: None,
            write_instances: HashMap::new(),
            loading_started: None,
            reduced_motion: false,
            prompt_hovered: false,
        }
    }

    pub(crate) fn view_snapshot(&self, core: &Core) -> ViewSnapshot {
        let host = core.active_host();
        ViewSnapshot {
            screen: core.screen().clone(),
            shown: self.page.shown,
            host: self.page.host.clone(),
            host_instance: self.host_instance,
            query: self.page.query.clone(),
            kind: self.page.kind,
            entries: super::entries(&self.page),
            items: self.page.items.clone(),
            pending: self.page.pending().cloned().collect(),
            notices: self.page.notices().cloned().collect(),
            found_open: self.page.found_open,
            prompt_hovered: self.prompt_hovered,
            catalog: host.map_or(CatalogState::Idle, |host| {
                CatalogState::of(host.catalog_load())
            }),
            prompt_error: host.and_then(|host| host.prompt_load().error.clone()),
            prompt_attention: host
                .and_then(|host| host.global_prompt.as_deref())
                .and_then(super::presentation::prompt_attention),
        }
    }

    pub fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        self.completion.mailbox()
    }

    fn retire_replaced_hosts(&mut self, core: &Core) {
        let page = &mut self.page;
        self.write_instances.retain(|id, instance| {
            match core.host(id).map(editor_core::HostData::instance) {
                Some(live) if live == *instance => {}
                Some(live) => {
                    page.replace_host(id);
                    *instance = live;
                }
                None => page.forget_host(id),
            }
            page.holds_writes(id)
        });
    }

    pub fn sync(&mut self, core: &mut Core) {
        self.retire_replaced_hosts(core);
        self.page.set_shown(
            matches!(core.screen(), Screen::Marketplace) && core.account().marketplace_allowed(),
        );
        if !core.account().marketplace_allowed() {
            self.remote_search.cancel();
            self.page.cancel_search();
        }
        if !self.page.shown {
            self.prompt_hovered = false;
            return;
        }
        let active = core
            .active_host()
            .map(|host| (host.id.clone(), host.instance()));
        let id = active.as_ref().map(|(id, _)| id.clone());
        let instance = active.map(|(_, instance)| instance);
        let host_changed = self.page.host != id || self.host_instance != instance;
        if host_changed {
            self.page.sync_host(None, &[], None, &[]);
            self.remote_search.cancel();
            self.page.cancel_search();
        }
        self.host_instance = instance;
        if let Some(host) = id.as_ref().and_then(|id| core.host_mut(id)) {
            host.load_skill_catalog(false);
            host.load_prompt(false);
            let servers: Vec<McpServer> = host.mcp_servers().unwrap_or_default().to_vec();
            let loading = host.catalog_load().loading
                && host
                    .skill_catalog()
                    .is_none_or(|catalog| catalog.is_empty());
            if loading && self.loading_started.is_none() {
                self.loading_started = Some(Instant::now());
            } else if !loading {
                self.loading_started = None;
            }
            self.page.sync_host(
                id.clone(),
                host.skill_catalog().map_or(&[][..], |catalog| &catalog[..]),
                host.fresh_catalog_read(),
                &servers,
            );
            let failed = !host.catalog_load().loading && host.catalog_load().error.is_some();
            if failed && self.page.reread_failed_catalog() {
                host.load_skill_catalog(true);
            }
        } else {
            self.loading_started = None;
            self.page.sync_host(None, &[], None, &[]);
        }
        if host_changed && self.page.restart_search(Instant::now()) {
            self.schedule_search(core);
        }
    }

    pub(crate) fn loading_started(&self) -> Option<Instant> {
        self.loading_started
    }

    pub fn needs_animation(&self) -> bool {
        self.page.shown && self.loading_started.is_some() && !self.reduced_motion
    }

    pub fn take_focus_request(&mut self) -> bool {
        std::mem::take(&mut self.page.focus_search)
    }

    pub fn selected_entry_index(&self) -> Option<usize> {
        super::entries(&self.page)
            .iter()
            .position(|entry| matches!(entry, super::Entry::Item { selected: true, .. }))
    }

    pub fn selected_entry_key(&self) -> Option<String> {
        self.selected_entry_index()
            .map(|index| format!("marketplace-entry-{index}"))
    }

    pub fn core_event(&mut self, core: &mut Core, event: &CoreEvent) {
        match event {
            CoreEvent::ScreenChanged | CoreEvent::HostsChanged => self.sync(core),
            CoreEvent::Host {
                host,
                event: HostEvent::Changed | HostEvent::Reset,
            } if self.page.shown && self.page.host.as_ref() == Some(host) => self.sync(core),
            CoreEvent::SettingsChanged
            | CoreEvent::AccessChanged
            | CoreEvent::McpSignInChanged
            | CoreEvent::OpenUrl(_)
            | CoreEvent::Account(_)
            | CoreEvent::Host { .. } => {}
        }
    }

    pub fn edited(&mut self, core: &Core) {
        let query = self.search.state().borrow().text().to_owned();
        if query == self.page.query {
            return;
        }
        self.remote_search.cancel();
        self.page.set_query(query, Instant::now());
        self.search
            .state()
            .borrow_mut()
            .set_list_open(!self.page.query.trim().is_empty());
        self.schedule_search(core);
    }

    fn schedule_search(&mut self, core: &Core) {
        if !core.account().marketplace_allowed() {
            return;
        }
        let Some(deadline) = self.page.search_deadline() else {
            return;
        };
        let Some(host) = core
            .active_host()
            .filter(|host| self.page.host.as_ref() == Some(&host.id))
        else {
            return;
        };
        let client = host.client.clone();
        let Some(request) = self.page.take_search(deadline) else {
            return;
        };
        let sender = self.completion.sender();
        self.remote_search
            .spawn(&host.id, host.instance(), move |key| async move {
                runtime::sleep(deadline.saturating_duration_since(Instant::now()))
                    .await
                    .expect("invariant: Editor timers remain available");
                let result = Marketplace::search(&client, &request).await;
                sender.offer(Completion::Search(key, request, result)).await;
            });
    }

    pub(crate) fn clear_search(&mut self, core: &Core) {
        self.search.state().borrow_mut().set_text("");
        self.edited(core);
    }

    pub(crate) fn list_key(&mut self, core: &mut Core, key: EditorListKey) {
        let key = match key {
            EditorListKey::Up => ListKey::Up,
            EditorListKey::Down => ListKey::Down,
            EditorListKey::Accept => ListKey::Accept,
            EditorListKey::Dismiss => {
                self.clear_search(core);
                return;
            }
        };
        if let Some(action) = self.page.list_key(key, Instant::now()) {
            self.act(core, action);
        }
    }

    pub(crate) fn act(&mut self, core: &mut Core, action: Action) {
        match action {
            Action::Navigate(screen) => core.navigate(screen),
            Action::Operation(operation) => self.operate(core, operation),
        }
    }

    pub(crate) fn operate(&mut self, core: &Core, operation: Operation) {
        if !core.account().marketplace_allowed() {
            return;
        }
        self.retire_replaced_hosts(core);
        let Some(host) = core.active_host() else {
            return;
        };
        if self.page.host.as_ref() != Some(&host.id) || self.host_instance != Some(host.instance())
        {
            return;
        }
        let Some(request) = self.page.begin_operation(operation) else {
            return;
        };
        self.send_operation(host, request);
    }

    fn send_operation(&mut self, host: &editor_core::HostData, request: OperationRequest) {
        let client = host.client.clone();
        let id = host.id.clone();
        let instance = host.instance();
        self.write_instances.insert(id.clone(), instance);
        let mark = host.catalog_mark();
        let sender = self.completion.sender();
        runtime::runtime().spawn(async move {
            let result = Marketplace::execute(&client, &request).await;
            sender
                .offer(Completion::Operation(id, instance, mark, request, result))
                .await;
        });
    }

    pub(crate) fn retry_search(&mut self, core: &Core) {
        self.remote_search.cancel();
        if self.page.retry_search(Instant::now()) {
            self.schedule_search(core);
        }
    }

    pub(crate) fn retry(core: &mut Core) {
        if let Some(host) = core
            .active_host()
            .map(|host| host.id.clone())
            .and_then(|id| core.host_mut(&id))
        {
            host.load_prompt(true);
            host.load_skill_catalog(true);
        }
    }

    pub fn drain(&mut self, core: &mut Core) -> bool {
        let before = self.view_snapshot(core);
        let completions = self.completion.drain();
        for completion in completions {
            match completion {
                Completion::Search(key, request, result) => {
                    if self.remote_search.finish(core, &key) {
                        self.page.finish_search(&request, result);
                    } else {
                        self.sync(core);
                    }
                }
                Completion::Operation(id, instance, mark, request, result) => {
                    self.retire_replaced_hosts(core);
                    if let Some(host) = core.host_mut_if_instance(&id, instance) {
                        let reads = host.catalog_reads_issued();
                        let reply =
                            result.map(|saved| match host.adopt_skill_catalog(saved, mark) {
                                editor_core::Adoption::Adopted => super::Reply::Adopted,
                                editor_core::Adoption::Overtaken | editor_core::Adoption::Older => {
                                    super::Reply::Unconfirmed { after: reads }
                                }
                            });
                        if let super::Settled::Done { next, catalog } =
                            self.page.finish_operation(&request, reply, reads)
                        {
                            if catalog == super::CatalogAfter::Reload {
                                host.refresh_skill_catalog();
                            }
                            if let Some(next) = next {
                                self.send_operation(host, next);
                            }
                        }
                    }
                    self.sync(core);
                }
            }
        }
        before != self.view_snapshot(core)
    }
}

impl std::fmt::Debug for MarketplaceController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarketplaceController")
            .field("page", &self.page)
            .field("host_instance", &self.host_instance)
            .finish_non_exhaustive()
    }
}
