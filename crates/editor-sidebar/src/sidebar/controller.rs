use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use artisan_api::{Project, ProjectId, ThreadId, Timestamp};

use editor_core::client::CallError;
use editor_core::delivery::Delivery;
use editor_core::host::ThreadPageDirection;
use editor_core::{
    CompletionKey, CompletionScope, CompletionSlot, Core, EditThreadError, HostId, HostInstance,
    Screen, ThreadEdit,
};

use super::geometry::{
    OlderThreads, PageDirection, PageLoad, PageState, PaneDistances, PaneViewport, PaneViewports,
    ThreadPane, page_direction,
};
use super::list::{HitRow, Lists, RowState, Scene};
use super::picker::{self, FolderPicker};
use super::project_reads::ProjectReads;
use super::row::rename_value;

const MIN_TEXT_QUERY: usize = 3;
const SEARCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);

enum Completion {
    Action {
        key: CompletionKey,
        error: EditThreadError,
    },
    Browse {
        picker: PickerIdentity,
        result: Result<Option<picker::Directory>, picker::OperationError>,
    },
    Create {
        picker: PickerIdentity,
        result: Result<Project, picker::OperationError>,
    },
    RemoveProject {
        key: CompletionKey,
        project: ProjectId,
        error: CallError,
    },
    Search {
        key: CompletionKey,
        query: String,
        result: Result<artisan_api::TextSearchPage, CallError>,
    },
}

struct TextHits {
    query: std::rc::Rc<str>,
    rows: std::rc::Rc<[HitRow]>,
    gap: Option<SearchGap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchGap {
    Indexing,
    Incomplete,
}

enum TextResults {
    Idle,
    Searching(String),
    Found(TextHits),
    Failed {
        query: String,
        cause: editor_core::Problem,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSearchStatus<'a> {
    Idle,
    Searching,
    Failed(&'a editor_core::Problem),
}

#[derive(Clone, Copy, Debug)]
pub enum ThreadChange<'a> {
    None,
    Thread(&'a HostId, &'a ThreadId),
    Repositories,
    Any,
}

#[derive(Default)]
struct Moved {
    threads: BTreeSet<(HostId, ThreadId)>,
    repositories: bool,
}

impl Moved {
    fn note(&mut self, change: ThreadChange<'_>) {
        match change {
            ThreadChange::Thread(host, thread) => {
                self.threads.insert((host.clone(), thread.clone()));
            }
            ThreadChange::Repositories => self.repositories = true,
            ThreadChange::None | ThreadChange::Any => {}
        }
    }
}

enum Unsynced {
    Unreported,
    Reported(Moved),
    Any,
}

impl Unsynced {
    fn report(&mut self, change: ThreadChange<'_>) {
        match (&mut *self, change) {
            (Self::Any, _) => {}
            (_, ThreadChange::Any) => *self = Self::Any,
            (Self::Reported(moved), change) => moved.note(change),
            (Self::Unreported, change) => {
                let mut moved = Moved::default();
                moved.note(change);
                *self = Self::Reported(moved);
            }
        }
    }
}

struct RowLook {
    theme: editor_ui::theme::ArtisanTheme,
    reduced_motion: bool,
    epoch: u64,
}

static NEXT_ROW_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

type RowEmitter = std::rc::Rc<dyn Fn(super::view::ViewAction)>;

struct SyncState {
    unsynced: Unsynced,
    restart_search: bool,
    synced_revision: Option<u64>,
    sync_count: u64,
}

impl SyncState {
    const fn new() -> Self {
        Self {
            unsynced: Unsynced::Any,
            restart_search: false,
            synced_revision: None,
            sync_count: 0,
        }
    }
}

const fn pane_of(face: super::faces::Face) -> ThreadPane {
    match face {
        super::faces::Face::Working => ThreadPane::Inbox,
        super::faces::Face::Settled => ThreadPane::Settled,
    }
}

pub struct Sidebar {
    pub host: Option<HostId>,
    host_instance: Option<HostInstance>,
    pub open: Option<ThreadId>,
    pub lists: Lists,
    pub search: std::rc::Rc<std::cell::RefCell<editor_ui::text::Editor>>,
    pub thread_turn: super::faces::Turn,
    thread_gesture: super::faces::Gesture,
    pub(super) thread_press: super::row::ThreadPress,
    motion_live: bool,
    pub(crate) rail_motion: super::rail::RailMotion,
    pub threads_edges: editor_ui::scroll_edge::ScrollEdges,
    working_pulses: std::rc::Rc<
        std::cell::RefCell<
            std::collections::HashMap<(HostId, ThreadId), editor_ui::motion::WorkingPulse>,
        >,
    >,
    thread_viewports: PaneViewports,
    row_look: std::cell::RefCell<Option<RowLook>>,
    pub(super) drawn_lists: super::view::DrawnLists,
    row_emitter: std::rc::Rc<std::cell::RefCell<Option<RowEmitter>>>,
    pub error: Option<editor_core::Problem>,
    pub(crate) menu: Option<RowMenu>,
    pub menu_generation: u64,
    pub rename: Option<ThreadTarget>,
    pub rename_generation: u64,
    pub(super) drag: Option<(HostId, HostInstance, ThreadId)>,
    pub(super) effects: Vec<SidebarEffect>,
    pub picker: Option<FolderPicker>,
    picker_generation: u64,
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    dialog_executable: Option<std::path::PathBuf>,
    browse_task: Option<editor_core::runtime::AbortOnDropHandle<()>>,
    text_search: CompletionSlot,
    actions: CompletionScope,
    text_results: TextResults,
    completions: Delivery<Completion>,
    sync_state: SyncState,
    left_out: BTreeSet<HostId>,
    project_reads: ProjectReads,
}

#[derive(Clone, Debug)]
pub enum SidebarEffect {
    ShowDragPreview {
        payload: editor_core::DraggedThread,
        offset: aqua_core::Point,
    },
    HideDragPreview,
    Reveal(HitRow),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadTarget {
    pub host: HostId,
    pub instance: HostInstance,
    pub thread: ThreadId,
}

impl ThreadTarget {
    pub(crate) fn owner<'a>(&self, core: &'a Core) -> Option<&'a editor_core::HostData> {
        core.host_if_instance(&self.host, self.instance)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThreadMenu {
    pub(crate) target: ThreadTarget,
    pub(crate) position: aqua_core::Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectMenuStage {
    Actions,
    ConfirmingRemoval,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectMenu {
    pub(crate) group: super::grouping::GroupKey,
    pub(crate) label: String,
    pub(crate) position: aqua_core::Point,
    pub(crate) stage: ProjectMenuStage,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowMenu {
    Thread(ThreadMenu),
    Project(ProjectMenu),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerIdentity {
    host: HostId,
    instance: HostInstance,
    generation: u64,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

impl Sidebar {
    pub fn drain_effects(&mut self) -> Vec<SidebarEffect> {
        std::mem::take(&mut self.effects)
    }

    pub fn drag_instance(
        &self,
        core: &Core,
        payload: &editor_core::DraggedThread,
    ) -> Option<HostInstance> {
        let (host, instance, thread) = self.drag.as_ref()?;
        if host != &payload.host || thread != &payload.thread {
            return None;
        }
        core.host_if_instance(host, *instance).map(|_| *instance)
    }
    pub fn thread_visual_factory(
        &self,
        theme: &editor_ui::theme::ArtisanTheme,
        reduced_motion: bool,
    ) -> super::view::ThreadVisualFactory {
        let reduced_motion =
            reduced_motion || theme.interaction.motion == editor_ui::theme::Motion::Reduced;
        let pulses = std::rc::Rc::clone(&self.working_pulses);
        let theme = *theme;
        let truncate: super::row::TruncatedText = std::rc::Rc::new(
            move |text, role: editor_ui::kit::TextRole, color, selector| {
                role.text(&theme, text)
                    .hsl_color(color)
                    .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                    .style(
                        aqua_ui::style::Style::new()
                            .min_width(aqua_ui::style::Length::Pct(0.0))
                            .flex_shrink(1.0),
                    )
                    .build()
                    .debug_selector(selector)
            },
        );
        std::rc::Rc::new(move |row, title| {
            let id = (row.host.clone(), row.id.clone());
            let pulses = std::rc::Rc::clone(&pulses);
            let pulse: super::row::WorkingPulse = std::rc::Rc::new(move |child| {
                pulses
                    .borrow_mut()
                    .entry(id.clone())
                    .or_default()
                    .wrap(child, reduced_motion)
            });
            super::row::visual_factory(&theme, std::rc::Rc::clone(&truncate), pulse)(row, title)
        })
    }

    pub(super) fn row_epoch(
        &self,
        theme: &editor_ui::theme::ArtisanTheme,
        reduced_motion: bool,
    ) -> u64 {
        let mut look = self.row_look.borrow_mut();
        match &*look {
            Some(look) if look.reduced_motion == reduced_motion && look.theme == *theme => {
                look.epoch
            }
            Some(_) | None => {
                let epoch = NEXT_ROW_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                *look = Some(RowLook {
                    theme: *theme,
                    reduced_motion,
                    epoch,
                });
                epoch
            }
        }
    }

    pub(super) fn row_emit(&self, emit: RowEmitter) -> RowEmitter {
        self.row_emitter.replace(Some(emit));
        let current = std::rc::Rc::clone(&self.row_emitter);
        std::rc::Rc::new(move |action| {
            let emit = current
                .borrow()
                .as_ref()
                .map(std::rc::Rc::clone)
                .expect("invariant: a thread row is drawn with an emitter");
            emit(action);
        })
    }

    pub fn new() -> Self {
        Self {
            host: None,
            host_instance: None,
            open: None,
            lists: Lists::default(),
            search: std::rc::Rc::new(std::cell::RefCell::new(editor_ui::text::Editor::new(
                "",
                editor_ui::text::Mode::SingleLine,
            ))),
            thread_turn: super::faces::Turn::default(),
            thread_gesture: super::faces::Gesture::Idle,
            thread_press: std::rc::Rc::default(),
            motion_live: false,
            rail_motion: super::rail::RailMotion::default(),
            threads_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            working_pulses: std::rc::Rc::default(),
            thread_viewports: PaneViewports::default(),
            row_look: std::cell::RefCell::default(),
            drawn_lists: super::view::DrawnLists::default(),
            row_emitter: std::rc::Rc::default(),
            error: None,
            menu: None,
            menu_generation: 0,
            rename: None,
            rename_generation: 0,
            drag: None,
            effects: Vec::new(),
            picker: None,
            picker_generation: 0,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
            dialog_executable: None,
            browse_task: None,
            text_search: CompletionSlot::default(),
            actions: CompletionScope::default(),
            text_results: TextResults::Idle,
            completions: Delivery::new(
                NonZeroUsize::new(64).expect("invariant: the completion capacity is non-zero"),
            ),
            sync_state: SyncState::new(),
            left_out: BTreeSet::new(),
            project_reads: ProjectReads::default(),
        }
    }

    pub fn leave_out(&mut self, hosts: &BTreeSet<HostId>) {
        if self.left_out != *hosts {
            self.left_out.clone_from(hosts);
            self.mark_dirty();
        }
    }

    pub fn mark_dirty(&mut self) {
        self.threads_changed(ThreadChange::Any);
    }

    pub fn threads_changed(&mut self, change: ThreadChange<'_>) {
        self.sync_state.unsynced.report(change);
    }

    #[must_use]
    pub const fn sync_count(&self) -> u64 {
        self.sync_state.sync_count
    }

    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.completions.wake_mailbox()
    }

    pub fn host_data<'a>(&self, core: &'a Core) -> Option<&'a editor_core::HostData> {
        let (id, instance) = self.host.as_ref().zip(self.host_instance)?;
        core.host_if_instance(id, instance)
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    #[must_use]
    pub fn with_system_dialogs(mut self, executable: std::path::PathBuf) -> Self {
        self.dialog_executable = Some(executable);
        self
    }

    pub fn picker_revision(&self) -> Option<u64> {
        self.picker.as_ref().map(FolderPicker::revision)
    }

    pub(crate) fn visible_picker(&self, core: &Core) -> Option<&FolderPicker> {
        let picker = self.picker.as_ref()?;
        (picker.visible()
            && core
                .active_host()
                .is_some_and(|host| host.instance() == picker.identity.instance))
        .then_some(picker)
    }

    pub(crate) fn picker_identity(&self, core: &Core) -> Option<PickerIdentity> {
        Some(self.visible_picker(core)?.identity.clone())
    }

    fn owns_picker(&self, core: &Core, key: &PickerIdentity) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|picker| &picker.identity == key)
            && core.host_if_instance(&key.host, key.instance).is_some()
    }

    pub(crate) fn dismiss_picker(&mut self) {
        if !self.picker.as_ref().is_some_and(FolderPicker::creating) {
            self.picker = None;
            self.browse_task = None;
            self.mark_dirty();
        }
    }

    fn reconcile_target(&mut self, core: &Core, allow_text_search: bool) -> bool {
        let host = core.active_host().map(|host| host.id.clone());
        let instance = core.active_host().map(editor_core::HostData::instance);
        let open = match core.workspace_screen() {
            Screen::Thread { thread, .. } => Some(thread.clone()),
            Screen::Home
            | Screen::NewThread { .. }
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => None,
        };
        let host_changed = self.host != host || self.host_instance != instance;
        let mut changed = host_changed || self.open != open;
        if host_changed {
            if self.drag.take().is_some() {
                self.effects.push(SidebarEffect::HideDragPreview);
            }
            self.working_pulses.borrow_mut().clear();
            self.menu = None;
            self.rename = None;
            self.error = None;
            self.thread_turn = super::faces::Turn::default();
            self.thread_gesture = super::faces::Gesture::Idle;
            self.thread_press = std::rc::Rc::default();
            self.text_search.cancel();
            self.text_results = TextResults::Idle;
            self.actions.renew();
            self.mark_dirty();
        }
        if self.picker.as_ref().is_some_and(|picker| {
            let key = &picker.identity;
            core.host_if_instance(&key.host, key.instance).is_none()
                || (instance != Some(key.instance) && !picker.creating())
        }) {
            self.picker = None;
            self.browse_task = None;
            self.mark_dirty();
            changed = true;
        }
        self.host = host;
        self.host_instance = instance;
        self.open = open;
        if host_changed {
            if allow_text_search {
                self.sync_state.restart_search = false;
                self.search_text(core);
            } else {
                self.sync_state.restart_search = true;
            }
        } else if allow_text_search && std::mem::take(&mut self.sync_state.restart_search) {
            self.search_text(core);
        }
        changed
    }

    pub fn sync(&mut self, core: &Core, now: Timestamp) {
        self.reconcile_target(core, true);
        self.mark_dirty();
        self.sync_lists(core, now);
    }

    fn sync_lists(&mut self, core: &Core, now: Timestamp) -> bool {
        let hosts: Vec<_> = core
            .hosts()
            .map(|(_, host)| host)
            .filter(|host| !self.left_out.contains(&host.id))
            .collect();
        let search = self.search.borrow();
        let scene = Scene {
            selected: self.host.as_ref().zip(self.open.as_ref()),
            query: search.text(),
            now,
        };
        let listed = match std::mem::replace(&mut self.sync_state.unsynced, Unsynced::Unreported) {
            Unsynced::Reported(moved) => {
                let regrouped = moved.repositories && self.lists.follow_repositories(&hosts);
                self.lists.update(&hosts, &moved.threads, scene) || regrouped
            }
            Unsynced::Any | Unsynced::Unreported => self.lists.reconcile(&hosts, scene),
        };
        let found = self.lists.show_hits(match &self.text_results {
            TextResults::Found(hits) if hits.query.as_ref() == scene.query.trim() => {
                Some(&hits.rows)
            }
            TextResults::Idle
            | TextResults::Searching(_)
            | TextResults::Found(_)
            | TextResults::Failed { .. } => None,
        });
        if listed {
            self.working_pulses
                .borrow_mut()
                .retain(|(host, thread), _| {
                    self.lists
                        .row(host, thread)
                        .is_some_and(|row| row.state == RowState::Working)
                });
        }
        self.sync_state.synced_revision = Some(core.state_revision());
        self.sync_state.sync_count = self.sync_state.sync_count.saturating_add(1);
        listed || found
    }

    fn finish_text_search(
        &mut self,
        host: &HostId,
        query: String,
        result: Result<artisan_api::TextSearchPage, CallError>,
    ) {
        match result {
            Ok(page) => {
                let query: std::rc::Rc<str> = query.into();
                self.text_results = TextResults::Found(TextHits {
                    rows: page
                        .hits
                        .iter()
                        .filter_map(|hit| HitRow::of(hit, std::rc::Rc::clone(&query)))
                        .collect(),
                    query,
                    gap: match page.coverage {
                        artisan_api::SearchCoverage::Complete => None,
                        artisan_api::SearchCoverage::Indexing => Some(SearchGap::Indexing),
                        artisan_api::SearchCoverage::Incomplete => Some(SearchGap::Incomplete),
                    },
                });
                self.mark_dirty();
            }
            Err(error) => {
                tracing::warn!(
                    %host,
                    query_chars = query.chars().count(),
                    error = %diagnostics::chain(&error),
                    "couldn't search message text"
                );
                self.text_results = TextResults::Failed {
                    query,
                    cause: editor_core::Problem::calling_forge("Couldn't search messages.", &error),
                };
                self.mark_dirty();
            }
        }
    }

    fn apply_completions(&mut self, core: &mut Core, completions: Vec<Completion>) -> bool {
        let mut accepted = false;
        for completion in completions {
            match completion {
                Completion::Action { key, error } if self.actions.accepts(core, &key) => {
                    accepted = true;
                    let host = key.host();
                    tracing::error!(%host, error = %diagnostics::chain(&error), "a thread action failed");
                    self.error = Some(error.problem());
                }
                Completion::Browse {
                    picker: key,
                    result,
                } if self.owns_picker(core, &key) => {
                    self.browse_task = None;
                    accepted = true;
                    match result.transpose() {
                        None => self.dismiss_picker(),
                        Some(listing) => {
                            let picker = self
                                .picker
                                .as_mut()
                                .expect("invariant: accepted folder requests have a picker");
                            if picker.loaded(listing) {
                                self.create_project(core);
                            }
                        }
                    }
                }
                Completion::Search { key, query, result }
                    if self.text_search.finish(core, &key) =>
                {
                    accepted = true;
                    self.finish_text_search(key.host(), query, result);
                }
                Completion::Create {
                    picker: key,
                    result,
                } if self.owns_picker(core, &key) => {
                    accepted = true;
                    match result {
                        Ok(project) => {
                            self.picker = None;
                            if self.host.as_ref() == Some(&key.host)
                                && self.host_instance == Some(key.instance)
                                && core
                                    .active_host()
                                    .is_some_and(|current| current.instance() == key.instance)
                            {
                                core.navigate(Screen::NewThread {
                                    host: key.host,
                                    project: Some(project.id),
                                });
                            }
                        }
                        Err(error) => {
                            self.picker
                                .as_mut()
                                .expect("invariant: accepted project requests have a picker")
                                .failed("Couldn't add this folder.", &error);
                        }
                    }
                }
                Completion::RemoveProject {
                    key,
                    project,
                    error,
                } if self.actions.accepts(core, &key) => {
                    accepted = true;
                    let host = key.host();
                    tracing::error!(%host, %project, error = %diagnostics::chain(&error), "removing a project failed");
                    self.error = Some(editor_core::Problem::calling_forge(
                        "Couldn't remove this project.",
                        &error,
                    ));
                }
                Completion::Action { .. }
                | Completion::Browse { .. }
                | Completion::Search { .. }
                | Completion::Create { .. }
                | Completion::RemoveProject { .. } => {}
            }
        }
        if accepted {
            self.mark_dirty();
        }
        accepted
    }

    pub fn drain(&mut self, core: &mut Core, now: Timestamp) -> bool {
        let completions = self.completions.drain();
        let retry_moved = self.project_reads.follow(core);
        if self.sync_state.synced_revision != Some(core.state_revision())
            && matches!(self.sync_state.unsynced, Unsynced::Unreported)
        {
            self.mark_dirty();
        }
        if self.lists.next_tick().is_some_and(|at| at <= now) {
            self.threads_changed(ThreadChange::None);
        }
        if completions.is_empty() && matches!(self.sync_state.unsynced, Unsynced::Unreported) {
            return retry_moved;
        }
        let load = super::view::visible_load_state(self, core);
        let retargeted = self.reconcile_target(core, true);
        let accepted = self.apply_completions(core, completions);
        let projects_moved = match &self.sync_state.unsynced {
            Unsynced::Unreported => false,
            Unsynced::Reported(moved) => moved.repositories,
            Unsynced::Any => true,
        };
        let listed = match self.sync_state.unsynced {
            Unsynced::Unreported => false,
            Unsynced::Reported(_) | Unsynced::Any => self.sync_lists(core, now),
        };
        let retry_moved = retry_moved | (projects_moved && self.read_shown_projects(core));
        self.page_at_viewport(core, false);
        retargeted
            || accepted
            || listed
            || retry_moved
            || load != super::view::visible_load_state(self, core)
    }

    pub fn drain_hidden(&mut self, core: &mut Core) -> bool {
        let completions = self.completions.drain();
        let shown = (self.host_instance, self.open.clone());
        self.reconcile_target(core, false);
        let changed = shown.0 != self.host_instance || shown.1 != self.open;
        self.apply_completions(core, completions) || changed
    }

    pub fn open_thread(&self, core: &mut Core, thread: ThreadId) {
        if let Some((host, instance)) = self.host.as_ref().zip(self.host_instance)
            && core.host_if_instance(host, instance).is_some()
        {
            core.navigate(Screen::Thread {
                host: host.clone(),
                thread,
            });
        }
    }

    pub fn new_thread(&self, core: &mut Core, project: Option<ProjectId>) {
        let Some(host) = self.host_data(core) else {
            return;
        };
        let project = project.or_else(|| {
            self.open
                .as_ref()
                .and_then(|id| host.threads.get(id))
                .map(|thread| thread.project_id.clone())
        });
        let host = host.id.clone();
        core.navigate(Screen::NewThread { host, project });
    }

    pub(crate) fn edit(&self, core: &mut Core, target: &ThreadTarget, edit: ThreadEdit) {
        let Some(host) = core.host_mut_if_instance(&target.host, target.instance) else {
            return;
        };
        let thread = &target.thread;
        let key = self.actions.key(&host.id, host.instance());
        let sender = self.completions.sender();
        host.edit_thread(
            thread,
            edit,
            Box::new(move |result| {
                Box::pin(async move {
                    if let Err(error) = result {
                        sender.offer(Completion::Action { key, error }).await;
                    }
                })
            }),
        );
    }

    pub(crate) fn project_members(
        &self,
        core: &Core,
        group: &super::grouping::GroupKey,
    ) -> BTreeSet<(HostId, ProjectId)> {
        if core.daemon_enabled() {
            return super::grouping::conversation_groups(core)
                .into_iter()
                .filter_map(|(member, identity)| (&identity.key == group).then_some(member))
                .collect();
        }
        self.lists
            .members(group)
            .map(|(host, project)| (host.clone(), project.clone()))
            .collect()
    }

    pub fn remove_project(&mut self, core: &Core, group: &super::grouping::GroupKey) {
        for (host, project) in self.project_members(core, group) {
            if let Some(current) = core
                .host(&host)
                .filter(|current| !super::machines::offline(current))
            {
                let key = self.actions.key(&current.id, current.instance());
                let client = current.client.clone();
                let sender = self.completions.sender();
                editor_core::runtime::runtime().spawn(async move {
                    if let Err(error) = client.remove_project(&project).await {
                        sender
                            .offer(Completion::RemoveProject {
                                key,
                                project,
                                error,
                            })
                            .await;
                    }
                });
            } else {
                tracing::error!(%host, %project, "a project cannot be removed from a computer that is not connected");
                self.error = Some(editor_core::Problem::new(
                    "Couldn't remove this project from a computer that isn't connected.",
                ));
            }
        }
        self.mark_dirty();
    }

    pub fn settle(&self, core: &mut Core, thread: &ThreadId, observed_seq: artisan_api::Seq) {
        if let Some(host) = self.host_data(core) {
            let target = ThreadTarget {
                host: host.id.clone(),
                instance: host.instance(),
                thread: thread.clone(),
            };
            self.edit(core, &target, ThreadEdit::Settle { observed_seq });
        }
    }

    pub(crate) fn submit_rename(&mut self, core: &mut Core, text: &str) {
        let Some(thread) = self.rename.take() else {
            return;
        };
        let Some(title) = rename_value(text) else {
            return;
        };
        self.edit(core, &thread, ThreadEdit::Rename(title));
        self.mark_dirty();
    }

    pub(crate) fn report_thread_viewport(
        &mut self,
        core: &mut Core,
        pane: ThreadPane,
        viewport: aqua_ui::collection_runtime::CollectionViewport,
    ) -> bool {
        self.thread_viewports.report(
            pane,
            PaneViewport {
                distances: PaneDistances {
                    viewport_height: viewport.viewport_height,
                    above: viewport.distance_from_start,
                    below: viewport.distance_from_end,
                },
                shown: viewport.visible.start..viewport.visible.end,
            },
        );
        let shown = self.projects_on(core, pane);
        for (id, project) in &shown {
            if let Some(host) = core.host_mut(id) {
                host.load_repository(project, false);
            }
        }
        let retry_moved = self.read_projects(core, shown);
        self.page_at_viewport(core, false);
        retry_moved
    }

    fn projects_on(&self, core: &Core, pane: ThreadPane) -> BTreeSet<(HostId, ProjectId)> {
        let face = match pane {
            ThreadPane::Inbox => super::faces::Face::Working,
            ThreadPane::Settled => super::faces::Face::Settled,
        };
        self.host_data(core)
            .zip(self.thread_viewports.on(pane))
            .map_or_else(BTreeSet::new, |(host, viewport)| {
                self.lists
                    .entries(host, face)
                    .projects(viewport.shown.clone())
            })
    }

    pub fn page_at_viewport(&self, core: &mut Core, scrolled: bool) {
        let face = self.thread_turn.face(core.clock().now());
        let requests: Vec<_> = core
            .hosts()
            .filter_map(|(_, host)| {
                self.page_direction(host, face, scrolled)
                    .map(|direction| (host.id.clone(), direction))
            })
            .collect();
        for (id, direction) in requests {
            if let Some(host) = core.host_mut(&id) {
                host.load_threads(
                    false,
                    match direction {
                        PageDirection::Older => ThreadPageDirection::Older,
                        PageDirection::Newer => ThreadPageDirection::Newer,
                    },
                );
            }
        }
    }

    fn page_direction(
        &self,
        host: &editor_core::HostData,
        face: super::faces::Face,
        scrolled: bool,
    ) -> Option<PageDirection> {
        let page = host.thread_page(false);
        let load = match (page.is_loading() || !page.is_loaded(), page.error()) {
            (true, _) => PageLoad::Pending,
            (false, Some(_)) => PageLoad::Failed { scrolled },
            (false, None) => PageLoad::Ready,
        };
        let older = if face == super::faces::Face::Working && self.lists.hides_threads_of(&host.id)
        {
            OlderThreads::Hidden
        } else {
            OlderThreads::Shown
        };
        let state = PageState {
            load,
            at_latest: page.at_latest(),
            has_older: page.has_older(),
            older,
        };
        page_direction(self.thread_viewports.on(pane_of(face))?.distances, state)
    }

    pub(crate) fn settle_thread_face(&mut self, now: web_time::Instant, direction: f32) {
        self.thread_turn = self.thread_turn.settle(direction, now);
    }

    pub fn offer_thread_turn(
        &mut self,
        core: &Core,
        input: &aqua_core::InputEvent,
        bounds: aqua_core::Rect,
    ) -> super::faces::GestureHandling {
        use super::faces::{GestureHandling, GestureStep, Turn};
        use super::row::Press;
        let contact = self.thread_gesture.contact();
        let mut press = self.thread_press.borrow_mut();
        let draggable = matches!(*press, Press::Held(_));
        let step = self.thread_gesture.offer(
            input,
            bounds,
            core.clock().now(),
            matches!(self.thread_turn, Turn::Rest(_)),
            draggable,
        );
        match (contact, self.thread_gesture.contact(), step) {
            (None, Some(contact), _) => *press = Press::Waiting(contact),
            (Some(contact), None, GestureStep::PickUp) => {
                let Press::Held(grip) = std::mem::take(&mut *press) else {
                    unreachable!("invariant: pointer {contact} can only pick up a held thread");
                };
                *press = Press::Dragging(grip);
            }
            (Some(_), None, _) => *press = Press::Idle,
            (None, None, _) | (Some(_), Some(_), _) => {}
        }
        drop(press);
        let owner = || contact.expect("invariant: a sidebar drag has a primary pointer");
        match step {
            GestureStep::Pass => GestureHandling::Pass,
            GestureStep::Hold => GestureHandling::Handled,
            GestureStep::Settle(direction) => {
                self.settle_thread_face(core.clock().now(), direction);
                GestureHandling::Finish
            }
            GestureStep::Track(progress) => {
                self.thread_turn = self.thread_turn.drag(progress);
                GestureHandling::Track(owner())
            }
            GestureStep::PickUp => {
                self.thread_turn = Turn::Rest(self.thread_turn.origin());
                GestureHandling::PickUp(owner())
            }
        }
    }

    pub fn advance_motion(&mut self, now: web_time::Instant, reduced_motion: bool) -> bool {
        self.thread_turn = self.thread_turn.advance(now, reduced_motion);
        let turning = matches!(self.thread_turn, super::faces::Turn::Settle { .. });
        let live = turning || self.rail_motion.animating(now);
        std::mem::replace(&mut self.motion_live, live) || live
    }

    pub fn next_tick(&self) -> Option<Timestamp> {
        self.lists
            .next_tick()
            .into_iter()
            .chain(self.project_reads.next_retry())
            .min()
    }

    fn read_shown_projects(&mut self, core: &mut Core) -> bool {
        let shown = self.projects_on(core, pane_of(self.thread_turn.face(core.clock().now())));
        self.read_projects(core, shown)
    }

    fn read_projects(&mut self, core: &mut Core, shown: BTreeSet<(HostId, ProjectId)>) -> bool {
        let now = core.clock().now();
        for (id, project) in self.lists.merged_projects() {
            if let Some(host) = core.host_mut(id)
                && host.repository_standing(project).wants_read(now)
            {
                host.load_repository(project, false);
            }
        }
        self.project_reads.show(core, shown)
    }

    pub(crate) fn retry_project_icons(&mut self, core: &mut Core) {
        if let Some(host) = self
            .host
            .as_ref()
            .zip(self.host_instance)
            .and_then(|(id, instance)| core.host_mut_if_instance(id, instance))
        {
            host.retry_project_icons();
            self.read_shown_projects(core);
        }
    }

    pub(crate) fn dismiss_rollback_notice(&self, core: &mut Core) {
        if let Some(host) = self
            .host
            .as_ref()
            .zip(self.host_instance)
            .and_then(|(id, instance)| core.host_mut_if_instance(id, instance))
        {
            host.dismiss_rollback_notice();
        }
    }

    pub(crate) fn retry_threads(&self, core: &mut Core) {
        if let Some(host) = self
            .host
            .as_ref()
            .zip(self.host_instance)
            .and_then(|(id, instance)| core.host_mut_if_instance(id, instance))
        {
            let page = host.thread_page(false);
            let direction = if page.is_loaded() && page.has_older() {
                ThreadPageDirection::Older
            } else {
                ThreadPageDirection::Latest
            };
            host.load_threads(false, direction);
        }
    }

    pub fn add_project(&mut self, core: &Core) {
        if self.picker.is_some() {
            return;
        }
        let Some(host) = self.host_data(core) else {
            return;
        };
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        let mode = match &self.dialog_executable {
            None => picker::Mode::Browser,
            Some(executable)
                if core.hosts().any(|(config, data)| {
                    data.instance() == host.instance()
                        && config.kind == editor_core::HostKind::Local
                        && editor_core::hosts::is_loopback(&config.address)
                }) =>
            {
                picker::Mode::Local(executable.clone())
            }
            Some(executable) => picker::Mode::Remote(executable.clone()),
        };
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        let mode = picker::Mode::Browser;
        self.picker_generation = self.picker_generation.wrapping_add(1);
        let identity = PickerIdentity {
            host: host.id.clone(),
            instance: host.instance(),
            generation: self.picker_generation,
        };
        self.picker = Some(FolderPicker::new(identity, host.name.clone(), &mode));
        self.mark_dirty();
        self.request_folders(core, picker::Request::Open(mode));
    }

    pub(crate) fn browse(&mut self, core: &Core, destination: picker::Destination) {
        if let Some(request) = self
            .picker
            .as_mut()
            .and_then(|picker| picker.navigate(destination))
        {
            self.mark_dirty();
            self.request_folders(core, request);
        }
    }

    fn request_folders(&mut self, core: &Core, request: picker::Request) {
        let source = self
            .picker
            .as_ref()
            .expect("invariant: browsing belongs to an open picker");
        let picker = source.identity.clone();
        let machine = source.machine.clone();
        let host = core
            .host_if_instance(&picker.host, picker.instance)
            .expect("invariant: the current picker belongs to a connected Forge");
        let client = host.client.clone();
        let sender = self.completions.sender();
        let task = editor_core::runtime::runtime().spawn(async move {
            let result = request.run(client, machine).await;
            sender.offer(Completion::Browse { picker, result }).await;
        });
        self.browse_task = Some(editor_core::runtime::AbortOnDropHandle::new(task));
    }

    pub fn search_text(&mut self, core: &Core) {
        self.mark_dirty();
        self.text_search.cancel();
        let query = self.search.borrow().text().trim().to_owned();
        if query.chars().count() < MIN_TEXT_QUERY {
            self.text_results = TextResults::Idle;
            return;
        }
        let Some(host) = self.host_data(core) else {
            return;
        };
        self.text_results = TextResults::Searching(query.clone());
        let client = host.client.clone();
        let sender = self.completions.sender();
        self.text_search
            .spawn(&host.id, host.instance(), move |key| async move {
                editor_core::runtime::defer(SEARCH_PAUSE).await;
                let result = client
                    .text_search(&artisan_api::TextSearchQuery {
                        query: query.clone(),
                        limit: None,
                    })
                    .await;
                sender
                    .offer(Completion::Search { key, query, result })
                    .await;
            });
    }

    pub fn text_search_status(&self) -> TextSearchStatus<'_> {
        let search = self.search.borrow();
        let query = search.text().trim();
        match &self.text_results {
            TextResults::Searching(searched) if searched == query => TextSearchStatus::Searching,
            TextResults::Failed {
                query: searched,
                cause,
            } if searched == query => TextSearchStatus::Failed(cause),
            TextResults::Idle
            | TextResults::Searching(_)
            | TextResults::Found(_)
            | TextResults::Failed { .. } => TextSearchStatus::Idle,
        }
    }

    pub fn text_search_gap(&self) -> Option<SearchGap> {
        let search = self.search.borrow();
        let query = search.text().trim();
        match &self.text_results {
            TextResults::Found(found) if found.query.as_ref() == query => found.gap,
            TextResults::Idle
            | TextResults::Searching(_)
            | TextResults::Found(_)
            | TextResults::Failed { .. } => None,
        }
    }

    pub(crate) fn clear_search(&mut self, core: &Core, now: Timestamp) {
        self.search.borrow_mut().set_text("");
        self.search_text(core);
        self.sync(core, now);
    }

    pub(crate) fn create_project(&mut self, core: &Core) {
        let Some(current) = &mut self.picker else {
            return;
        };
        let picker = current.identity.clone();
        let Some(host) = core.host_if_instance(&picker.host, picker.instance) else {
            return;
        };
        let Some(request) = current.begin_create() else {
            return;
        };
        self.mark_dirty();
        let client = host.client.clone();
        let sender = self.completions.sender();
        editor_core::runtime::runtime().spawn(async move {
            let result = request.create(&client).await;
            sender.offer(Completion::Create { picker, result }).await;
        });
    }
}

impl std::fmt::Debug for Sidebar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sidebar")
            .field("host", &self.host)
            .field("open", &self.open)
            .finish_non_exhaustive()
    }
}
