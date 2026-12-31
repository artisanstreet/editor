use std::{cell::RefCell, collections::HashMap, num::NonZeroUsize, rc::Rc};

use artisan_api::{EngineCommand, EngineId, GlobalPrompt};
use serde_json::Value;

use editor_core::delivery::OwnedDelivery;
use editor_core::{
    Core, HostId, HostInstance, Problem, Screen, SettingsPage, ThreadPageDirection, runtime,
};
use editor_ui::text::editor::{Editor, Mode};

use super::archive::{ArchiveForm, ArchiveRequest};
use super::engines::{EngineRequest, EnginesForm};
use super::extensions::{ExtensionsForm, MutationRequest};
use super::memory::{MemoryForm, MemoryKey, MemoryResult, Operation, Ticket};
use super::preferences::{
    SaveSettingError, SettingFailure, SettingKey, SettingRequest, SettingWrites,
};
use super::prompt::{PromptForm, PromptRequest};

struct HostCompletion {
    host: HostId,
    instance: HostInstance,
    result: Completion,
}

impl HostCompletion {
    fn replicate(&self, core: &mut Core) {
        let machine = &self.host.0;
        match &self.result {
            Completion::Setting(request, Ok(_)) => {
                core.account_mut()
                    .publish_host_preferences(machine, |values| {
                        values.record(request.target.key, &request.value);
                    });
            }
            Completion::Mcp(request, Ok(())) => {
                core.account_mut()
                    .publish_host_preferences(machine, |values| {
                        values.change_server(&request.mutation);
                    });
            }
            Completion::Skill {
                result: Ok(catalog),
                ..
            } => {
                core.account_mut()
                    .publish_host_preferences(machine, |values| values.remember_skills(catalog));
            }
            Completion::Prompt(_, Ok(prompt)) => {
                core.account_mut()
                    .publish_host_preferences(machine, |values| {
                        values.record("global_prompt", &Value::String(prompt.text.clone()));
                    });
            }
            Completion::Installed(engine, _, Ok(())) => {
                if core.host(&self.host).is_some_and(|host| {
                    artisan_api::switch_decl(engine.enabled_setting())
                        .switch(host.setting(engine.enabled_setting()))
                        .on()
                }) {
                    core.account_mut()
                        .publish_host_preferences(machine, |values| {
                            values.record(engine.enabled_setting(), &Value::Bool(true));
                        });
                }
            }
            Completion::Daemon(..)
            | Completion::Archive(..)
            | Completion::Memory(..)
            | Completion::Installed(_, _, Err(_))
            | Completion::Engine(..)
            | Completion::McpSignOut(..)
            | Completion::Setting(_, Err(_))
            | Completion::Mcp(_, Err(_))
            | Completion::Skill { result: Err(_), .. }
            | Completion::Prompt(_, Err(_)) => {}
        }
    }
}

enum Completion {
    Daemon(u64, Result<artisan_api::daemon::control::Report, Problem>),
    Setting(
        SettingRequest,
        Result<editor_core::client::SettingAck, SaveSettingError>,
    ),
    Archive(ArchiveRequest, Result<(), Problem>),
    Mcp(Box<MutationRequest>, Result<(), Problem>),
    Engine(EngineRequest, Result<(), Problem>),
    Installed(EngineId, EngineRequest, Result<(), Problem>),
    Prompt(PromptRequest, Result<GlobalPrompt, Problem>),
    Memory(Ticket, MemoryResult),
    McpSignOut(String, Result<(), Problem>),
    Skill {
        skill: String,
        mark: editor_core::CatalogMark,
        result: Result<Vec<artisan_api::CatalogSkill>, Problem>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gear {
    Computer(String),
    Mcp(artisan_api::McpServer),
    Skill(String),
    Memory(MemoryKey),
    Browser(artisan_api::BrowserId),
    Account(EngineId),
    PooledAccount(EngineId, artisan_api::AccountId),
}

impl Gear {
    #[must_use]
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Computer(id) => format!("settings-gear-computer-{id}"),
            Self::Mcp(server) => format!("settings-gear-mcp-{}", server.name),
            Self::Skill(id) => format!("settings-gear-skill-{id}"),
            Self::Memory(key) => match &key.scope {
                artisan_api::MemoryScope::Global => format!("settings-gear-memory-{}", key.name),
                artisan_api::MemoryScope::Project { project } => {
                    format!("settings-gear-memory-{project}-{}", key.name)
                }
            },
            Self::Browser(id) => format!("settings-gear-browser-{id}"),
            Self::Account(engine) => format!("settings-gear-account-{engine}"),
            Self::PooledAccount(engine, account) => {
                format!("settings-gear-account-{engine}-{account}")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Menu {
    Version,
    Font,
    #[cfg(not(target_arch = "wasm32"))]
    Speech,
    #[cfg(not(target_arch = "wasm32"))]
    Microphone,
    Streaming,
    Desktop,
    Motion,
    Artwork,
    Subagents,
    ModelOptions,
    Retention,
    Zoom,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OpenMenus(std::collections::BTreeSet<Menu>);

impl OpenMenus {
    pub(crate) fn report(&mut self, menu: Menu, open: bool) {
        if open {
            self.0.insert(menu);
        } else {
            self.0.remove(&menu);
        }
    }
}

pub struct SettingsController {
    pub(super) daemon: super::daemon::Form,
    pub(crate) reported_prompt_dirty: bool,
    pub(crate) reported_menus: OpenMenus,
    pub mcp_editors: Vec<Rc<RefCell<Editor>>>,
    pub subagent_select: Rc<RefCell<editor_ui::select::SelectState<artisan_api::SubagentLimit>>>,
    pub retention_select: Rc<RefCell<editor_ui::select::SelectState<Option<u32>>>>,
    pub font_select: Rc<RefCell<editor_ui::select::SelectState<&'static str>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) microphone: super::microphone::Microphone,
    #[cfg(not(target_arch = "wasm32"))]
    pub speech_select: Rc<RefCell<editor_ui::select::SelectState<editor_speech::Language>>>,
    pub desktops: super::desktops::Controls,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) computer: super::desktops::computer::Computer,
    pub streaming_select: Rc<RefCell<editor_ui::select::SelectState<&'static str>>>,
    pub motion_select: Rc<RefCell<editor_ui::select::SelectState<Option<bool>>>>,
    pub(crate) browser_icons: super::browser_view::Icons,
    pub artwork_thumbnails: HashMap<editor_core::Artwork, aqua_core::ImageRef>,
    pub artwork_select: Rc<RefCell<editor_ui::select::SelectState<editor_core::DisplayedArtwork>>>,
    pub zoom_select: Rc<RefCell<editor_ui::select::SelectState<u32>>>,
    version_selects:
        std::collections::BTreeMap<EngineId, Rc<RefCell<editor_ui::select::SelectState<String>>>>,
    pub(crate) expanded:
        std::collections::HashSet<(SettingsPage, Option<std::borrow::Cow<'static, str>>)>,
    searched: String,
    pub(crate) gear: Option<Gear>,
    pub(crate) renaming: Option<super::computers_view::Renaming>,
    pub(crate) management: super::management::Form,
    pub sign_in: super::sign_in::SignInForm,
    pub(crate) archive: ArchiveForm,
    pub engines: EnginesForm,
    pub extensions: ExtensionsForm,
    pub prompt: PromptForm,
    pub prompt_editor: Rc<RefCell<Editor>>,
    pub(crate) memory: MemoryForm,
    pub(crate) model_options: Option<super::model_options::Form>,
    pub(crate) memory_description: Rc<RefCell<Editor>>,
    pub(crate) memory_body: Rc<RefCell<Editor>>,
    pub(crate) search_editor: Rc<RefCell<Editor>>,
    pub scroll_edges: editor_ui::scroll_edge::ScrollEdges,
    pub navigation_edges: editor_ui::scroll_edge::ScrollEdges,
    pub prompt_edges: editor_ui::scroll_edge::ScrollEdges,
    pub list_edges: editor_ui::scroll_edge::ScrollEdges,
    pub(crate) open_licence: Option<usize>,
    pub(crate) diagnostics_result: Option<Result<(), Problem>>,
    pub(crate) skill_pending: std::collections::HashSet<String>,
    pub(crate) skill_error: Option<Problem>,
    pub(crate) mapping: super::desktops::Mapping,
    pub(crate) editor_setting_error: Option<Problem>,
    parked_prompts: HashMap<String, (PromptForm, String)>,
    setting_writes: SettingWrites,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) downloads: super::downloads::Downloads,
    completion: OwnedDelivery<HostCompletion>,
    tasks: Vec<runtime::AbortOnDropHandle<()>>,
    active_instance: Option<HostInstance>,
    unsynced: bool,
    pub display_rate: super::display::DisplayRate,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) speech: super::speech_view::SpeechCache,
}

impl Default for SettingsController {
    fn default() -> Self {
        let completion = OwnedDelivery::new(
            NonZeroUsize::new(64).expect("invariant: the settings delivery capacity is non-zero"),
        );
        Self {
            daemon: super::daemon::Form::default(),
            reported_prompt_dirty: false,
            reported_menus: OpenMenus::default(),
            mcp_editors: (0..6)
                .map(|_| Rc::new(RefCell::new(Editor::new("", Mode::SingleLine))))
                .collect(),
            subagent_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            retention_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            font_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            #[cfg(not(target_arch = "wasm32"))]
            microphone: super::microphone::Microphone::new(completion.mailbox().sender()),
            #[cfg(not(target_arch = "wasm32"))]
            speech_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            desktops: super::desktops::Controls::default(),
            #[cfg(not(target_arch = "wasm32"))]
            computer: super::desktops::computer::Computer::new(completion.mailbox().sender()),
            streaming_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            motion_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            browser_icons: super::browser_view::Icons::default(),
            artwork_thumbnails: HashMap::new(),
            artwork_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            zoom_select: Rc::new(RefCell::new(editor_ui::select::SelectState::new(
                web_time::Instant::now(),
            ))),
            version_selects: EngineId::ALL
                .into_iter()
                .map(|engine| {
                    let state = editor_ui::select::SelectState::new(web_time::Instant::now());
                    (engine, Rc::new(RefCell::new(state)))
                })
                .collect(),
            expanded: std::collections::HashSet::new(),
            searched: String::new(),
            gear: None,
            renaming: None,
            management: super::management::Form::default(),
            sign_in: super::sign_in::SignInForm::default(),
            archive: ArchiveForm::default(),
            engines: EnginesForm::default(),
            extensions: ExtensionsForm::default(),
            prompt: PromptForm::default(),
            prompt_editor: Rc::new(RefCell::new(Editor::new("", Mode::Source))),
            memory: MemoryForm::default(),
            model_options: None,
            memory_description: Rc::new(RefCell::new(Editor::new("", Mode::SingleLine))),
            memory_body: Rc::new(RefCell::new(Editor::new("", Mode::Source))),
            search_editor: Rc::new(RefCell::new(
                Editor::new("", Mode::SingleLine).clearing_on_escape(),
            )),
            scroll_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            navigation_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            prompt_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            list_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            open_licence: None,
            diagnostics_result: None,
            skill_pending: std::collections::HashSet::new(),
            skill_error: None,
            mapping: super::desktops::Mapping::Idle,
            editor_setting_error: None,
            parked_prompts: HashMap::new(),
            setting_writes: SettingWrites::default(),
            #[cfg(not(target_arch = "wasm32"))]
            downloads: super::downloads::Downloads::new(completion.mailbox().sender()),
            completion,
            tasks: Vec::new(),
            active_instance: None,
            unsynced: false,
            display_rate: super::display::DisplayRate::Unknown,
            #[cfg(not(target_arch = "wasm32"))]
            speech: super::speech_view::SpeechCache::default(),
        }
    }
}

impl SettingsController {
    pub fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        self.completion.mailbox()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn check_computer(&mut self, core: &Core) {
        self.computer.onboard(core.this_computer());
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn leave_computer(&mut self) {
        self.computer.leave();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn computer_awaits_setup(&self) -> bool {
        self.computer.awaits_setup()
    }

    pub(crate) fn version_select(
        &self,
        engine: EngineId,
    ) -> Rc<RefCell<editor_ui::select::SelectState<String>>> {
        let select = self
            .version_selects
            .get(&engine)
            .expect("invariant: every engine has a version select");
        Rc::clone(select)
    }

    pub(crate) fn open_version_select(&self) -> Option<EngineId> {
        self.version_selects
            .iter()
            .find(|(_, select)| select.borrow().is_open())
            .map(|(engine, _)| *engine)
    }

    pub(crate) fn search_query(&self) -> String {
        self.search_editor.borrow().text().trim().to_owned()
    }

    #[must_use]
    pub fn searching(&self) -> bool {
        !self.search_editor.borrow().text().trim().is_empty()
    }

    #[must_use]
    pub fn shows(&self, core: &Core, page: SettingsPage) -> bool {
        match core.screen() {
            Screen::Settings(open) => *open == page || self.searching(),
            Screen::Home
            | Screen::Thread { .. }
            | Screen::NewThread { .. }
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => false,
        }
    }

    pub(crate) fn search_changed(&mut self, core: &mut Core) {
        let query = self.search_query();
        if self.searched != query {
            self.searched = query;
            self.expanded.clear();
            self.sync(core);
        }
    }

    #[must_use]
    pub fn account_field(&self) -> Option<Rc<RefCell<Editor>>> {
        self.management.field.clone()
    }

    pub fn clear_search(&self) -> bool {
        let mut search = self.search_editor.borrow_mut();
        if search.text().is_empty() {
            return false;
        }
        search.set_text("");
        true
    }

    pub fn advance_select_edges(
        &self,
        ui: &mut aqua::UiApp,
        theme: &editor_ui::theme::ArtisanTheme,
        reduced: bool,
        now: web_time::Instant,
    ) -> bool {
        self.reported_menus.0.iter().any(|menu| match menu {
            Menu::ModelOptions => self
                .model_options
                .as_ref()
                .and_then(super::model_options::Form::active_select)
                .is_some_and(|(_, select)| select.borrow().advance_edges(ui, theme, reduced, now)),
            Menu::Version => self
                .version_selects
                .values()
                .any(|select| select.borrow().advance_edges(ui, theme, reduced, now)),
            Menu::Font => self
                .font_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            Menu::Desktop => self.desktops.advance_edges(ui, theme, reduced, now),
            Menu::Streaming => self
                .streaming_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            #[cfg(not(target_arch = "wasm32"))]
            Menu::Microphone => self
                .microphone
                .select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            #[cfg(not(target_arch = "wasm32"))]
            Menu::Speech => self
                .speech_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            Menu::Motion => self
                .motion_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            Menu::Artwork => self
                .artwork_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            Menu::Subagents => self
                .subagent_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            Menu::Retention => self
                .retention_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
            Menu::Zoom => self
                .zoom_select
                .borrow()
                .advance_edges(ui, theme, reduced, now),
        })
    }

    pub fn sync_editors(&self, ui: &mut aqua::UiApp) {
        let mut editors = vec![
            ("settings-search".to_owned(), Rc::clone(&self.search_editor)),
            ("sign-in-email".to_owned(), Rc::clone(&self.sign_in.email)),
            (
                "sign-in-second-factor".to_owned(),
                Rc::clone(&self.sign_in.second_factor),
            ),
            (
                "settings-global-prompt-editor".to_owned(),
                Rc::clone(&self.prompt_editor),
            ),
            (
                "settings-memory-description".to_owned(),
                Rc::clone(&self.memory_description),
            ),
            (
                "settings-memory-body".to_owned(),
                Rc::clone(&self.memory_body),
            ),
        ];
        if let Some(form) = &self.model_options {
            editors.extend(form.editors());
        }
        editors.extend(
            self.management
                .field
                .iter()
                .map(|field| ("account-field".to_owned(), Rc::clone(field))),
        );
        editors.extend(
            self.mcp_editors
                .iter()
                .enumerate()
                .map(|(index, editor)| (format!("settings-mcp-field-{index}"), Rc::clone(editor))),
        );
        editors.extend(self.engines.login_codes.iter().map(|(engine, editor)| {
            (
                format!("settings-engine-login-code-{engine}"),
                Rc::clone(editor),
            )
        }));
        editors.extend(
            self.engines
                .api_key()
                .into_iter()
                .map(|editor| ("settings-codex-api-key".to_owned(), Rc::clone(editor))),
        );
        editors.extend(self.daemon.editor());
        for (key, editor) in editors {
            let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
            if let Some(node) = ui.tree().sole_node_with_key(hash) {
                editor_ui::text::mount::EditorController::from_shared(editor, |_| {})
                    .sync(ui.tree_mut(), node);
            }
        }
    }

    fn sync_instance(&mut self, core: &Core) {
        let instance = core.active_host().map(editor_core::HostData::instance);
        if self.active_instance != instance {
            self.active_instance = instance;
            self.park_prompt();
            self.engines.sync_host(None);
            self.skill_pending.clear();
            self.skill_error = None;
            self.archive.sync(None);
            self.prompt.sync_host(None);
            self.prompt_editor.borrow_mut().set_text("");
            self.memory.sync_host(None);
            self.model_options = None;
        }
    }

    fn sync_model_options(&mut self, core: &mut Core, host: Option<&HostId>) {
        if matches!(
            core.screen(),
            Screen::Settings(SettingsPage::Section(
                editor_core::SettingsSection::ModelOptions
            ))
        ) {
            if let Some(form) = &mut self.model_options
                && let Some(host) = host.and_then(|id| core.host_mut(id))
            {
                form.sync_catalog(host);
            }
        } else {
            self.model_options = None;
            self.reported_menus.report(Menu::ModelOptions, false);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one pass that starts the loads every settings page needs"
    )]
    pub fn sync(&mut self, core: &mut Core) {
        self.unsynced = false;
        if !self.shows(core, SettingsPage::RemoteDesktops)
            || core.settings().preferences().remote_desktops.keyboard
                != artisan_api::desktop::LayoutKeys::Custom
        {
            self.mapping = super::desktops::Mapping::Idle;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let shown = self.shows(core, SettingsPage::RemoteDesktops);
            self.computer.show(shown, core.this_computer());
        }
        self.daemon.sync(core);
        let account_shown = self.shows(core, SettingsPage::Account);
        self.management.sync(core, account_shown);
        #[cfg(not(target_arch = "wasm32"))]
        self.sync_speech(core);
        self.sync_instance(core);
        let host = core.active_host().map(|host| host.id.clone());
        self.sync_model_options(core, host.as_ref());
        let host_name = host.as_ref().map(|host| host.0.clone());
        if self.prompt.host != host_name {
            self.park_prompt();
        }
        self.engines.sync_host(host_name.clone());
        self.sync_mcp_form(
            core.active_host()
                .map(|host| (host.id.0.clone(), host.instance())),
        );
        let page = match core.screen() {
            Screen::Settings(page) => *page,
            Screen::Home
            | Screen::Thread { .. }
            | Screen::NewThread { .. }
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => {
                self.engines.adding = None;
                self.clear_search();
                return;
            }
        };
        if !self.prompt.pending
            && let Some(host) = host.as_ref().and_then(|id| core.host_mut(id))
        {
            host.load_prompt(false);
        }
        let searching = self.searching();
        if !searching
            && self
                .engines
                .adding
                .as_ref()
                .is_some_and(|adding| page.parent() != SettingsPage::Engine(adding.engine()))
        {
            self.engines.adding = None;
        }
        let shown_engines: Vec<EngineId> = EngineId::ALL
            .into_iter()
            .filter(|engine| searching || page.parent() == SettingsPage::Engine(*engine))
            .collect();
        if !shown_engines.is_empty() {
            for engine in shown_engines {
                self.engines.prepare(engine);
            }
            if let Some(host) = host.as_ref().and_then(|id| core.host_mut(id)) {
                host.load_engine_models();
            }
        }
        if page.parent() == SettingsPage::Threads || searching {
            self.sync_archive(core, host.as_ref());
        }
        if page == SettingsPage::Memory || searching {
            self.memory.sync_host(host_name.clone());
            if let Some(work) = self.memory.list() {
                self.run_memory(core, work);
            }
        }
        if (searching
            || matches!(
                page,
                SettingsPage::Extensions
                    | SettingsPage::Section(editor_core::SettingsSection::Skills)
            ))
            && let Some(host) = host.as_ref().and_then(|id| core.host_mut(id))
        {
            host.load_skill_catalog(false);
        }
        if page != SettingsPage::GlobalPrompt && !searching {
            return;
        }
        if self.prompt.sync_host(host_name.clone()) {
            match host_name.and_then(|name| self.parked_prompts.remove(&name)) {
                Some((form, text)) => {
                    self.prompt = form;
                    self.prompt_editor.borrow_mut().set_text(&text);
                }
                None => self.prompt_editor.borrow_mut().set_text(""),
            }
        }
        if let Some(prompt) = host
            .as_ref()
            .and_then(|id| core.host(id))
            .and_then(|host| host.global_prompt.as_ref())
        {
            let current_text = self.prompt_editor.borrow().text().to_owned();
            if let Some(text) = self.prompt.load(prompt, &current_text, false) {
                self.prompt_editor.borrow_mut().set_text(&text);
            }
        }
        self.reported_prompt_dirty = self.prompt_editor.borrow().text() != self.prompt.saved;
    }

    fn sync_archive(&mut self, core: &mut Core, host: Option<&HostId>) {
        self.archive.sync(host.and_then(|id| core.host(id)));
        if let Some(host) = host.and_then(|id| core.host_mut(id)) {
            let projects: std::collections::BTreeSet<_> = self
                .archive
                .ids
                .iter()
                .filter_map(|id| host.threads.get(id).map(|thread| thread.project_id.clone()))
                .collect();
            for project in projects {
                host.load_project_icon(&project);
            }
            let page = host.thread_page(true);
            if !page.is_loaded() && !page.is_loading() {
                host.load_threads(true, ThreadPageDirection::Latest);
            }
        }
    }

    fn park_prompt(&mut self) {
        let Some(host) = self.prompt.host.clone() else {
            return;
        };
        self.parked_prompts.remove(&host);
        let text = self.prompt_editor.borrow().text().to_owned();
        if !self.prompt.loaded || text == self.prompt.saved {
            return;
        }
        let mut form = self.prompt.clone();
        form.park();
        self.parked_prompts.insert(host, (form, text));
    }

    pub(crate) fn set_editor_setting(&mut self, core: &mut Core, key: &'static str, value: Value) {
        match core.set_setting(key, value) {
            Ok(()) => self.editor_setting_error = None,
            Err(error) => {
                let problem = Problem::caused_by("Couldn't save this setting.", &error);
                tracing::error!(key, error = ?problem.detail(), "saving an Editor setting");
                self.editor_setting_error = Some(problem);
            }
        }
    }

    pub(crate) fn reload_editor_settings(&mut self, core: &mut Core) {
        self.editor_setting_error = None;
        core.reload_settings();
    }

    pub fn finish_events(&mut self, core: &mut Core) {
        if self.unsynced {
            self.sync(core);
        }
    }

    pub fn finish_setup_events(&mut self, core: &mut Core) {
        if !self.unsynced {
            return;
        }
        let instance = self.active_instance;
        let adding = self.engines.adding.take();
        self.sync(core);
        if instance == self.active_instance {
            self.engines.adding = adding;
        }
    }

    pub fn core_event(&mut self, core: &Core, event: &editor_core::CoreEvent) {
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(
            event,
            editor_core::CoreEvent::SettingsChanged | editor_core::CoreEvent::AccessChanged
        ) && core.account().setup_complete()
        {
            self.restore_speech(core);
        }
        if matches!(event, editor_core::CoreEvent::SettingsChanged)
            && let editor_core::SettingsSave::Failed(failure) = core.settings_save()
        {
            let problem = Problem::caused_by("Couldn't save your settings.", &**failure);
            tracing::error!(error = ?problem.detail(), "saving an Editor setting");
            self.editor_setting_error = Some(problem);
        }
        if matches!(event, editor_core::CoreEvent::ScreenChanged) {
            self.engines.errors.clear();
        }
        match event {
            editor_core::CoreEvent::Host { event, .. } => self.host_event(event),
            editor_core::CoreEvent::HostsChanged | editor_core::CoreEvent::ScreenChanged => {
                self.archive.invalidate();
                self.memory.invalidate();
                self.unsynced = true;
            }
            editor_core::CoreEvent::SettingsChanged
            | editor_core::CoreEvent::AccessChanged
            | editor_core::CoreEvent::McpSignInChanged
            | editor_core::CoreEvent::Account(_) => self.unsynced = true,
            editor_core::CoreEvent::OpenUrl(_) => {}
        }
    }

    fn host_event(&mut self, event: &editor_core::HostEvent) {
        use editor_core::{HostEvent, ThreadChange};
        match event {
            HostEvent::Reset | HostEvent::Changed(_) => {
                self.archive.invalidate();
                self.memory.invalidate();
                self.unsynced = true;
            }
            HostEvent::ThreadChanged { change, .. } => match change {
                ThreadChange::Presence
                | ThreadChange::Title
                | ThreadChange::Project
                | ThreadChange::Archived
                | ThreadChange::Lineage => {
                    self.archive.invalidate();
                    self.memory.invalidate();
                    self.unsynced = true;
                }
                ThreadChange::Activity | ThreadChange::Run => {
                    self.memory.invalidate();
                    self.unsynced = true;
                }
                ThreadChange::Config
                | ThreadChange::Reading
                | ThreadChange::Parked
                | ThreadChange::Queued
                | ThreadChange::BackgroundWork
                | ThreadChange::Usage
                | ThreadChange::Waiting
                | ThreadChange::Tools
                | ThreadChange::Suggestion
                | ThreadChange::Sending
                | ThreadChange::Editing => {}
            },
            HostEvent::EngineInstall { .. } => self.unsynced = true,
            HostEvent::Item(_)
            | HostEvent::Live { .. }
            | HostEvent::ThreadSummaryChanged { .. }
            | HostEvent::ImagesChanged
            | HostEvent::WslDistro { .. }
            | HostEvent::EditorCall { .. } => {}
        }
    }

    fn memory_host(&self, core: &Core) -> bool {
        core.active_host().map(editor_core::HostData::instance) == self.active_instance
            && core.active_host().map(|host| host.id.0.as_str()) == self.memory.host()
    }

    pub(crate) fn open_memory(&mut self, core: &Core, key: MemoryKey) {
        if !self.memory_host(core) {
            return;
        }
        if let Some(work) = self.memory.open(key) {
            self.memory_description.borrow_mut().set_text("");
            self.memory_body.borrow_mut().set_text("");
            self.run_memory(core, work);
        }
    }

    pub(crate) fn save_memory(&mut self, core: &Core) {
        if !self.memory_host(core) {
            return;
        }
        let description = self.memory_description.borrow().text().to_owned();
        let body = self.memory_body.borrow().text().to_owned();
        if let Some(work) = self.memory.save(&description, &body) {
            self.run_memory(core, work);
        }
    }

    pub(crate) fn forget_memory(&mut self, core: &Core, key: MemoryKey) {
        if !self.memory_host(core) {
            return;
        }
        if let Some(work) = self.memory.forget(key) {
            self.run_memory(core, work);
        }
    }

    fn complete_memory(&mut self, ticket: &Ticket, result: MemoryResult) {
        if let Some(memory) = self.memory.complete(ticket, result) {
            self.memory_description
                .borrow_mut()
                .set_text(&memory.summary.description);
            self.memory_body.borrow_mut().set_text(&memory.body);
        }
        self.unsynced |= matches!(self.memory.listing, super::memory::Listing::Stale);
    }

    pub(crate) fn reload_memories(&mut self, core: &Core) {
        if !self.memory_host(core) {
            return;
        }
        self.memory.invalidate();
        if let Some(work) = self.memory.list() {
            self.run_memory(core, work);
        }
    }

    fn run_memory(&mut self, core: &Core, (ticket, operation): (Ticket, Operation)) {
        let Some(host) = core.host(&HostId(ticket.host.clone())) else {
            return;
        };
        let client = host.client.clone();
        let instance = host.instance();
        let id = host.id.clone();
        let sender = self.completion.sender();
        let failed = |headline: &'static str| {
            move |error: editor_core::client::CallError| Problem::calling_forge(headline, &error)
        };
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = match operation {
                        Operation::List => MemoryResult::Listed(
                            client
                                .memories()
                                .await
                                .map_err(failed("Couldn't read the memories.")),
                        ),
                        Operation::Read(key) => {
                            let read = client
                                .memory(&key.scope, &key.name)
                                .await
                                .map_err(failed("Couldn't open the memory."));
                            MemoryResult::Read(key, read)
                        }
                        Operation::Revise(key, revision) => {
                            let revised = client
                                .revise_memory(&key.scope, &key.name, &revision)
                                .await
                                .map_err(failed("Couldn't save the memory."));
                            MemoryResult::Revised(key, revised)
                        }
                        Operation::Forget(key) => {
                            let forgot = client
                                .forget_memory(&key.scope, &key.name)
                                .await
                                .map_err(failed("Couldn't delete the memory."));
                            MemoryResult::Forgot(key, forgot)
                        }
                    };
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::Memory(ticket, result),
                        })
                        .await;
                },
            )));
    }

    pub(crate) fn unarchive(&mut self, core: &mut Core, thread: artisan_api::ThreadId) {
        if core.active_host().map(editor_core::HostData::instance) != self.active_instance
            || core.active_host().map(|host| &host.id.0) != self.archive.host.as_ref()
        {
            return;
        }
        let Some(request) = self.archive.begin(thread) else {
            return;
        };
        let Some(host) = core.host_mut(&HostId(request.host.clone())) else {
            return;
        };
        let instance = host.instance();
        let id = host.id.clone();
        let thread = request.thread.clone();
        let sender = self.completion.sender();
        host.edit_thread(
            &thread,
            editor_core::ThreadEdit::Unarchive,
            Box::new(move |result| {
                Box::pin(async move {
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::Archive(
                                request,
                                result.map_err(|error| error.problem()),
                            ),
                        })
                        .await;
                })
            }),
        );
    }

    pub fn set_host_setting_for(
        &mut self,
        core: &mut Core,
        id: HostId,
        instance: HostInstance,
        key: &'static str,
        value: Value,
    ) {
        let Some(host) = core.host_mut_if_instance(&id, instance) else {
            return;
        };
        let client = host.client.clone();
        let target = SettingKey {
            host: id,
            instance,
            key,
        };
        if let Some(request) = self.setting_writes.begin(host, target, value) {
            self.send_setting(client, request);
        }
    }

    pub(crate) fn setting_failures(
        &self,
        host: &editor_core::HostData,
    ) -> Vec<(SettingKey, SettingFailure)> {
        self.setting_writes.failures_for(&host.id, host.instance())
    }

    pub(crate) fn retry_setting(&mut self, core: &mut Core, target: SettingKey) {
        if let Some(failure) = self.setting_writes.failure(&target).cloned() {
            self.set_host_setting_for(
                core,
                target.host,
                target.instance,
                target.key,
                failure.value,
            );
        }
    }

    pub(crate) fn dismiss_setting_failure(&mut self, target: &SettingKey) {
        self.setting_writes.dismiss(target);
    }

    pub fn manage_daemon(
        &mut self,
        host: &editor_core::HostData,
        command: artisan_api::daemon::control::Manage,
    ) {
        let client = host.client.clone();
        let id = host.id.clone();
        let instance = host.instance();
        let generation = self.daemon.begin();
        let sender = self.completion.sender();
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = client
                        .manage_daemon(&command)
                        .await
                        .map_err(|error| Problem::calling_forge("Couldn’t update Daemon", &error));
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::Daemon(generation, result),
                        })
                        .await;
                },
            )));
    }

    fn send_setting(&mut self, client: editor_core::ForgeClient, request: SettingRequest) {
        let sender = self.completion.sender();
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = client
                        .set_setting(request.target.key, &request.value)
                        .await
                        .map_err(|source| SaveSettingError::Send {
                            host: request.target.host.clone(),
                            key: request.target.key,
                            source,
                        });
                    sender
                        .offer(HostCompletion {
                            host: request.target.host.clone(),
                            instance: request.target.instance,
                            result: Completion::Setting(request, result),
                        })
                        .await;
                },
            )));
    }

    fn sync_mcp_form(&mut self, host: Option<(String, HostInstance)>) {
        self.read_mcp_fields();
        if self.extensions.sync_host(host) {
            self.show_mcp_fields();
        }
        self.lock_mcp_fields();
    }

    pub fn open_mcp(&mut self, previous: Option<artisan_api::McpServer>) {
        self.extensions.open(previous);
        self.show_mcp_fields();
        self.lock_mcp_fields();
    }

    fn show_mcp_fields(&self) {
        let fields = &self.extensions.fields;
        for (editor, text) in self.mcp_editors.iter().zip([
            &fields.name,
            &fields.command,
            &fields.args,
            &fields.url,
            &fields.env,
            &fields.headers,
        ]) {
            editor.borrow_mut().set_text(text);
        }
    }

    fn lock_mcp_fields(&self) {
        for editor in &self.mcp_editors {
            editor.borrow_mut().set_disabled(self.extensions.saving);
        }
    }

    pub fn cancel_mcp(&mut self) {
        self.extensions.cancel();
        self.lock_mcp_fields();
    }

    pub fn save_mcp(&mut self, core: &Core) {
        self.read_mcp_fields();
        if !self.active_form_host(core) {
            return;
        }
        if let Some(request) = self.extensions.save() {
            self.mutate_mcp(core, request);
        }
        self.lock_mcp_fields();
    }

    fn read_mcp_fields(&mut self) {
        if self.extensions.saving || self.extensions.editing.is_none() {
            return;
        }
        let fields = &mut self.extensions.fields;
        for (field, editor) in [
            &mut fields.name,
            &mut fields.command,
            &mut fields.args,
            &mut fields.url,
            &mut fields.env,
            &mut fields.headers,
        ]
        .into_iter()
        .zip(&self.mcp_editors)
        {
            editor.borrow().text().clone_into(field);
        }
    }

    pub(crate) fn toggle_skill(
        &mut self,
        core: &Core,
        instance: HostInstance,
        skill: String,
        enabled: bool,
    ) {
        let Some(host) = core
            .active_host()
            .filter(|host| host.instance() == instance && self.active_instance == Some(instance))
        else {
            return;
        };
        if !self.skill_pending.insert(skill.clone()) {
            return;
        }
        self.skill_error = None;
        let client = host.client.clone();
        let id = host.id.clone();
        let mark = host.catalog_mark();
        let sender = self.completion.sender();
        let action = if enabled {
            artisan_api::SkillAction::Enable
        } else {
            artisan_api::SkillAction::Disable
        };
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = client.skill_action(&skill, action).await.map_err(|error| {
                        Problem::calling_forge(
                            &format!("Couldn't {} the skill.", action.as_str()),
                            &error,
                        )
                    });
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::Skill {
                                skill,
                                mark,
                                result,
                            },
                        })
                        .await;
                },
            )));
    }

    pub(crate) fn toggle_mcp(
        &mut self,
        core: &Core,
        instance: HostInstance,
        previous: artisan_api::McpServer,
        enabled: bool,
    ) {
        if self.active_instance == Some(instance)
            && self.active_form_host(core)
            && let Some(request) = self.extensions.toggle(previous, enabled)
        {
            self.mutate_mcp(core, request);
        }
    }

    pub(crate) fn remove_mcp(&mut self, core: &Core, previous: artisan_api::McpServer) {
        if !self.active_form_host(core) {
            return;
        }
        if let Some(request) = self.extensions.remove(previous) {
            self.mutate_mcp(core, request);
        }
        self.lock_mcp_fields();
    }

    pub(crate) fn sign_in_mcp(&mut self, core: &mut Core, server: &str) {
        if !self.active_form_host(core) {
            return;
        }
        let Some(host) = core.active_host().map(|host| host.id.clone()) else {
            return;
        };
        self.extensions.error = None;
        drop(core.start_mcp_sign_in(&host, server, true));
    }

    pub(crate) fn cancel_mcp_sign_in(&self, core: &mut Core, server: &str) {
        if !self.active_form_host(core) {
            return;
        }
        if let Some(host) = core.active_host().map(|host| host.id.clone()) {
            core.cancel_mcp_sign_in(&host, server);
        }
    }

    pub(crate) fn sign_out_mcp(&mut self, core: &Core, server: String) {
        if !self.active_form_host(core) {
            return;
        }
        let Some(host) = core.active_host() else {
            return;
        };
        let id = host.id.clone();
        let instance = host.instance();
        let client = host.client.clone();
        let sender = self.completion.sender();
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = client
                        .mcp_sign_out(&artisan_api::McpSignOut {
                            server: server.clone(),
                        })
                        .await
                        .map_err(|error| {
                            Problem::calling_forge(
                                &format!("Couldn't sign out of {server}."),
                                &error,
                            )
                        });
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::McpSignOut(server, result),
                        })
                        .await;
                },
            )));
    }

    fn mutate_mcp(&mut self, core: &Core, request: MutationRequest) {
        let Some(host) = core.host(&HostId(request.host.clone())) else {
            return;
        };
        let client = host.client.clone();
        let instance = host.instance();
        let id = host.id.clone();
        let sender = self.completion.sender();
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = client
                        .mutate_mcp(&request.mutation)
                        .await
                        .map(|_| ())
                        .map_err(|error| {
                            Problem::calling_forge("Couldn't save the MCP servers.", &error)
                        });
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::Mcp(Box::new(request), result),
                        })
                        .await;
                },
            )));
    }

    pub(crate) fn engine_action(&mut self, core: &Core, engine: EngineId, action: EngineCommand) {
        if core.active_host().map(editor_core::HostData::instance) != self.active_instance
            || core.active_host().map(|host| &host.id.0) != self.engines.host.as_ref()
        {
            return;
        }
        let request = match action {
            EngineCommand::CancelLogin {} | EngineCommand::CancelAccountLogin { .. } => {
                self.engines.begin_cancel(engine)
            }
            EngineCommand::RemoveAccount { ref account }
                if core
                    .active_host()
                    .and_then(|host| host.engines.get(&engine))
                    .is_some_and(|status| {
                        status.accounts.iter().any(|pooled| {
                            pooled.id == *account
                                && matches!(
                                    pooled.sign_in,
                                    artisan_api::SignInState::LoggingIn { .. }
                                )
                        })
                    }) =>
            {
                self.engines.begin_cancel(engine)
            }
            EngineCommand::Install {}
            | EngineCommand::Update {}
            | EngineCommand::Rollback {}
            | EngineCommand::Use { .. }
            | EngineCommand::Login {}
            | EngineCommand::LoginApiKey { .. }
            | EngineCommand::LoginCode { .. }
            | EngineCommand::Logout {}
            | EngineCommand::Refresh {}
            | EngineCommand::RefreshUsage {}
            | EngineCommand::Versions {}
            | EngineCommand::AddAccount {}
            | EngineCommand::AccountLoginCode { .. }
            | EngineCommand::RemoveAccount { .. }
            | EngineCommand::SetPooling { .. } => self.engines.begin(engine),
        };
        let Some(request) = request else {
            return;
        };
        let Some(host) = core.host(&HostId(request.host.clone())) else {
            return;
        };
        let client = host.client.clone();
        let instance = host.instance();
        let id = host.id.clone();
        let sender = self.completion.sender();
        let verb = engine_verb(&action);
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = client
                        .engine_action(engine, &action)
                        .await
                        .map(|_| ())
                        .map_err(|error| {
                            Problem::calling_forge(
                                &format!("Couldn't {verb} {}.", engine.display_name()),
                                &error,
                            )
                        });
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: if matches!(action, EngineCommand::Install {}) {
                                Completion::Installed(engine, request, result)
                            } else {
                                Completion::Engine(request, result)
                            },
                        })
                        .await;
                },
            )));
    }

    pub(crate) fn save_prompt(&mut self, core: &Core) {
        self.submit_prompt(core, None);
    }

    pub(crate) fn resolve_prompt(&mut self, core: &Core, resolution: artisan_api::ResolvePrompt) {
        self.submit_prompt(core, Some(resolution));
    }

    fn submit_prompt(&mut self, core: &Core, resolution: Option<artisan_api::ResolvePrompt>) {
        if core.active_host().map(editor_core::HostData::instance) != self.active_instance
            || core.active_host().map(|host| &host.id.0) != self.prompt.host.as_ref()
        {
            return;
        }
        let Some(request) = self.prompt.save(self.prompt_editor.borrow().text()) else {
            return;
        };
        let Some(host) = core.host(&HostId(request.host.clone())) else {
            return;
        };
        let client = host.client.clone();
        let instance = host.instance();
        let id = host.id.clone();
        let sender = self.completion.sender();
        self.tasks.retain(|task| !task.is_finished());
        self.tasks
            .push(runtime::AbortOnDropHandle::new(runtime::runtime().spawn(
                async move {
                    let result = match resolution {
                        Some(resolution) => client.resolve_global_prompt(&resolution).await,
                        None => client.save_global_prompt(&request.save).await,
                    }
                    .map_err(|error| {
                        Problem::calling_forge("Couldn't save the global prompt.", &error)
                    });
                    sender
                        .offer(HostCompletion {
                            host: id,
                            instance,
                            result: Completion::Prompt(request, result),
                        })
                        .await;
                },
            )));
    }

    fn active_form_host(&self, core: &Core) -> bool {
        core.active_host().map(editor_core::HostData::instance) == self.active_instance
            && core.active_host().map(|host| &host.id.0) == self.extensions.host.as_ref()
    }

    pub(crate) fn load_latest_prompt(&mut self, core: &Core) {
        if let Some(prompt) = core
            .active_host()
            .and_then(|host| host.global_prompt.as_ref())
        {
            let current_text = self.prompt_editor.borrow().text().to_owned();
            if let Some(text) = self.prompt.load(prompt, &current_text, true) {
                self.prompt_editor.borrow_mut().set_text(&text);
            }
        }
    }

    fn resume_setting_writes(&mut self, core: &mut Core) -> bool {
        self.setting_writes
            .retain_instances(|id, instance| core.host_if_instance(id, instance).is_some());
        let ready = self.setting_writes.ready(core);
        let changed = !ready.is_empty();
        for (client, request) in ready {
            self.send_setting(client, request);
        }
        changed
    }

    pub fn drain(&mut self, core: &mut Core) -> bool {
        let completions = self.completion.drain();
        let changed = super::sign_in::finish_approved_upgrade(core)
            | self.management.drain_picture()
            | !completions.is_empty();
        #[cfg(not(target_arch = "wasm32"))]
        let changed = self.computer.drain(|| core.this_computer()) | changed;
        #[cfg(not(target_arch = "wasm32"))]
        let changed = self.drain_downloads(core) | self.drain_voice() | changed;
        let changed = self.resume_setting_writes(core) | changed;
        for completion in completions {
            if !same_host_instance(
                Some((&completion.host, completion.instance)),
                core.host(&completion.host)
                    .map(|host| (&host.id, host.instance())),
            ) {
                continue;
            }
            completion.replicate(core);
            match completion.result {
                Completion::Daemon(generation, result) => self.daemon.complete(generation, result),
                Completion::Setting(request, result) => {
                    let host =
                        core.host_mut_if_instance(&request.target.host, request.target.instance);
                    let client = host.as_ref().map(|host| host.client.clone());
                    let next = self.setting_writes.complete(host, &request, result);
                    if let (Some(next), Some(client)) = (next, client) {
                        self.send_setting(client, next);
                    }
                }
                Completion::Archive(request, result) => self.archive.complete(&request, result),
                Completion::Memory(ticket, result) => self.complete_memory(&ticket, result),
                Completion::Mcp(request, result) => {
                    self.extensions.complete(&request, result);
                    self.lock_mcp_fields();
                }
                Completion::McpSignOut(server, result) => {
                    if self.extensions.host.as_deref() == Some(completion.host.0.as_str())
                        && let Err(problem) = result
                    {
                        tracing::warn!(%server, error = ?problem.detail(), "signing out of an MCP server");
                        self.extensions.error = Some(problem);
                    }
                }
                Completion::Skill {
                    skill,
                    mark,
                    result,
                } => {
                    if self.active_instance == Some(completion.instance) {
                        self.skill_pending.remove(&skill);
                    }
                    match result {
                        Ok(catalog) => {
                            if let Some(host) =
                                core.host_mut_if_instance(&completion.host, completion.instance)
                            {
                                match host.adopt_skill_catalog(catalog, mark) {
                                    editor_core::Adoption::Adopted => {}
                                    editor_core::Adoption::Older
                                    | editor_core::Adoption::Overtaken => {
                                        host.load_skill_catalog(true);
                                    }
                                }
                            }
                        }
                        Err(problem) if self.active_instance == Some(completion.instance) => {
                            self.skill_error = Some(problem);
                        }
                        Err(problem) => {
                            tracing::warn!(%skill, error = ?problem.detail(), "saving skill settings on an inactive host");
                        }
                    }
                }
                Completion::Installed(_, request, result) | Completion::Engine(request, result) => {
                    self.engines.complete(&request, result.err());
                }
                Completion::Prompt(request, result) => {
                    if !self.prompt.accepts(&request) {
                        continue;
                    }
                    let result = result.map(|prompt| {
                        let version = prompt.version;
                        let current =
                            core.host_mut(&HostId(request.host.clone()))
                                .and_then(|host| {
                                    host.remember_prompt(prompt);
                                    host.global_prompt.as_deref().cloned()
                                });
                        (version, current)
                    });
                    let current_text = self.prompt_editor.borrow().text().to_owned();
                    if let Some(text) = self.prompt.complete(&request, result, &current_text) {
                        self.prompt_editor.borrow_mut().set_text(&text);
                    }
                }
            }
        }
        self.reported_prompt_dirty = self.prompt_editor.borrow().text() != self.prompt.saved;
        changed
    }
}

fn engine_verb(action: &EngineCommand) -> &'static str {
    match action {
        EngineCommand::Install {} => "install",
        EngineCommand::Update {} => "update",
        EngineCommand::Rollback {} => "roll back",
        EngineCommand::Use { .. } => "switch the version of",
        EngineCommand::Versions {} => "list the published versions of",
        EngineCommand::Login {} | EngineCommand::LoginApiKey { .. } => "start signing in to",
        EngineCommand::AddAccount {} => "add an account to",
        EngineCommand::LoginCode { .. } | EngineCommand::AccountLoginCode { .. } => {
            "finish signing in to"
        }
        EngineCommand::CancelLogin {} | EngineCommand::CancelAccountLogin { .. } => {
            "cancel signing in to"
        }
        EngineCommand::Logout {} => "sign out of",
        EngineCommand::RemoveAccount { .. } => "remove an account from",
        EngineCommand::SetPooling { .. } => "change the account pool of",
        EngineCommand::Refresh {} => "refresh",
        EngineCommand::RefreshUsage {} => "check the usage of",
    }
}

fn same_host_instance<I: PartialEq, T: PartialEq>(
    expected: Option<(&I, T)>,
    current: Option<(&I, T)>,
) -> bool {
    matches!((expected, current), (Some((expected_id, expected_instance)), Some((current_id, current_instance))) if expected_id == current_id && expected_instance == current_instance)
}

impl std::fmt::Debug for SettingsController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsController")
            .field("active_instance", &self.active_instance)
            .field("tasks", &self.tasks.len())
            .finish_non_exhaustive()
    }
}
