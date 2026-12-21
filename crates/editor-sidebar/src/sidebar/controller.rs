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
    HistoryPane, PageDirection, PageLoad, PageState, PaneDistances, PaneViewports, ThreadPane,
};
use super::list::Lists;
use super::picker::{self, FolderPicker};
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
    query: String,
    rows: Vec<super::list::HitRow>,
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

struct SyncState {
    dirty: bool,
    restart_search: bool,
    synced_revision: Option<u64>,
    sync_count: u64,
}

impl SyncState {
    const fn new() -> Self {
        Self {
            dirty: true,
            restart_search: false,
            synced_revision: None,
            sync_count: 0,
        }
    }
}

pub struct Sidebar {
    pub host: Option<HostId>,
    host_instance: Option<HostInstance>,
    pub open: Option<ThreadId>,
    pub lists: Lists,
    pub search: std::rc::Rc<std::cell::RefCell<editor_ui::text::Editor>>,
    pub(crate) history_open: bool,
    pub history_fraction: f32,
    pub thread_turn: super::faces::Turn,
    thread_gesture: super::faces::Gesture,
    pub(super) thread_press: super::row::ThreadPress,
    history_motion: Option<(web_time::Instant, f32)>,
    motion_live: bool,
    pub(crate) rail_motion: super::rail::RailMotion,
    pub threads_edges: editor_ui::scroll_edge::ScrollEdges,
    working_pulses: std::rc::Rc<
        std::cell::RefCell<
            std::collections::HashMap<(HostId, ThreadId), editor_ui::motion::WorkingPulse>,
        >,
    >,
    thread_viewports: PaneViewports,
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
    workspace_background: bool,
    sync_state: SyncState,
    left_out: std::collections::BTreeSet<HostId>,
}

#[derive(Clone, Debug)]
pub enum SidebarEffect {
    ShowDragPreview {
        payload: editor_core::DraggedThread,
        offset: aqua_core::Point,
    },
    HideDragPreview,
    Reveal(super::list::HitRow),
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
        std::rc::Rc::new(move |row, image, host| {
            let id = (row.host.clone(), row.id.clone());
            let pulses = std::rc::Rc::clone(&pulses);
            let pulse: super::row::WorkingPulse = std::rc::Rc::new(move |child| {
                pulses
                    .borrow_mut()
                    .entry(id.clone())
                    .or_default()
                    .wrap(child, reduced_motion)
            });
            super::row::visual_factory(&theme, std::rc::Rc::clone(&truncate), pulse)(
                row, image, host,
            )
        })
    }

    pub fn new(workspace_background: bool) -> Self {
        Self {
            host: None,
            host_instance: None,
            open: None,
            lists: Lists::default(),
            search: std::rc::Rc::new(std::cell::RefCell::new(editor_ui::text::Editor::new(
                "",
                editor_ui::text::Mode::SingleLine,
            ))),
            history_open: false,
            history_fraction: 0.0,
            thread_turn: super::faces::Turn::default(),
            thread_gesture: super::faces::Gesture::Idle,
            thread_press: std::rc::Rc::default(),
            history_motion: None,
            motion_live: false,
            rail_motion: super::rail::RailMotion::default(),
            threads_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            working_pulses: std::rc::Rc::default(),
            thread_viewports: PaneViewports::default(),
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
            workspace_background,
            sync_state: SyncState::new(),
            left_out: std::collections::BTreeSet::new(),
        }
    }

    pub fn leave_out(&mut self, hosts: &std::collections::BTreeSet<HostId>) {
        if self.left_out != *hosts {
            self.left_out.clone_from(hosts);
            self.mark_dirty();
        }
    }

    pub const fn mark_dirty(&mut self) {
        self.sync_state.dirty = true;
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

    pub(crate) fn screen<'a>(&self, core: &'a Core) -> &'a Screen {
        if self.workspace_background {
            core.workspace_screen()
        } else {
            core.screen()
        }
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

    fn reconcile_target(&mut self, core: &Core, allow_text_search: bool) {
        let host = core.active_host().map(|host| host.id.clone());
        let instance = core.active_host().map(editor_core::HostData::instance);
        let screen = if self.workspace_background {
            core.workspace_screen()
        } else {
            core.screen()
        };
        let open = match screen {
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
        if host_changed {
            if self.drag.take().is_some() {
                self.effects.push(SidebarEffect::HideDragPreview);
            }
            self.working_pulses.borrow_mut().clear();
            self.menu = None;
            self.rename = None;
            self.error = None;
            self.thread_viewports = PaneViewports::default();
            self.thread_turn = super::faces::Turn::default();
            self.thread_gesture = super::faces::Gesture::Idle;
            self.thread_press = std::rc::Rc::default();
            self.text_search.cancel();
            self.text_results = TextResults::Idle;
            self.actions.renew();
            self.sync_state.dirty = true;
        }
        if self.picker.as_ref().is_some_and(|picker| {
            let key = &picker.identity;
            core.host_if_instance(&key.host, key.instance).is_none()
                || (instance != Some(key.instance) && !picker.creating())
        }) {
            self.picker = None;
            self.browse_task = None;
            self.sync_state.dirty = true;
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
    }

    pub fn sync(&mut self, core: &Core, now: Timestamp) {
        self.reconcile_target(core, true);
        let query = self.search.borrow().text().to_owned();
        self.lists = Lists::combined(
            core.hosts()
                .map(|(_, host)| host)
                .filter(|host| !self.left_out.contains(&host.id)),
            self.host.as_ref().zip(self.open.as_ref()),
            now,
        )
        .searched(&query);
        if let TextResults::Found(hits) = &self.text_results
            && hits.query == query.trim()
        {
            self.lists.hits.clone_from(&hits.rows);
        }
        let working = self.lists.working();
        self.working_pulses
            .borrow_mut()
            .retain(|id, _| working.contains(id));
        self.sync_state.dirty = false;
        self.sync_state.synced_revision = Some(core.state_revision());
        self.sync_state.sync_count = self.sync_state.sync_count.saturating_add(1);
    }

    fn finish_text_search(
        &mut self,
        host: &HostId,
        query: String,
        result: Result<artisan_api::TextSearchPage, CallError>,
    ) {
        match result {
            Ok(page) => {
                self.text_results = TextResults::Found(TextHits {
                    query,
                    rows: page
                        .hits
                        .iter()
                        .filter_map(super::list::HitRow::of)
                        .collect(),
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
        let tick_due = self.lists.next_tick.is_some_and(|at| at <= now);
        let core_changed = self.sync_state.synced_revision != Some(core.state_revision());
        let needs_sync = self.sync_state.dirty || core_changed || tick_due;
        if !needs_sync && completions.is_empty() {
            return false;
        }
        let before = super::view::visible_state(self, core);
        self.reconcile_target(core, true);
        let accepted = self.apply_completions(core, completions);
        if needs_sync || accepted || self.sync_state.dirty {
            self.sync(core, now);
        }
        self.page_at_viewport(core, false);
        before != super::view::visible_state(self, core)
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
        let Some(host) = self
            .host
            .as_ref()
            .zip(self.host_instance)
            .and_then(|(id, instance)| core.host_if_instance(id, instance))
        else {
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
    ) -> std::collections::BTreeSet<(HostId, ProjectId)> {
        if core.daemon_enabled() {
            return super::grouping::conversation_groups(core)
                .into_iter()
                .filter_map(|(member, identity)| (&identity.key == group).then_some(member))
                .collect();
        }
        self.lists
            .inbox
            .iter()
            .chain(self.lists.history.iter().flat_map(|age| age.rows.iter()))
            .filter(|row| &row.group == group)
            .map(|row| (row.host.clone(), row.project.clone()))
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
        host_id: &HostId,
        instance: HostInstance,
        pane: ThreadPane,
        viewport: aqua_ui::collection_runtime::CollectionViewport,
        visible_projects: &[(HostId, ProjectId)],
    ) {
        if self.host.as_ref() != Some(host_id)
            || self.host_instance != Some(instance)
            || core.host_if_instance(host_id, instance).is_none()
        {
            return;
        }
        self.thread_viewports.report(
            pane,
            PaneDistances {
                viewport_height: viewport.viewport_height,
                above: viewport.distance_from_start,
                below: viewport.distance_from_end,
            },
        );
        Self::load_visible_projects(core, visible_projects);
        for (id, project) in self.lists.merged_projects() {
            if let Some(host) = core.host_mut(&id)
                && !host.repository_checked(&project)
            {
                host.load_repository(&project, false);
            }
        }
        self.page_at_viewport(core, false);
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
        let history = if face == super::faces::Face::Settled || self.history_open {
            HistoryPane::Open
        } else if self.lists.has_working_history(host) {
            HistoryPane::Closed
        } else {
            HistoryPane::Empty
        };
        let state = PageState {
            load,
            at_latest: page.at_latest(),
            has_older: page.has_older(),
            history,
        };
        let shown = match face {
            super::faces::Face::Working => ThreadPane::Inbox,
            super::faces::Face::Settled => ThreadPane::Settled,
        };
        self.thread_viewports.direction_on(shown, state)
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

    pub fn toggle_history(&mut self, core: &mut Core) {
        self.history_motion = Some((core.clock().now(), self.history_fraction));
        self.history_open = !self.history_open;
        if !self.history_open {
            self.thread_viewports.forget(ThreadPane::History);
        }
        if !self.history_open
            && let Some(host) = self
                .host
                .as_ref()
                .zip(self.host_instance)
                .and_then(|(id, instance)| core.host_mut_if_instance(id, instance))
            && !host.thread_page(false).at_latest()
        {
            host.load_threads(false, ThreadPageDirection::Latest);
        }
    }

    pub fn history_visible(&self) -> bool {
        self.history_open || self.history_motion.is_some()
    }

    fn advance_history(&mut self, now: web_time::Instant, reduced_motion: bool) -> bool {
        let Some((started, from)) = self.history_motion else {
            return false;
        };
        let (fraction, finished) = super::geometry::history_fraction(
            self.history_open,
            from,
            now.saturating_duration_since(started).as_secs_f64(),
            reduced_motion,
        );
        self.history_fraction = fraction;
        if finished {
            self.history_motion = None;
        }
        !finished
    }

    pub fn advance_motion(&mut self, now: web_time::Instant, reduced_motion: bool) -> bool {
        let history = self.history_motion.is_some();
        self.advance_history(now, reduced_motion);
        self.thread_turn = self.thread_turn.advance(now, reduced_motion);
        let turning = matches!(self.thread_turn, super::faces::Turn::Settle { .. });
        let live = history || turning || self.rail_motion.animating(now);
        std::mem::replace(&mut self.motion_live, live) || live
    }

    pub fn next_tick(&self) -> Option<Timestamp> {
        self.lists.next_tick
    }

    fn load_visible_projects(core: &mut Core, projects: &[(HostId, ProjectId)]) {
        for (id, project) in projects {
            if let Some(host) = core.host_mut(id) {
                host.load_repository(project, false);
                host.load_project_icon(project);
            }
        }
    }

    pub(crate) fn retry_project_icons(&self, core: &mut Core) {
        if let Some(host) = self
            .host
            .as_ref()
            .zip(self.host_instance)
            .and_then(|(id, instance)| core.host_mut_if_instance(id, instance))
        {
            host.retry_project_icons();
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
        let query = self.search.borrow().text().trim().to_owned();
        match &self.text_results {
            TextResults::Searching(searched) if *searched == query => TextSearchStatus::Searching,
            TextResults::Failed {
                query: searched,
                cause,
            } if *searched == query => TextSearchStatus::Failed(cause),
            TextResults::Idle
            | TextResults::Searching(_)
            | TextResults::Found(_)
            | TextResults::Failed { .. } => TextSearchStatus::Idle,
        }
    }

    pub fn text_search_gap(&self) -> Option<SearchGap> {
        let query = self.search.borrow().text().trim().to_owned();
        match &self.text_results {
            TextResults::Found(found) if found.query == query => found.gap,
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
