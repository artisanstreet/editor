use crate::core::HostId;
use crate::core::{
    Attention, Core, CoreEvent, HostChange, HostEvent, Screen, SettingsPage, ThreadChange,
};
use crate::shell::notifications::Notifications;
use crate::shell::palette::{HostSnapshot, Palette, SearchHost};
use crate::shell::refresh::{Cause, Invalidation};
use crate::sidebar::controller::ThreadChange as ListChange;
use aqua::prelude::Notification;
use artisan_api::ThreadId;
use std::{
    cell::RefCell,
    collections::{BTreeSet, VecDeque},
    rc::Rc,
};

#[derive(Debug, Default)]
pub struct NotificationEffects {
    pub withdraw: Vec<String>,
    pub show: Vec<Notification>,
    pub badge: Option<Attention>,
}

#[derive(Debug)]
pub enum SettingsPlatformEffect {
    OpenUrl(String),
    BrowserSignIn(String),
    ExportDiagnostics,
    CopyText(String),
    #[cfg(target_os = "ios")]
    ChoosePicture,
}

impl SettingsPlatformEffect {
    pub(crate) fn browser_sign_in(
        core: &mut Core,
        method: crate::core::account::BrowserSignIn,
    ) -> Option<Self> {
        core.account_mut()
            .begin_browser_sign_in(method, crate::core::AUTH_ORIGIN)
            .map(Self::BrowserSignIn)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive list of the settings actions"
    )]
    pub(crate) fn of(core: &mut Core, action: &crate::settings::view::ViewAction) -> Option<Self> {
        use crate::settings::view::ViewAction;
        match action {
            ViewAction::OpenUrl(url) => Some(Self::OpenUrl(url.clone())),
            ViewAction::AccountBrowser(method) => Self::browser_sign_in(core, *method),
            ViewAction::ExportDiagnostics => Some(Self::ExportDiagnostics),
            ViewAction::CopyText(text) => Some(Self::CopyText(text.clone())),
            #[cfg(target_os = "ios")]
            ViewAction::Manage(crate::settings::management::Action::Open(
                crate::settings::management::Edit::Picture,
            )) => Some(Self::ChoosePicture),
            #[cfg(not(target_arch = "wasm32"))]
            ViewAction::MicrophoneMenu(_)
            | ViewAction::ChooseMicrophone(_)
            | ViewAction::KeptSpeech(..)
            | ViewAction::SetVoice(_)
            | ViewAction::DownloadSpeech(_)
            | ViewAction::Speak(_)
            | ViewAction::SpeechMenu(_) => None,
            ViewAction::Navigate(_)
            | ViewAction::SetSharing(..)
            | ViewAction::SearchChanged
            | ViewAction::ShowAllFound(..)
            | ViewAction::ToggleLicence(_)
            | ViewAction::DiagnosticsExported(_)
            | ViewAction::EngineEdited
            | ViewAction::EnginePresentationChanged
            | ViewAction::EngineAction(..)
            | ViewAction::VersionMenu(..)
            | ViewAction::Gear(_)
            | ViewAction::EngineUse(..)
            | ViewAction::EngineCode(_)
            | ViewAction::PooledCode(..)
            | ViewAction::AddAccount(_)
            | ViewAction::OpenApiKey
            | ViewAction::CancelApiKey
            | ViewAction::SaveApiKey
            | ViewAction::Manage(_)
            | ViewAction::AccountEdited
            | ViewAction::AccountPresentationChanged
            | ViewAction::AccountRequestLink
            | ViewAction::AccountFinish
            | ViewAction::AccountDismiss
            | ViewAction::AccountRefresh
            | ViewAction::Upgrade
            | ViewAction::MarketplaceAccess(_)
            | ViewAction::AccountSignOut
            | ViewAction::AccountSignOutEverywhere
            | ViewAction::ForgeOpen(_)
            | ViewAction::ForgeConnect(_)
            | ViewAction::ForgeRemove(_)
            | ViewAction::SubagentMenu(_)
            | ViewAction::RetentionMenu(_)
            | ViewAction::SubagentLimit(..)
            | ViewAction::SetRetention(..)
            | ViewAction::ArchiveLatest
            | ViewAction::ArchiveOlder
            | ViewAction::Unarchive(_)
            | ViewAction::McpOpen(_)
            | ViewAction::McpRemove(_)
            | ViewAction::McpToggle(..)
            | ViewAction::SkillToggle(..)
            | ViewAction::ReloadSkills
            | ViewAction::McpSave
            | ViewAction::McpCancel
            | ViewAction::McpEdited
            | ViewAction::McpPresentationChanged
            | ViewAction::ModelOptions(_)
            | ViewAction::MemoryOpen(_)
            | ViewAction::MemoryForget(_)
            | ViewAction::MemorySave
            | ViewAction::MemoryCancel
            | ViewAction::MemoryPresentationChanged
            | ViewAction::ReloadMemories
            | ViewAction::McpSignIn(_)
            | ViewAction::McpCancelSignIn(_)
            | ViewAction::McpSignOut(_)
            | ViewAction::PairBrowser(_)
            | ViewAction::DismissBrowserPairing(_)
            | ViewAction::RemoveBrowser(..)
            | ViewAction::PromptChanged
            | ViewAction::PromptPresentationChanged
            | ViewAction::SavePrompt
            | ViewAction::LoadLatestPrompt
            | ViewAction::RetryPrompt
            | ViewAction::ResolvePrompt(_)
            | ViewAction::FontMenu(_)
            | ViewAction::SetFont(_)
            | ViewAction::SetDarkMode(_)
            | ViewAction::SetTheme(_)
            | ViewAction::SetCuratedModels(_)
            | ViewAction::SetShowAllModels(_)
            | ViewAction::SetHideBadModelOptions(_)
            | ViewAction::SetHighContrast(_)
            | ViewAction::MotionMenu(_)
            | ViewAction::SetReducedMotion(_)
            | ViewAction::ZoomMenu(_)
            | ViewAction::SetZoom(_)
            | ViewAction::StreamingMenu(_)
            | ViewAction::SetStreaming(_)
            | ViewAction::ArtworkMenu(_)
            | ViewAction::SetArtwork(_)
            | ViewAction::SetFrameRate(_)
            | ViewAction::SetVsync(_)
            | ViewAction::SetNotifications(_)
            | ViewAction::SetRelayEnabled(_)
            | ViewAction::ReloadSettings
            | ViewAction::SetHostSetting(..)
            | ViewAction::Daemon(_)
            | ViewAction::RetryHostSetting(_)
            | ViewAction::SetCacheWarnings(_)
            | ViewAction::Desktop(_)
            | ViewAction::DismissHostSetting(_) => None,
        }
    }
}

type OptionDetailAction = ((u64, u64), crate::sources::ContentAction);

#[derive(PartialEq, Eq)]
struct QuestionSourceIdentity {
    host: HostId,
    instance: crate::core::HostInstance,
    item: artisan_api::ItemId,
    step: usize,
    source: artisan_api::ContentRef,
    revision: u64,
    document: aqua_text::document::SelectionDocumentId,
    selection: aqua_text::document::SelectionSourceId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Followed {
    Navigated,
    BehindSettings,
    Stayed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePanel {
    Overview,
    Inspector,
}

impl SidePanel {
    #[must_use]
    pub(crate) const fn toggled(self) -> Self {
        match self {
            Self::Overview => Self::Inspector,
            Self::Inspector => Self::Overview,
        }
    }
}

pub(crate) struct SettingsList {
    pub(crate) results: Option<aqua_ui::element::Element>,
    pub(crate) chosen: Rc<dyn Fn()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Sync {
    DaemonProjects,
    Repository,
    Screen,
    Composer,
    Marketplace,
    Mentions,
    Palette,
    Attention,
}

enum TitleSync {
    Threads(BTreeSet<ThreadId>),
    All,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent focus and editor flags for separate surfaces, each cleared on its own"
)]
pub struct Workspace {
    clock: crate::core::Clock,
    pub(crate) selections: crate::shell::selection::SelectionScope,
    pub(crate) inspector: crate::inspector::InspectorOwner,
    pub(crate) conversation_selection: crate::conversation::presentation::SelectionOwners,
    pub(crate) markdown: Rc<RefCell<crate::conversation::presentation::MarkdownOwners>>,
    pub(crate) status_shimmers: Rc<RefCell<crate::conversation::view::status::StatusShimmers>>,
    pub(crate) images: Rc<crate::ui::media::image::Images>,
    code_actions: Rc<RefCell<VecDeque<crate::ui::code_copy::CopyEffect>>>,
    code_frame_pending: bool,
    code_deadline: Option<aqua::Instant>,
    inspector_actions: Rc<RefCell<VecDeque<crate::inspector::OwnerAction>>>,
    pub(crate) titles: crate::frame::projects::Titles,
    title_sync: TitleSync,
    pub(crate) sidebar: crate::sidebar::controller::Sidebar,
    pub(crate) usage: crate::sidebar::usage::controller::UsagePage,
    usage_actions: Rc<RefCell<VecDeque<crate::sidebar::usage::view::Action>>>,
    pub(crate) conversation: crate::conversation::controller::Conversation,
    pub(crate) composer: Option<crate::composer::view::ComposerOwner>,
    composer_target: Option<(
        crate::composer::controller::ComposerTarget,
        Option<crate::core::HostInstance>,
    )>,
    draft_sessions: crate::composer::persistence::DraftSessions,
    unfinished_drafts: Vec<crate::composer::persistence::UnfinishedDraft>,
    imported_drafts: Option<(
        crate::core::HostInstance,
        crate::composer::draft_session::DraftHome,
    )>,
    composer_actions: Rc<RefCell<VecDeque<crate::composer::view::ComposerAction>>>,
    #[cfg(not(target_arch = "wasm32"))]
    composer_file_request: Option<(editor_core::HostInstance, u64)>,
    sent_new_thread: Option<ThreadId>,
    composer_effects: Vec<crate::composer::view::ComposerEffect>,
    composer_editor_dirty: bool,
    composer_focus_pending: bool,
    composer_was_focused: bool,
    composer_focus: PromptFocus,
    retiring_tooltips: Vec<crate::ui::hover_tooltip::TooltipHost>,
    composer_tooltip: Option<(
        crate::composer::picker::TooltipContent,
        aqua_core::NodeId,
        crate::ui::hover_tooltip::TooltipHost,
    )>,
    question_option_actions: Rc<RefCell<VecDeque<crate::conversation::questions::OptionAction>>>,
    question_source_actions: Rc<RefCell<VecDeque<crate::sources::ContentAction>>>,
    question_source: Option<(QuestionSourceIdentity, crate::shell::source::SourceView)>,
    question_source_revision: u64,
    question_option_detail: Option<((u64, u64), crate::shell::source::SourceView)>,
    question_option_detail_actions: Rc<RefCell<VecDeque<OptionDetailAction>>>,
    pub(crate) marketplace: crate::marketplace::controller::MarketplaceController,
    marketplace_focus_pending: bool,
    marketplace_reveal_pending: bool,
    pub(crate) settings: crate::settings::controller::SettingsController,
    pub(crate) home: crate::settings::controller::SettingsController,
    home_actions: Rc<RefCell<VecDeque<crate::settings::view::ViewAction>>>,
    sidebar_actions: Rc<RefCell<VecDeque<crate::sidebar::view::ViewAction>>>,
    settings_pages: Rc<RefCell<VecDeque<SettingsPage>>>,
    marketplace_actions: Rc<RefCell<VecDeque<crate::marketplace::view::ViewAction>>>,
    settings_actions: Rc<RefCell<VecDeque<crate::settings::view::ViewAction>>>,
    theme_transition: Option<bool>,
    settings_platform_effects: Vec<SettingsPlatformEffect>,
    pub(crate) palette: Option<Palette>,
    pub(crate) side_panel: SidePanel,
    notifications: Notifications,
    repository: crate::shell::repository::RepositoryContext,
    start_pending: bool,
    daemon_quote: super::daemon::Draft,
    pending: BTreeSet<Sync>,
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace").finish_non_exhaustive()
    }
}

impl Workspace {
    #[must_use]
    pub const fn selections(&self) -> &crate::shell::selection::SelectionScope {
        &self.selections
    }

    #[must_use]
    pub const fn markdown(
        &self,
    ) -> &Rc<RefCell<crate::conversation::presentation::MarkdownOwners>> {
        &self.markdown
    }

    pub const fn conversation_mut(&mut self) -> &mut crate::conversation::controller::Conversation {
        &mut self.conversation
    }

    #[must_use]
    pub const fn composer(&self) -> Option<&crate::composer::view::ComposerOwner> {
        self.composer.as_ref()
    }

    pub fn new(
        core: &Core,
        failure: Option<crate::core::Problem>,
        selections: crate::shell::selection::SelectionScope,
        draft_sessions: crate::composer::persistence::DraftSessions,
    ) -> (Self, NotificationEffects) {
        let marketplace_actions = Rc::new(RefCell::new(VecDeque::new()));
        let sink = Rc::clone(&marketplace_actions);
        let inspector = crate::inspector::InspectorOwner::new(selections.inspector);
        let conversation_selection =
            crate::conversation::presentation::SelectionOwners::new(selections.conversation);
        let markdown = Rc::new(RefCell::new(
            crate::conversation::presentation::MarkdownOwners::new(selections.conversation),
        ));
        let mut workspace = Self {
            clock: core.clock().clone(),
            selections,
            inspector,
            conversation_selection,
            markdown,
            status_shimmers: Rc::new(RefCell::new(
                crate::conversation::view::status::StatusShimmers::default(),
            )),
            images: Rc::new(crate::ui::media::image::Images::new()),
            code_actions: Rc::new(RefCell::new(VecDeque::new())),
            code_frame_pending: false,
            code_deadline: None,
            inspector_actions: Rc::new(RefCell::new(VecDeque::new())),
            titles: crate::frame::projects::Titles::default(),
            title_sync: TitleSync::All,
            sidebar: workspace_sidebar(),
            usage: crate::sidebar::usage::controller::UsagePage::default(),
            usage_actions: Rc::new(RefCell::new(VecDeque::new())),
            conversation: crate::conversation::controller::Conversation::new(core),
            composer: None,
            composer_target: None,
            draft_sessions,
            unfinished_drafts: Vec::new(),
            imported_drafts: None,
            composer_actions: Rc::new(RefCell::new(VecDeque::new())),
            #[cfg(not(target_arch = "wasm32"))]
            composer_file_request: None,
            sent_new_thread: None,
            composer_effects: Vec::new(),
            composer_editor_dirty: false,
            composer_focus_pending: false,
            composer_was_focused: false,
            composer_focus: PromptFocus::Elsewhere,
            retiring_tooltips: Vec::new(),
            composer_tooltip: None,
            question_option_actions: Rc::new(RefCell::new(VecDeque::new())),
            question_source_actions: Rc::new(RefCell::new(VecDeque::new())),
            question_source: None,
            question_source_revision: 0,
            question_option_detail: None,
            question_option_detail_actions: Rc::new(RefCell::new(VecDeque::new())),
            marketplace: crate::marketplace::controller::MarketplaceController::new(Rc::new(
                move |action| sink.borrow_mut().push_back(action),
            )),
            marketplace_focus_pending: false,
            marketplace_reveal_pending: false,
            settings: crate::settings::controller::SettingsController::default(),
            home: crate::settings::controller::SettingsController::default(),
            home_actions: Rc::new(RefCell::new(VecDeque::new())),
            sidebar_actions: Rc::new(RefCell::new(VecDeque::new())),
            settings_pages: Rc::new(RefCell::new(VecDeque::new())),
            marketplace_actions,
            settings_actions: Rc::new(RefCell::new(VecDeque::new())),
            theme_transition: None,
            settings_platform_effects: Vec::new(),
            palette: None,
            side_panel: SidePanel::Overview,
            notifications: Notifications::default(),
            repository: crate::shell::repository::RepositoryContext::default(),
            start_pending: true,
            daemon_quote: Rc::new(RefCell::new(None)),
            pending: BTreeSet::from([Sync::Repository, Sync::Screen, Sync::Mentions]),
        };
        workspace.sidebar.error = failure;
        let effects = workspace.follow_hosts(core);
        (workspace, effects)
    }

    fn attention(core: &Core) -> Attention {
        core.hosts()
            .map(|(_, host)| host.attention())
            .fold(Attention::default(), |total, host| total + host)
    }

    #[must_use]
    pub fn unfinished_drafts(&self) -> &[crate::composer::persistence::UnfinishedDraft] {
        &self.unfinished_drafts
    }

    pub(crate) fn unkept_drafts(&self) -> Option<crate::composer::persistence::UnkeptDrafts> {
        self.draft_sessions.unkept()
    }

    pub(crate) const fn draft_wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        self.draft_sessions.wake_mailbox()
    }

    pub(crate) fn keep_unkept_drafts(
        &mut self,
    ) -> Option<crate::composer::persistence::UnkeptDrafts> {
        self.draft_sessions.keep_unkept()
    }

    pub(crate) fn retire(
        mut self,
    ) -> (
        NotificationEffects,
        crate::composer::persistence::DraftSessions,
    ) {
        if let Some(composer) = &self.composer {
            composer.controller.borrow_mut().release();
        }
        (
            NotificationEffects {
                withdraw: self.notifications.retain_hosts(&[]),
                show: Vec::new(),
                badge: Some(Attention::default()),
            },
            self.draft_sessions,
        )
    }

    fn sync_drafts(&mut self, core: &Core) -> bool {
        self.draft_sessions.drain();
        if let Some((target, _)) = &self.composer_target
            && let Some(host) = core.host(target.host()).filter(|host| host.is_live())
        {
            let asked = (host.instance(), target.home());
            if self.imported_drafts.as_ref() != Some(&asked) {
                self.draft_sessions.import_from(host, &asked.1);
                self.imported_drafts = Some(asked);
            }
        }
        let composing = matches!(
            core.workspace_screen(),
            Screen::Thread { .. } | Screen::NewThread { .. }
        );
        let shown = self
            .composer
            .as_ref()
            .filter(|_| composing)
            .and_then(|owner| owner.controller.borrow().draft().cloned());
        let unfinished = self.draft_sessions.unfinished(shown.as_ref());
        let changed = unfinished != self.unfinished_drafts;
        self.unfinished_drafts = unfinished;
        changed
    }

    pub fn stash_draft(&mut self, core: &Core) -> bool {
        let stashed = self
            .composer
            .as_ref()
            .is_some_and(|owner| owner.stash(core, &mut self.draft_sessions));
        if stashed {
            self.composer_editor_dirty = true;
            self.composer_focus_pending = true;
            self.pending.insert(Sync::Mentions);
        }
        stashed
    }

    pub fn discard_draft(&mut self, id: &crate::composer::shelf::DraftId) {
        self.draft_sessions.discard(id);
    }

    pub fn open_draft(&mut self, core: &mut Core, id: &crate::composer::shelf::DraftId) {
        use crate::composer::draft_session::DraftHome;
        let Some((home, project)) = self
            .unfinished_drafts
            .iter()
            .find(|draft| draft.id == *id)
            .map(|draft| (draft.home.clone(), draft.project.clone()))
        else {
            return;
        };
        let screen = match &home {
            DraftHome::Thread { host, thread }
                if core
                    .host(host)
                    .is_some_and(|host| host.thread_unavailable(thread).is_none()) =>
            {
                Some(Screen::Thread {
                    host: host.clone(),
                    thread: thread.clone(),
                })
            }
            DraftHome::Thread { .. } | DraftHome::NewThread => {
                let owning = project.and_then(|project| {
                    core.hosts()
                        .map(|(_, host)| host)
                        .find(|host| host.is_live() && host.projects.contains_key(&project))
                });
                owning
                    .or_else(|| core.active_host())
                    .map(|host| Screen::NewThread {
                        host: host.id.clone(),
                        project: None,
                    })
            }
        };
        let Some(screen) = screen else {
            return;
        };
        let home = if matches!(screen, Screen::Thread { .. }) {
            home
        } else {
            DraftHome::NewThread
        };
        self.draft_sessions.resume(id, home.clone());
        if let Some(owner) = &self.composer
            && owner.controller.borrow().target.home() == home
        {
            owner.reopen(core, &mut self.draft_sessions);
        }
        self.composer_editor_dirty = true;
        self.composer_focus_pending = true;
        self.pending.insert(Sync::Mentions);
        core.navigate(screen);
    }

    fn follow_hosts(&mut self, core: &Core) -> NotificationEffects {
        if let Some(composer) = &self.composer {
            composer.controller.borrow_mut().release_if_host_gone(core);
        }
        let hosts: Vec<_> = core.hosts().map(|(_, host)| host).collect();
        let ids: Vec<_> = hosts.iter().map(|host| host.id.clone()).collect();
        let withdraw = self.notifications.retain_hosts(&ids);
        for host in hosts {
            self.notifications.reset(host);
        }
        NotificationEffects {
            withdraw,
            show: Vec::new(),
            badge: Some(Self::attention(core)),
        }
    }

    fn reclaim_cancelled(&mut self, host: &crate::core::HostData, item: &artisan_api::Item) {
        if let Some(owner) = &self.composer
            && owner
                .controller
                .borrow_mut()
                .reclaim_cancelled_item(host, item)
        {
            self.composer_editor_dirty = true;
            self.composer_focus_pending = true;
            self.pending.insert(Sync::Mentions);
        }
    }

    pub(crate) fn quote_in_composer(&mut self, selection: &str) {
        if let Some(owner) = &self.composer
            && owner.controller.borrow_mut().quote(selection)
        {
            self.composer_editor_dirty = true;
            self.composer_focus_pending = true;
            self.pending.insert(Sync::Mentions);
        }
    }

    pub fn handle_event(
        &mut self,
        core: &Core,
        event: &CoreEvent,
        window_active: bool,
    ) -> NotificationEffects {
        match event {
            CoreEvent::HostsChanged => {
                self.pending.extend([Sync::Repository, Sync::Screen]);
                self.palette_changed();
                self.follow_hosts(core)
            }
            CoreEvent::ScreenChanged => {
                self.pending.extend([Sync::Repository, Sync::Screen]);
                NotificationEffects::default()
            }
            CoreEvent::Host { host, event } => {
                self.follow_host(core, host, event);
                self.notify(core, host, event, window_active)
            }
            CoreEvent::SettingsChanged
            | CoreEvent::AccessChanged
            | CoreEvent::McpSignInChanged
            | CoreEvent::OpenUrl(_)
            | CoreEvent::Account(_) => NotificationEffects::default(),
        }
    }

    fn notify(
        &mut self,
        core: &Core,
        id: &HostId,
        event: &HostEvent,
        window_active: bool,
    ) -> NotificationEffects {
        let Some(host) = core.host(id) else {
            return NotificationEffects::default();
        };
        let watching = core
            .screen()
            .thread()
            .filter(|_| window_active && core.screen().host() == Some(id));
        let enabled = core.settings().preferences().notifications.on();
        match event {
            HostEvent::ThreadChanged { thread_id, change } if change.moves_lists() => {
                self.pending.insert(Sync::Attention);
                let changes = self
                    .notifications
                    .thread_changed(host, thread_id, watching, enabled);
                NotificationEffects {
                    withdraw: changes.withdraw,
                    show: changes.show.into_iter().collect(),
                    badge: None,
                }
            }
            HostEvent::Reset => {
                self.pending.insert(Sync::Attention);
                NotificationEffects {
                    withdraw: self.notifications.host_reset(host),
                    ..NotificationEffects::default()
                }
            }
            HostEvent::Changed(_) => {
                self.pending.insert(Sync::Attention);
                NotificationEffects {
                    show: self.notifications.sync_connection(host, watching, enabled),
                    ..NotificationEffects::default()
                }
            }
            HostEvent::Item(item) => {
                self.reclaim_cancelled(host, item);
                NotificationEffects::default()
            }
            HostEvent::ThreadChanged { .. }
            | HostEvent::ImagesChanged
            | HostEvent::EngineInstall { .. }
            | HostEvent::ThreadSummaryChanged { .. }
            | HostEvent::WslDistro { .. }
            | HostEvent::Live { .. }
            | HostEvent::EditorCall { .. } => NotificationEffects::default(),
        }
    }

    fn palette_changed(&mut self) {
        if self.palette.is_some() {
            self.pending.insert(Sync::Palette);
        }
    }

    fn follow_host(&mut self, core: &Core, host: &HostId, event: &HostEvent) {
        let on_screen = core.screen().host() == Some(host);
        match event {
            HostEvent::Reset => {
                self.pending.extend([Sync::Screen, Sync::DaemonProjects]);
                self.palette_changed();
                if on_screen {
                    self.repository.reset();
                    self.pending.insert(Sync::Repository);
                }
            }
            HostEvent::Changed(change) => match change {
                HostChange::Connection | HostChange::Metadata => {
                    self.pending.extend([Sync::Screen, Sync::DaemonProjects]);
                    self.palette_changed();
                    if on_screen {
                        self.pending.insert(Sync::Repository);
                    }
                }
                HostChange::Projects | HostChange::Settings => {
                    self.pending.insert(Sync::DaemonProjects);
                    self.palette_changed();
                    if on_screen {
                        self.pending.insert(Sync::Repository);
                    }
                }
                HostChange::Threads | HostChange::Wsl => self.palette_changed(),
                HostChange::Activity
                | HostChange::Repository
                | HostChange::Engines
                | HostChange::EngineUsage
                | HostChange::Skills
                | HostChange::Prompt
                | HostChange::Browsers
                | HostChange::Preferences
                | HostChange::Rollback
                | HostChange::ForgeUpdate
                | HostChange::Icons => {}
            },
            HostEvent::ThreadChanged { thread_id, change } => {
                let open = on_screen && core.screen().thread() == Some(thread_id);
                match change {
                    ThreadChange::Presence | ThreadChange::Project => {
                        self.palette_changed();
                        if open {
                            self.pending.insert(Sync::Repository);
                        }
                    }
                    ThreadChange::Run | ThreadChange::Waiting | ThreadChange::BackgroundWork => {
                        if open {
                            self.pending.insert(Sync::Repository);
                        }
                    }
                    ThreadChange::Title
                    | ThreadChange::Archived
                    | ThreadChange::Activity
                    | ThreadChange::Lineage => self.palette_changed(),
                    ThreadChange::Config
                    | ThreadChange::Reading
                    | ThreadChange::Parked
                    | ThreadChange::Usage
                    | ThreadChange::Tools
                    | ThreadChange::Suggestion
                    | ThreadChange::Sending
                    | ThreadChange::Editing => {}
                }
            }
            HostEvent::Item(_)
            | HostEvent::Live { .. }
            | HostEvent::ImagesChanged
            | HostEvent::EngineInstall { .. }
            | HostEvent::ThreadSummaryChanged { .. }
            | HostEvent::WslDistro { .. }
            | HostEvent::EditorCall { .. } => {}
        }
    }

    pub fn finish_events(
        &mut self,
        core: &mut Core,
        ui: &mut aqua::UiApp,
    ) -> Option<NotificationEffects> {
        if core.daemon_enabled() {
            self.start_pending = false;
        }
        if self.start_pending {
            match core.screen() {
                Screen::Home => {
                    if let Some(host) = core.active_host().map(|host| host.id.clone()) {
                        self.start_pending = false;
                        core.navigate(Screen::NewThread {
                            host,
                            project: None,
                        });
                    }
                }
                Screen::Thread { .. }
                | Screen::NewThread { .. }
                | Screen::Settings(_)
                | Screen::Marketplace
                | Screen::Computers
                | Screen::RemoteDesktop { .. }
                | Screen::Usage => self.start_pending = false,
            }
        }
        if self.pending.remove(&Sync::DaemonProjects) && core.daemon_enabled() {
            core.load_daemon_projects();
        }
        if self.pending.remove(&Sync::Repository) {
            self.repository.sync(core);
        }
        if self.pending.remove(&Sync::Screen) {
            self.conversation.sync_screen(core);
            self.pending.extend([Sync::Composer, Sync::Marketplace]);
            self.usage.sync(core);
            self.settings.sync(core);
        }
        if self.pending.remove(&Sync::Composer) {
            self.sync_composer(core, ui);
        }
        if self.pending.remove(&Sync::Marketplace) {
            self.marketplace.sync(core);
        }
        self.conversation.finish_events(core);
        self.settings.finish_events(core);
        self.home.finish_events(core);
        self.pending
            .remove(&Sync::Attention)
            .then(|| NotificationEffects {
                badge: Some(Self::attention(core)),
                ..NotificationEffects::default()
            })
    }

    pub(crate) fn handle_domain_event(
        &mut self,
        core: &mut Core,
        event: &CoreEvent,
        window_active: bool,
        ui: &mut aqua::UiApp,
    ) {
        self.follow_lists(core, event);
        if self.moves_mentions(event) {
            self.pending.insert(Sync::Mentions);
        }
        if self.marketplace.follows(event) {
            self.pending.insert(Sync::Marketplace);
        }
        self.conversation.core_event(core, event, window_active);
        self.inspector
            .on_core_event(core, &self.conversation, ui, event);
        self.settings.core_event(core, event);
        self.home.core_event(core, event);
    }

    fn follow_lists(&mut self, core: &Core, event: &CoreEvent) {
        match event {
            CoreEvent::ScreenChanged => {
                self.title_sync = TitleSync::All;
                self.sidebar.threads_changed(ListChange::None);
            }
            CoreEvent::HostsChanged => {
                self.title_sync = TitleSync::All;
                self.sidebar.mark_dirty();
            }
            CoreEvent::Host { host, event } => match event {
                HostEvent::ThreadChanged { thread_id, change } => {
                    if change.moves_lists() {
                        self.sidebar
                            .threads_changed(ListChange::Thread(host, thread_id));
                    }
                    if matches!(change, ThreadChange::Title | ThreadChange::Presence)
                        && core.active_host().is_some_and(|active| active.id == *host)
                        && let TitleSync::Threads(threads) = &mut self.title_sync
                    {
                        threads.insert(thread_id.clone());
                    }
                }
                HostEvent::Reset => {
                    self.title_sync = TitleSync::All;
                    self.sidebar.mark_dirty();
                }
                HostEvent::Changed(change) => {
                    if matches!(change, HostChange::Metadata | HostChange::Threads) {
                        self.title_sync = TitleSync::All;
                    }
                    if *change == HostChange::Repository {
                        self.sidebar.threads_changed(ListChange::Repositories);
                    } else if change.moves_lists() {
                        self.sidebar.mark_dirty();
                    }
                }
                HostEvent::Item(_)
                | HostEvent::Live { .. }
                | HostEvent::ImagesChanged
                | HostEvent::EngineInstall { .. }
                | HostEvent::ThreadSummaryChanged { .. }
                | HostEvent::WslDistro { .. }
                | HostEvent::EditorCall { .. } => {}
            },
            CoreEvent::SettingsChanged
            | CoreEvent::AccessChanged
            | CoreEvent::Account(_)
            | CoreEvent::McpSignInChanged
            | CoreEvent::OpenUrl(_) => {
                self.sidebar.threads_changed(ListChange::None);
            }
        }
    }

    fn moves_mentions(&self, event: &CoreEvent) -> bool {
        match event {
            CoreEvent::SettingsChanged | CoreEvent::HostsChanged | CoreEvent::ScreenChanged => true,
            CoreEvent::Host { host, event } => {
                self.composer_target
                    .as_ref()
                    .is_some_and(|(target, _)| target.host() == host)
                    && match event {
                        HostEvent::Reset | HostEvent::ImagesChanged => true,
                        HostEvent::Changed(change) => match change {
                            HostChange::Connection
                            | HostChange::Metadata
                            | HostChange::Settings
                            | HostChange::Projects
                            | HostChange::Threads
                            | HostChange::Engines
                            | HostChange::Skills
                            | HostChange::Preferences => true,
                            HostChange::Activity
                            | HostChange::Repository
                            | HostChange::EngineUsage
                            | HostChange::Prompt
                            | HostChange::Browsers
                            | HostChange::Wsl
                            | HostChange::Rollback
                            | HostChange::ForgeUpdate
                            | HostChange::Icons => false,
                        },
                        HostEvent::ThreadChanged { change, .. } => match change {
                            ThreadChange::Presence
                            | ThreadChange::Title
                            | ThreadChange::Project
                            | ThreadChange::Archived
                            | ThreadChange::Config
                            | ThreadChange::Lineage
                            | ThreadChange::Tools => true,
                            ThreadChange::Activity
                            | ThreadChange::Reading
                            | ThreadChange::Parked
                            | ThreadChange::BackgroundWork
                            | ThreadChange::Run
                            | ThreadChange::Usage
                            | ThreadChange::Waiting
                            | ThreadChange::Suggestion
                            | ThreadChange::Sending
                            | ThreadChange::Editing => false,
                        },
                        HostEvent::Item(_)
                        | HostEvent::Live { .. }
                        | HostEvent::EngineInstall { .. }
                        | HostEvent::ThreadSummaryChanged { .. }
                        | HostEvent::WslDistro { .. }
                        | HostEvent::EditorCall { .. } => false,
                    }
            }
            CoreEvent::AccessChanged
            | CoreEvent::McpSignInChanged
            | CoreEvent::OpenUrl(_)
            | CoreEvent::Account(_) => false,
        }
    }

    #[must_use]
    pub(crate) fn sidebar_shown(core: &Core) -> bool {
        core.sidebar_visible() && !matches!(core.screen(), Screen::Settings(_))
    }

    pub(crate) fn dispose_composer_popups(&mut self, ui: &mut aqua::UiApp) {
        for tooltip in self.retiring_tooltips.drain(..) {
            tooltip.dispose(ui);
        }
        if let Some((_, _, tooltip)) = self.composer_tooltip.take() {
            tooltip.dispose(ui);
        }
        self.release_question_source(ui);
        self.release_question_options(ui);
        if let Some(owner) = &mut self.composer {
            owner.dispose_popups(ui);
        }
    }

    pub(crate) fn sync_composer_tooltip(
        &mut self,
        ui: &mut aqua::UiApp,
        theme: &crate::ui::theme::ArtisanTheme,
        now: web_time::Instant,
    ) -> bool {
        use crate::composer::view::PopupKind;
        let Some(owner) = &self.composer else {
            return false;
        };
        let mut changed = owner.advance_tooltip(now);
        for tooltip in &mut self.retiring_tooltips {
            match tooltip.sync(ui) {
                Ok(moving) => changed |= moving,
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not animate closing tooltip");
                }
            }
        }
        self.retiring_tooltips.retain(|tooltip| tooltip.is_open(ui));
        let shown = owner.shown_tooltip();
        let node = shown.as_ref().and_then(|shown| {
            [
                PopupKind::Model,
                PopupKind::Project,
                PopupKind::Host,
                PopupKind::Mentions,
            ]
            .into_iter()
            .filter_map(|kind| owner.popup_root(kind, ui))
            .find_map(|root| keyed_descendant(ui, root, shown.anchor.clone().into()))
            .or_else(|| keyed_node(ui, shown.anchor.clone().into()))
        });
        if self
            .composer_tooltip
            .as_ref()
            .is_some_and(|(content, anchor, host)| {
                shown.as_ref() != Some(content) || node != Some(*anchor) || !host.is_open(ui)
            })
        {
            if let Some((_, _, mut tooltip)) = self.composer_tooltip.take()
                && tooltip.is_open(ui)
            {
                if let Err(error) = tooltip.begin_close(ui) {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not close composer tooltip");
                }
                self.retiring_tooltips.push(tooltip);
            }
            changed = true;
        }
        if self.composer_tooltip.is_none() {
            if let (Some(content), Some(node), Some(factory)) =
                (shown, node, owner.tooltip_surface_factory(theme))
            {
                let surface = factory.surface;
                match crate::ui::hover_tooltip::TooltipHost::open(
                    ui,
                    node,
                    factory.placement,
                    move |width, fixed| surface(width, fixed),
                ) {
                    Ok(host) => {
                        self.composer_tooltip = Some((content, node, host));
                        changed = true;
                    }
                    Err(error) => {
                        tracing::warn!(error = %diagnostics::chain(&error), "could not open composer tooltip");
                    }
                }
            }
        } else if let Some((_, _, host)) = &mut self.composer_tooltip {
            match host.sync(ui) {
                Ok(updated) => changed |= updated,
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not synchronize composer tooltip");
                }
            }
        }
        changed
    }

    pub(crate) fn code_action_emit(&self) -> Rc<dyn Fn(crate::ui::code_copy::CopyEffect)> {
        let actions = Rc::clone(&self.code_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub(crate) fn drain_code_actions(
        &mut self,
        failures: &mut crate::shell::action_failure::ActionFailureDialog,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) -> bool {
        use crate::ui::code_copy::CopyEffect;
        let actions = std::mem::take(&mut *self.code_actions.borrow_mut());
        let mut changed = false;
        for action in actions {
            match action {
                CopyEffect::Clipboard(request) => {
                    match ctx.clipboard().set_text(request.text().to_owned()) {
                        Ok(()) => {
                            let deadline = request.copied(self.clock.now());
                            self.request_code_frame(ctx, window);
                            self.wake_code_at(ctx, window, deadline);
                        }
                        Err(error) => {
                            failures.copy(crate::shell::action_failure::CopySubject::Code, &error);
                            changed = true;
                        }
                    }
                }
                CopyEffect::RequestFrame => self.request_code_frame(ctx, window),
                CopyEffect::WakeAt(deadline) => {
                    self.wake_code_at(ctx, window, deadline);
                }
            }
        }
        changed
    }

    fn request_code_frame(
        &mut self,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) {
        self.code_frame_pending = true;
        ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
    }

    fn wake_code_at(
        &mut self,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
        deadline: web_time::Instant,
    ) {
        let delay = deadline.saturating_duration_since(self.clock.now());
        let at = ctx.now() + delay;
        self.code_deadline = Some(self.code_deadline.map_or(at, |previous| previous.min(at)));
        ctx.request_animation_deadline(window, at);
    }

    pub(crate) fn take_code_frame(
        &mut self,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) -> bool {
        let mut pending = std::mem::take(&mut self.code_frame_pending);
        if let Some(at) = self.code_deadline {
            if ctx.now() >= at {
                self.code_deadline = None;
                pending = true;
            } else {
                ctx.request_animation_deadline(window, at);
            }
        }
        pending
    }

    pub(crate) fn sync_composer_dialog(
        &mut self,
        ui: &mut aqua::UiApp,
        theme: &crate::ui::theme::ArtisanTheme,
    ) {
        if let Some(owner) = &mut self.composer {
            owner.sync_switch_dialog(ui, theme);
        }
    }

    pub(crate) fn sync_composer_popups(
        &mut self,
        core: &Core,
        ui: &mut aqua::UiApp,
        theme: &crate::ui::theme::ArtisanTheme,
        assets: &aqua::images::ImageAssets,
        now: f64,
    ) -> bool {
        use crate::composer::{
            picker::Menu,
            view::{self, PopupKind},
        };
        let Some(owner) = &mut self.composer else {
            return false;
        };
        let (host_id, instance) = {
            let composer = owner.controller.borrow();
            (composer.target.host().clone(), composer.host_instance())
        };
        let Some(host) = instance.and_then(|instance| core.host_if_instance(&host_id, instance))
        else {
            return false;
        };
        let viewport = ui.overlay_area().size();
        let actions = Rc::clone(&self.composer_actions);
        let emit: view::Dispatch = Rc::new(move |action| actions.borrow_mut().push_back(action));
        let (menu, mentions) = {
            let composer = owner.controller.borrow();
            (composer.picker.menu, !composer.mentions.rows.is_empty())
        };
        for kind in [
            PopupKind::Model,
            PopupKind::Project,
            PopupKind::Host,
            PopupKind::Mentions,
        ] {
            let desired = match kind {
                PopupKind::Model => menu == Some(Menu::Model),
                PopupKind::Project => menu == Some(Menu::Project),
                PopupKind::Host => menu == Some(Menu::Host),
                PopupKind::Mentions => mentions,
            };
            if !desired {
                if owner.popup_is_open(kind, ui)
                    && let Err(error) = owner.close_popup(ui, kind, now)
                {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not close composer popup");
                }
                continue;
            }
            let anchor_key = popup_anchor(kind, ui);
            let content = match kind {
                PopupKind::Model => model_popup(owner, ui, theme, host, assets, self.clock.now()),
                PopupKind::Project => {
                    let composer = owner.controller.borrow();
                    Some(view::project_menu(
                        theme,
                        host,
                        &composer.picker,
                        composer.project(host).as_ref(),
                        viewport,
                        if owner.popup_is_open(kind, ui) {
                            crate::shell::wheel::kept_offset(ui, view::PROJECT_SCROLL)
                        } else {
                            aqua_core::Point::ZERO
                        },
                        &emit,
                    ))
                }
                PopupKind::Host => Some(view::host_menu(
                    theme,
                    &crate::composer::hosts::host_choices(core),
                    &host_id,
                    viewport,
                    &emit,
                )),
                PopupKind::Mentions => {
                    let width = keyed_node(ui, aqua_ui::element::Key::from(mention_anchor(ui)))
                        .and_then(|node| ui.tree().rect(node))
                        .map_or(viewport.w, |rect| rect.w);
                    owner.mention_menu(
                        theme,
                        viewport,
                        width,
                        crate::shell::wheel::kept_offset(ui, view::MENTION_SCROLL).y,
                    )
                }
            };
            let Some(content) = content else { continue };
            let result = if owner.popup_is_open(kind, ui) {
                owner.refresh_popup_content(kind, ui, content, now)
            } else if let Some(anchor) = keyed_node(ui, anchor_key.into()) {
                owner.open_popup_content(ui, anchor, kind, content, now)
            } else {
                continue;
            };
            match result {
                Ok(()) if kind == PopupKind::Mentions => owner.mention_revealed(),
                Ok(()) => {}
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not synchronize composer popup");
                }
            }
        }
        sync_model_options(owner, ui, theme, host, now);
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let frame = editor_ui::kit::hover::live::advance(ui, self.clock.now(), reduced);
        frame.changed || frame.animating
    }

    #[must_use]
    pub(crate) fn inspector_emit(&self) -> Rc<dyn Fn(crate::inspector::InspectorAction)> {
        let actions = Rc::clone(&self.inspector_actions);
        let scope = self.inspector.scope();
        Rc::new(move |action| {
            actions
                .borrow_mut()
                .push_back(crate::inspector::OwnerAction::Inspector { scope, action });
        })
    }

    fn inspector_callback(&self) -> Rc<dyn Fn(crate::inspector::OwnerAction)> {
        let actions = Rc::clone(&self.inspector_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub(crate) fn inspector_panel(
        &self,
        core: &Core,
        ui: &mut aqua::UiApp,
        theme: &crate::ui::theme::ArtisanTheme,
        viewport_height: f32,
        reduced_motion: bool,
    ) -> Result<aqua_ui::element::Element, crate::inspector::BuildInspectorError> {
        self.inspector.build_panel(
            core,
            ui,
            theme,
            viewport_height,
            reduced_motion,
            &self.inspector_callback(),
        )
    }

    pub(crate) fn drain_inspector(
        &mut self,
        core: &mut Core,
        routes: &crate::ui::dialogs::DialogRoutes,
        ui: &mut aqua::UiApp,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) -> Invalidation {
        let mut causes = Invalidation::default();
        let agent = self.conversation.agent.clone();
        for action in std::mem::take(&mut *self.inspector_actions.borrow_mut()) {
            let changed = self.inspector.dispatch_action(
                core,
                &mut self.conversation,
                ui,
                ctx,
                routes,
                window,
                action,
            );
            causes.note(Cause::Inspector, changed);
        }
        causes.note(Cause::Inspector, self.inspector.drain(core, ctx));
        causes.note(
            Cause::ConversationInvalidated,
            agent != self.conversation.agent,
        );
        causes
    }

    pub fn sync_composer(&mut self, core: &Core, ui: &mut aqua::UiApp) {
        let creating = self.composer.as_ref().and_then(|owner| {
            let composer = owner.controller.borrow();
            match &composer.target {
                crate::composer::controller::ComposerTarget::NewThread { host, .. } => composer
                    .creating()
                    .map(|thread| (host.clone(), thread, composer.target.clone())),
                crate::composer::controller::ComposerTarget::Thread { .. } => None,
            }
        });
        let target = match core.workspace_screen() {
            Screen::Thread { host, thread } => match creating {
                Some((creating_host, created, target))
                    if &creating_host == host && &created == thread =>
                {
                    Some(target)
                }
                Some(_) | None => Some(crate::composer::controller::ComposerTarget::Thread {
                    host: host.clone(),
                    thread: thread.clone(),
                }),
            },
            Screen::NewThread { host, project } => {
                Some(crate::composer::controller::ComposerTarget::NewThread {
                    host: host.clone(),
                    project: project.clone(),
                })
            }
            Screen::Home
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => return,
        };
        let identity = target.map(|target| {
            let instance = core
                .host(target.host())
                .map(editor_core::HostData::instance);
            (target, instance)
        });
        let prompt_key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("composer-prompt"));
        let focused_now = ui
            .tree()
            .focused()
            .and_then(|node| ui.tree().get(node))
            .is_some_and(|record| record.key == Some(prompt_key));
        if self.composer_target == identity {
            self.composer_was_focused = focused_now;
            return;
        }
        let keep_focus = self.composer_was_focused || focused_now;
        self.composer_was_focused = false;
        self.composer_focus = PromptFocus::Elsewhere;
        self.dispose_composer_popups(ui);
        self.images.clear();
        self.composer_actions.borrow_mut().clear();
        self.composer_editor_dirty = true;
        self.composer_focus_pending = keep_focus;
        self.pending.insert(Sync::Mentions);
        self.composer_target = identity;
        if let Some((target, _)) = &self.composer_target {
            if let Some(owner) = &self.composer {
                owner.set_target(core, &mut self.draft_sessions, target.clone());
            } else {
                let actions = Rc::clone(&self.composer_actions);
                self.composer = Some(crate::composer::view::ComposerOwner::new(
                    core,
                    &mut self.draft_sessions,
                    target.clone(),
                    Rc::new(move |action| actions.borrow_mut().push_back(action)),
                ));
            }
        }
    }

    fn take_composer_actions(&self) -> VecDeque<crate::composer::view::ComposerAction> {
        std::mem::take(&mut *self.composer_actions.borrow_mut())
    }

    pub(crate) fn refresh_composer_mentions(
        &mut self,
        core: &mut Core,
        theme: &crate::ui::theme::ArtisanTheme,
    ) -> bool {
        if let (Some(owner), Some((target, Some(instance)))) =
            (&self.composer, &self.composer_target)
            && let Some(host) = core.host_mut_if_instance(target.host(), *instance)
        {
            if owner.wants_skill_catalog() {
                host.load_skill_catalog(false);
            }
            if let Some(config) = owner.effective_config(host) {
                if owner.wants_engine_commands() {
                    host.load_engine_commands(config.engine);
                }
                if let Some(model) = config.model.as_deref() {
                    host.ensure_model_loaded(config.engine, model);
                }
            }
            if let crate::composer::controller::ComposerTarget::Thread { thread, .. } = target
                && let Some((engine, model)) = host
                    .runs
                    .get(thread)
                    .and_then(|run| Some((run.engine, run.model.clone()?)))
            {
                host.ensure_model_loaded(engine, &model);
            }
        }
        if let Some((host_id, instance)) = self.conversation.wants_skill_catalog()
            && let Some(host) = core.host_mut_if_instance(host_id, instance)
        {
            host.load_skill_catalog(false);
        }
        if !self.pending.contains(&Sync::Mentions) {
            return false;
        }
        if let (Some(owner), Some((target, Some(instance)))) =
            (&self.composer, &self.composer_target)
            && let Some(host) = core.host_if_instance(target.host(), *instance)
        {
            owner.refresh_mentions(host, theme);
            self.pending.remove(&Sync::Mentions);
            let composer = owner.controller.borrow();
            return composer.picker.menu.is_some() || !composer.mentions.rows.is_empty();
        }
        false
    }

    fn sync_question_pages(&mut self, core: &Core) {
        if let Some(owner) = &self.composer {
            let mut composer = owner.controller.borrow_mut();
            if crate::conversation::adapter::sync_questionnaires(
                &self.conversation,
                core,
                &mut composer,
            ) {
                self.composer_editor_dirty = true;
            }
            self.conversation
                .sync_question_pages(core, &composer.questionnaire);
        }
    }

    fn route_composer_effects(
        &mut self,
        core: &mut Core,
        effects: Vec<crate::composer::view::ComposerEffect>,
    ) -> bool {
        use crate::composer::view::ComposerEffect;
        let mut changed = false;
        for effect in effects {
            match effect {
                ComposerEffect::Stopping(host, thread) => {
                    if let Some(host) = core.host_mut(&host) {
                        host.stop_optimistically(&thread);
                    }
                }
                ComposerEffect::StopFailed(host, thread) => {
                    if let Some(host) = core.host_mut(&host) {
                        host.stop_failed(&thread);
                    }
                }
                ComposerEffect::OpenSent {
                    host,
                    thread,
                    replaced,
                } => {
                    if Self::follow_sent(core, &host, &thread, &replaced) == Followed::Navigated {
                        self.sent_new_thread = Some(thread);
                    }
                }
                ComposerEffect::Stash => changed |= self.stash_draft(core),
                ComposerEffect::EditorChanged => self.composer_editor_dirty = true,
                ComposerEffect::FocusEditor => self.composer_focus_pending = true,
                ComposerEffect::NewProject => self.sidebar.add_project(core),
                ComposerEffect::RetryQuestionPage => {
                    self.conversation.question_pages.retry_question(core);
                }
                ComposerEffect::OpenQuestionSource(source) => {
                    if let (Some(owner), Some((target, Some(instance)))) =
                        (&self.composer, &self.composer_target)
                    {
                        let composer = owner.controller.borrow();
                        if self.conversation.question_pages.open_source(
                            core,
                            target.host(),
                            *instance,
                            &composer.questionnaire,
                            source,
                        ) {
                            self.question_source_revision =
                                self.question_source_revision.wrapping_add(1);
                        }
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                ComposerEffect::ChooseFiles {
                    instance,
                    generation,
                } => self.composer_file_request = Some((instance, generation)),
                effect @ (ComposerEffect::OpenImage(_)
                | ComposerEffect::CloseNote
                | ComposerEffect::RetryThreadSettings) => {
                    self.composer_effects.push(effect);
                }
            }
        }
        changed
    }

    pub(crate) fn composer_image(
        &self,
        key: u64,
    ) -> Option<(
        HostId,
        crate::core::HostInstance,
        aqua::images::ImageHandle,
        String,
    )> {
        let (target, instance) = self.composer_target.as_ref()?;
        let composer = self.composer.as_ref()?.controller.borrow();
        let image = composer
            .attachments
            .as_ref()?
            .items
            .iter()
            .find(|image| image.key == key)?
            .preview
            .clone()?;
        Some((
            target.host().clone(),
            (*instance)?,
            image,
            format!("composer-attachment-{key}"),
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn choose_composer_files(
        &mut self,
        routes: &crate::ui::dialogs::DialogRoutes,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) {
        use crate::composer::view::ComposerAction;
        let Some((instance, generation)) = self.composer_file_request.take() else {
            return;
        };
        let actions = Rc::clone(&self.composer_actions);
        let request = ctx.dialog(window, crate::ui::dialogs::attach_files_spec());
        routes.route(request, move |outcome| {
            let action = match outcome {
                aqua_protocol::DialogOutcome::Chosen(paths) => ComposerAction::PickedPaths {
                    paths: paths.into_iter().map(Into::into).collect(),
                    instance,
                    generation,
                },
                aqua_protocol::DialogOutcome::Dismissed => return,
                aqua_protocol::DialogOutcome::Failed(reason) => ComposerAction::FilePickerFailed {
                    reason,
                    instance,
                    generation,
                },
            };
            actions.borrow_mut().push_back(action);
        });
    }

    pub(crate) fn take_composer_effects(&mut self) -> Vec<crate::composer::view::ComposerEffect> {
        std::mem::take(&mut self.composer_effects)
    }

    fn dispatch_composer_actions(&mut self, core: &mut Core) -> bool {
        let mut changed = false;
        for action in self.take_composer_actions() {
            self.sync_question_pages(core);
            let question = self.composer.as_ref().and_then(|owner| {
                let composer = owner.controller.borrow();
                self.conversation
                    .question_pages
                    .current_question(&composer.questionnaire)
                    .cloned()
            });
            let (effects, action_changed) = self.composer.as_mut().map_or_else(
                || (Vec::new(), false),
                |owner| owner.dispatch_with_change(core, action, question.as_ref()),
            );
            changed |= action_changed;
            changed |= self.route_composer_effects(core, effects);
        }
        self.sync_question_pages(core);
        changed
    }

    fn handle_question_option(
        &mut self,
        core: &mut Core,
        action: crate::conversation::questions::OptionAction,
    ) -> bool {
        let Some(owner) = &self.composer else {
            return false;
        };
        let before = self
            .conversation
            .question_pages
            .options_browser()
            .map(|browser| browser.borrow().view_state());
        let composer = owner.controller.borrow();
        let action = self.conversation.question_pages.handle_option_action(
            core,
            &composer.questionnaire,
            action,
        );
        drop(composer);
        if let Some(action) = action {
            self.composer_actions.borrow_mut().push_back(action);
        }
        let changed = self.dispatch_composer_actions(core);
        changed
            || before
                != self
                    .conversation
                    .question_pages
                    .options_browser()
                    .map(|browser| browser.borrow().view_state())
    }

    fn question_source_view(
        &mut self,
        ui: &mut aqua::UiApp,
        theme: &crate::ui::theme::ArtisanTheme,
        document: aqua_text::document::SelectionDocumentId,
        selection: aqua_text::document::SelectionSourceId,
    ) -> Result<Option<aqua_ui::element::Element>, aqua_text::document::SelectionSourceError> {
        let identity = self
            .composer_target
            .as_ref()
            .and_then(|(target, instance)| {
                let owner = self.composer.as_ref()?;
                let composer = owner.controller.borrow();
                let item = composer.questionnaire.active()?.item.clone();
                let source = self
                    .conversation
                    .question_pages
                    .source_view
                    .as_ref()?
                    .window()
                    .source()
                    .clone();
                Some(QuestionSourceIdentity {
                    host: target.host().clone(),
                    instance: (*instance)?,
                    item,
                    step: composer.questionnaire.step,
                    source,
                    revision: self.question_source_revision,
                    document,
                    selection,
                })
            });
        if self.question_source.as_ref().map(|(current, _)| current) != identity.as_ref() {
            if let Some((_, old)) = self.question_source.take() {
                old.release(ui);
            }
            self.question_source_actions.borrow_mut().clear();
            self.question_source = identity.map(|identity| {
                (
                    identity,
                    crate::shell::source::SourceView::new(document, selection),
                )
            });
        }
        let Some((_, service)) = &self.question_source else {
            return Ok(None);
        };
        let Some(content) = self.conversation.question_pages.source_view.as_ref() else {
            return Ok(None);
        };
        let actions = Rc::clone(&self.question_source_actions);
        service
            .render(ui, content, theme, move |action| {
                actions.borrow_mut().push_back(action);
            })
            .map(Some)
    }

    pub(crate) const fn take_sent_new_thread(&mut self) -> Option<ThreadId> {
        self.sent_new_thread.take()
    }

    #[must_use]
    pub(crate) fn drafting_new_thread(&self) -> bool {
        self.new_thread_posting() != crate::composer::draft_session::Posting::Idle
            || self
                .composer
                .as_ref()
                .is_some_and(|owner| owner.controller.borrow().drafting())
    }

    #[must_use]
    pub(crate) fn new_thread_posting(&self) -> crate::composer::draft_session::Posting {
        self.composer
            .as_ref()
            .and_then(|owner| {
                let composer = owner.controller.borrow();
                let new_thread = matches!(
                    composer.target,
                    crate::composer::controller::ComposerTarget::NewThread { .. }
                );
                new_thread
                    .then(|| composer.session.as_ref())
                    .flatten()
                    .map(|session| {
                        session.read(editor_composer::draft_session::DraftSession::posting)
                    })
            })
            .unwrap_or(crate::composer::draft_session::Posting::Idle)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one composer content pass building questionnaires and attachments together"
    )]
    pub(crate) fn composer_content(
        &mut self,
        ui: &mut aqua::UiApp,
        theme: &crate::ui::theme::ArtisanTheme,
        reduced_motion: bool,
    ) -> Result<
        (
            Option<aqua_ui::element::Element>,
            Option<aqua_ui::element::Element>,
        ),
        crate::shell::application::BuildError,
    > {
        use crate::shell::application::BuildError;
        let (document, source) = self.selections.question;
        let source_view = self
            .question_source_view(ui, theme, document, source)
            .map_err(|source| BuildError::Selection {
                surface: "question source",
                source,
            })?;
        let browser = self.conversation.question_pages.options_browser();
        let identity = browser.as_ref().and_then(|browser| {
            let browser = browser.borrow();
            Some((browser.identity(), browser.detail()?.identity()))
        });
        if self
            .question_option_detail
            .as_ref()
            .map(|(identity, _)| identity)
            != identity.as_ref()
        {
            if let Some((_, service)) = self.question_option_detail.take() {
                service.release(ui);
            }
            self.question_option_detail_actions.borrow_mut().clear();
            self.question_option_detail = identity.map(|identity| {
                let (document, source) = self.selections.question_option_detail;
                (
                    identity,
                    crate::shell::source::SourceView::new(document, source),
                )
            });
        }
        let stored_detail = if let (Some(browser), Some((identity, service))) =
            (&browser, &self.question_option_detail)
        {
            let browser = browser.borrow();
            if let Some(content) = browser.detail() {
                let identity = *identity;
                let actions = Rc::clone(&self.question_option_detail_actions);
                Some(
                    service
                        .render(ui, content, theme, move |action| {
                            actions.borrow_mut().push_back((identity, action));
                        })
                        .map_err(|source| BuildError::Selection {
                            surface: "question option detail",
                            source,
                        })?,
                )
            } else {
                None
            }
        } else {
            None
        };
        let owner = self.composer.as_ref().ok_or(BuildError::NoComposer)?;
        let composer = owner.controller.borrow();
        let actions = Rc::clone(&self.composer_actions);
        let emit: crate::composer::view::Dispatch =
            Rc::new(move |action| actions.borrow_mut().push_back(action));
        let (options_document, options_source) = self.selections.question_options;
        let options = crate::conversation::questions::stored_options(
            &self.conversation.question_pages,
            &composer.questionnaire,
            theme,
            options_document,
            options_source,
            stored_detail,
            self.question_option_emit(),
        );
        let options = if let Some(options) = options {
            if let Some(selection) = options.selection {
                ui.register_selection_source_in(options_document, selection)
                    .map_err(|source| BuildError::Selection {
                        surface: "question options",
                        source,
                    })?;
            } else {
                ui.unregister_selection_source_in(options_document, options_source);
            }
            Some(options.element)
        } else {
            ui.unregister_selection_source_in(options_document, options_source);
            None
        };
        let question = self
            .conversation
            .question_pages
            .current_question(&composer.questionnaire);
        let questionnaires = crate::composer::view::questionnaire(
            theme,
            &composer.questionnaire,
            question,
            options,
            self.conversation.question_pages.question_error(),
            source_view,
            &emit,
        );
        let attachments = crate::composer::view::attachments(
            theme,
            &composer,
            self.clock.now(),
            reduced_motion,
            &emit,
        );
        Ok((questionnaires, attachments))
    }

    pub(crate) fn bind_question_source(
        &self,
        ctx: &aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) {
        if let (Some((_, service)), Some(content)) = (
            &self.question_source,
            &self.conversation.question_pages.source_view,
        ) {
            service.bind(content, ctx, window);
        }
        if let (Some((identity, service)), Some(browser)) = (
            &self.question_option_detail,
            self.conversation.question_pages.options_browser(),
        ) {
            let browser = browser.borrow();
            if browser.identity() == identity.0
                && let Some(content) = browser
                    .detail()
                    .filter(|content| content.identity() == identity.1)
            {
                service.bind(content, ctx, window);
            }
        }
    }

    pub(crate) fn drain_question_source(
        &mut self,
        core: &Core,
        routes: &crate::ui::dialogs::DialogRoutes,
        ctx: &mut aqua::AppCtx<'_>,
        window: aqua::prelude::AquaWindowId,
    ) -> bool {
        let mut changed = false;
        let actions = std::mem::take(&mut *self.question_source_actions.borrow_mut());
        if let (Some((_, service)), Some(content)) = (
            &mut self.question_source,
            &mut self.conversation.question_pages.source_view,
        ) {
            for action in actions {
                changed |= service.action(core, content, ctx, routes, window, action);
            }
            changed |= service.drain(core, content, ctx);
        }
        let actions = std::mem::take(&mut *self.question_option_detail_actions.borrow_mut());
        if let (Some((identity, service)), Some(browser)) = (
            &mut self.question_option_detail,
            self.conversation.question_pages.options_browser(),
        ) {
            let mut browser = browser.borrow_mut();
            if browser.identity() == identity.0
                && let Some(content) = browser
                    .detail_mut()
                    .filter(|content| content.identity() == identity.1)
            {
                for (origin, action) in actions {
                    if &origin == identity {
                        changed |= service.action(core, content, ctx, routes, window, action);
                    }
                }
                changed |= service.drain(core, content, ctx);
            }
        }
        changed
    }

    pub(crate) fn release_question_source(&mut self, ui: &mut aqua::UiApp) {
        if let Some((_, service)) = self.question_source.take() {
            service.release(ui);
        }
        self.question_source_actions.borrow_mut().clear();
    }

    pub(crate) fn release_question_options(&mut self, ui: &mut aqua::UiApp) {
        if let Some((_, service)) = self.question_option_detail.take() {
            service.release(ui);
        }
        self.question_option_detail_actions.borrow_mut().clear();
        ui.unregister_selection_source_in(
            self.selections.question_options.0,
            self.selections.question_options.1,
        );
    }

    fn question_option_emit(&self) -> Rc<dyn Fn(crate::conversation::questions::OptionAction)> {
        let actions = Rc::clone(&self.question_option_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub fn sidebar_emit(&self) -> Rc<dyn Fn(crate::sidebar::view::ViewAction)> {
        let actions = Rc::clone(&self.sidebar_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    fn usage_emit(&self) -> Rc<dyn Fn(crate::sidebar::usage::view::Action)> {
        let actions = Rc::clone(&self.usage_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub(crate) fn settings_sidebar_view(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
        page: SettingsPage,
        list: SettingsList,
    ) -> aqua_ui::element::Element {
        let SettingsList { results, chosen } = list;
        let pages = Rc::clone(&self.settings_pages);
        let open: Rc<dyn Fn(SettingsPage)> = Rc::new(move |page| {
            chosen();
            pages.borrow_mut().push_back(page);
        });
        let navigation = results.unwrap_or_else(|| {
            crate::sidebar::settings_nav::build(
                core.active_host(),
                (!self.settings.searching()).then_some(page),
                theme,
                &open,
            )
        });
        crate::shell::settings_frame::settings_rail(
            theme,
            crate::settings::view::search_editor(&self.settings, theme, self.settings_emit()),
            navigation,
        )
    }

    pub(crate) fn usage_view(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
        card_width: f32,
    ) -> aqua_ui::element::Element {
        crate::sidebar::usage::view::build(
            &self.usage,
            core,
            theme,
            self.clock.timestamp(),
            &self.usage_emit(),
            card_width,
        )
    }

    pub fn marketplace_emit(&self) -> Rc<dyn Fn(crate::marketplace::view::ViewAction)> {
        let actions = Rc::clone(&self.marketplace_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    fn home_emit(&self) -> Rc<dyn Fn(crate::settings::view::ViewAction)> {
        let actions = Rc::clone(&self.home_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub(super) fn history_footer(
        &self,
        core: &Core,
        host: &crate::core::HostData,
        theme: &crate::ui::theme::ArtisanTheme,
    ) -> Option<aqua_ui::element::Element> {
        let thread = core.workspace_screen().thread()?;
        if !core.daemon_enabled() || thread.is_daemon() || host.is_waiting(thread) {
            return None;
        }
        let actions = Rc::clone(&self.composer_actions);
        Some(super::daemon::history(
            host,
            host.threads.get(thread)?,
            theme,
            &self.sidebar_emit(),
            &self.daemon_quote,
            move || {
                actions
                    .borrow_mut()
                    .push_back(crate::composer::view::ComposerAction::Stop);
            },
        ))
    }

    pub(crate) fn home_view(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
        clearance: crate::shell::duo::Clearance,
    ) -> aqua_ui::element::Element {
        if let Some(host) = core.daemon_host() {
            return super::daemon::home(
                core,
                host,
                theme,
                clearance,
                &self.sidebar_emit(),
                &self.daemon_quote,
            );
        }
        crate::shell::view::home(
            theme,
            crate::settings::account_view::forges(core, theme, &self.home_emit()),
            clearance,
        )
    }

    pub(crate) fn settings_emit(&self) -> Rc<dyn Fn(crate::settings::view::ViewAction)> {
        let actions = Rc::clone(&self.settings_actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub(crate) fn dispatch_sidebar_actions(&mut self, core: &mut Core) -> bool {
        let mut changed = false;
        let sidebar = std::mem::take(&mut *self.sidebar_actions.borrow_mut());
        for action in sidebar {
            if let crate::sidebar::view::ViewAction::SetDarkMode(dark) = &action {
                self.theme_transition = Some(*dark);
            }
            changed |= crate::sidebar::view::dispatch(&mut self.sidebar, core, action);
        }
        changed
    }

    pub fn dispatch_actions(&mut self, core: &mut Core) -> Invalidation {
        let mut causes = Invalidation::default();
        let options = std::mem::take(&mut *self.question_option_actions.borrow_mut());
        for action in options {
            causes.note(
                Cause::ComposerState,
                self.handle_question_option(core, action),
            );
        }
        causes.note(Cause::ComposerState, self.dispatch_composer_actions(core));
        causes.note(Cause::SidebarActions, self.dispatch_sidebar_actions(core));
        let usage = std::mem::take(&mut *self.usage_actions.borrow_mut());
        for action in usage {
            causes.note(
                Cause::PageActions,
                crate::sidebar::usage::view::dispatch(&mut self.usage, core, action),
            );
        }
        let marketplace = std::mem::take(&mut *self.marketplace_actions.borrow_mut());
        for action in marketplace {
            if matches!(
                action,
                crate::marketplace::view::ViewAction::SearchKey(
                    crate::ui::text::ListKey::Up | crate::ui::text::ListKey::Down
                )
            ) {
                self.marketplace_reveal_pending = true;
            }
            causes.note(
                Cause::PageActions,
                crate::marketplace::view::dispatch(&mut self.marketplace, core, action),
            );
        }
        let home = std::mem::take(&mut *self.home_actions.borrow_mut());
        for action in home {
            self.settings_platform_effects
                .extend(SettingsPlatformEffect::of(core, &action));
            causes.note(
                Cause::PageActions,
                crate::settings::view::dispatch(&mut self.home, core, action),
            );
        }
        let pages = std::mem::take(&mut *self.settings_pages.borrow_mut());
        for page in pages {
            causes.note(Cause::SettingsActions, self.settings.clear_search());
            core.navigate(Screen::Settings(page));
        }
        let settings = std::mem::take(&mut *self.settings_actions.borrow_mut());
        for action in settings {
            if let crate::settings::view::ViewAction::SetDarkMode(dark) = &action {
                self.theme_transition = Some(*dark);
            }
            self.settings_platform_effects
                .extend(SettingsPlatformEffect::of(core, &action));
            causes.note(
                Cause::SettingsActions,
                crate::settings::view::dispatch(&mut self.settings, core, action),
            );
        }
        causes
    }

    pub(crate) fn take_settings_platform_effects(&mut self) -> Vec<SettingsPlatformEffect> {
        std::mem::take(&mut self.settings_platform_effects)
    }

    pub fn take_theme_transition(&mut self) -> Option<bool> {
        self.theme_transition.take()
    }

    pub fn follow_sent(
        core: &mut Core,
        host: &HostId,
        thread: &ThreadId,
        replaced: &[ThreadId],
    ) -> Followed {
        let composing = match core.workspace_screen() {
            Screen::NewThread { host: shown, .. } => shown == host,
            Screen::Thread {
                host: shown,
                thread: open,
            } => shown == host && replaced.contains(open),
            Screen::Home
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => false,
        };
        let sent = Screen::Thread {
            host: host.clone(),
            thread: thread.clone(),
        };
        match (composing, core.screen()) {
            (false, _) => Followed::Stayed,
            (true, Screen::Settings(_)) => {
                core.show_behind_settings(sent);
                Followed::BehindSettings
            }
            (true, _) => {
                core.navigate(sent);
                Followed::Navigated
            }
        }
    }

    fn apply_daemon_quote(&mut self, core: &Core) -> bool {
        let Some(draft) = self.daemon_quote.borrow_mut().take() else {
            return false;
        };
        if !draft.current(core) {
            return false;
        }
        if !self.composer.as_ref().is_some_and(|owner| {
            let composer = owner.controller.borrow();
            draft.matches(&composer.target) && composer.draft_editable()
        }) {
            *self.daemon_quote.borrow_mut() = Some(draft);
            return false;
        }
        self.quote_in_composer(&draft.text);
        true
    }

    pub fn drain_domains(
        &mut self,
        core: &mut Core,
        assets: &aqua::images::ImageAssets,
    ) -> Invalidation {
        let conversation_changed = self.conversation.drain(core);
        let question_changed = self.conversation.question_pages.drain(core);
        self.sync_question_pages(core);
        let mut accepted = None;
        let mut composer_changed = false;
        if let Some(owner) = &mut self.composer {
            let target = owner.controller.borrow().target.clone();
            let result = owner.drain_async(core, assets);
            composer_changed = result.changed;
            for event in result.events {
                match event {
                    crate::composer::persistence::SessionEvent::Accepted { thread, .. } => {
                        accepted = Some((target.clone(), thread));
                        self.composer_editor_dirty = true;
                    }
                    crate::composer::persistence::SessionEvent::HandedBack { .. }
                    | crate::composer::persistence::SessionEvent::Changed
                    | crate::composer::persistence::SessionEvent::ImageAdopted(_) => {
                        self.composer_editor_dirty = true;
                    }
                }
            }
            composer_changed |= self.route_composer_effects(core, result.effects);
        }
        composer_changed |= self.apply_daemon_quote(core);
        let drafts_changed = self.sync_drafts(core);
        if let Some((target, thread)) = accepted {
            if matches!(
                target,
                crate::composer::controller::ComposerTarget::NewThread { .. }
            ) {
                self.pending.insert(Sync::Composer);
                core.wake();
            }
            if core.workspace_screen().thread() == Some(&thread) {
                self.conversation.follow_sent(core);
            }
        }
        self.sync_question_pages(core);
        self.observe_titles(core);
        let now = self.clock.timestamp();
        let revision = self.sidebar.picker_revision();
        let sidebar = if Self::sidebar_shown(core) {
            self.sidebar.drain(core, now)
        } else {
            self.sidebar.drain_hidden(core)
        };
        let picker_changed = revision != self.sidebar.picker_revision();
        let usage = self.usage.drain(core);
        let marketplace = self.marketplace.drain(core);
        let settings = self.settings.drain(core);
        let home = self.home.drain(core);
        let images_changed = self.images.drain(assets) | self.images.poll_assets();
        let mut causes = Invalidation::default();
        causes.note(Cause::ConversationState, conversation_changed);
        causes.note(Cause::ConversationImages, images_changed);
        causes.note(Cause::ComposerState, composer_changed);
        causes.note(Cause::QuestionPages, question_changed);
        causes.note(Cause::SidebarState, sidebar || drafts_changed);
        causes.note(Cause::SidebarPicker, picker_changed);
        causes.note(Cause::PageState, usage || marketplace || home);
        causes.note(Cause::SettingsState, settings);
        causes
    }

    fn observe_titles(&mut self, core: &Core) {
        let Some(host) = core.active_host() else {
            return;
        };
        let now = core.clock().now();
        match std::mem::replace(&mut self.title_sync, TitleSync::Threads(BTreeSet::new())) {
            TitleSync::Threads(threads) => {
                for thread in threads.iter().filter_map(|id| host.threads.get(id)) {
                    self.titles
                        .observe(&thread.id, thread.title.as_deref(), now);
                }
            }
            TitleSync::All =>
            {
                #[expect(
                    clippy::iter_over_hash_type,
                    reason = "each title advances independently at the same timestamp"
                )]
                for thread in host.threads.values() {
                    self.titles
                        .observe(&thread.id, thread.title.as_deref(), now);
                }
            }
        }
    }

    pub(crate) fn sync_editor_ui(&mut self, ui: &mut aqua::UiApp, settings_visible: bool) {
        if self.composer_editor_dirty
            && let Some(owner) = &self.composer
            && let Some(key) = owner.editor.text_key()
            && let Some(node) = keyed_node(ui, key)
        {
            owner.editor.sync(ui.tree_mut(), node);
            self.composer_editor_dirty = false;
        }
        self.composer_focus = self.composer_focus.observe(ui);
        if self.composer_focus == PromptFocus::Returning {
            self.composer_focus = PromptFocus::Elsewhere;
            self.composer_focus_pending = true;
        }
        if !self.composer_editor_dirty
            && self.composer_focus_pending
            && ui.focus_key("composer-prompt")
        {
            self.composer_focus_pending = false;
            self.composer_focus = self.composer_focus.observe(ui);
        }
        if settings_visible {
            self.settings.sync_editors(ui);
        } else {
            self.home.sync_editors(ui);
        }
    }

    pub(crate) fn sync_marketplace_ui(&mut self, ui: &mut aqua::UiApp) {
        let requested = self.marketplace.take_focus_request();
        self.marketplace_focus_pending |= requested && !cfg!(target_os = "ios");
        if self.marketplace_focus_pending && ui.focus_key("marketplace-search") {
            self.marketplace_focus_pending = false;
        }
        if self.marketplace_reveal_pending {
            if let Some(index) = self.marketplace.selected_entry_index() {
                if ui.reveal_collection_item("marketplace-list", index) {
                    self.marketplace_reveal_pending = false;
                }
            } else {
                self.marketplace_reveal_pending = false;
            }
        }
    }

    pub(crate) fn marketplace_view(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
    ) -> aqua_ui::element::Element {
        crate::marketplace::view::build(&self.marketplace, core, theme, self.marketplace_emit())
    }

    pub(crate) fn load_artwork(
        &mut self,
        assets: &aqua::images::ImageAssets,
        selected: editor_core::DisplayedArtwork,
    ) {
        let open = self.settings.artwork_select.borrow().is_open();
        for artwork in editor_core::Artwork::ALL {
            if !open && selected != editor_core::DisplayedArtwork::Shown(artwork) {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) =
                self.settings.artwork_thumbnails.entry(artwork)
            {
                match crate::frame::imprint::load(assets, artwork) {
                    Ok(image) => {
                        slot.insert(image);
                    }
                    Err(error) => {
                        tracing::warn!(error = %diagnostics::chain(&error), "could not show the artwork thumbnail");
                    }
                }
            }
        }
    }

    pub(crate) fn settings_view(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
        build: &crate::settings::about::BuildInfo,
        account: Option<&crate::ui::chrome::account::Account>,
    ) -> aqua_ui::element::Element {
        crate::settings::view::build_with_account(
            &self.settings,
            core,
            theme,
            build,
            account,
            self.settings_emit(),
        )
    }

    pub(crate) fn open_palette(&mut self, core: &Core) {
        if self.palette.is_none() {
            self.palette = Some(Palette::default());
            self.refresh_palette(core);
        }
    }

    pub(crate) fn dismiss_palette(&mut self) {
        self.palette = None;
    }

    pub(crate) fn search_palette(&mut self, core: &Core, query: String) {
        if let Some(palette) = &mut self.palette {
            let hosts = core
                .hosts()
                .filter(|(_, host)| host.is_live())
                .map(|(config, host)| SearchHost {
                    id: config.id.clone(),
                    name: config.name.clone(),
                    client: host.client.clone(),
                    instance: host.instance(),
                })
                .collect();
            palette.start_search(query, hosts);
        }
        self.refresh_palette(core);
    }

    pub(crate) fn drain_palette(&mut self, core: &Core) -> bool {
        let changed = self.pending.remove(&Sync::Palette)
            | self
                .palette
                .as_mut()
                .is_some_and(|palette| palette.drain(core));
        if changed {
            self.refresh_palette(core);
        }
        changed
    }

    fn refresh_palette(&mut self, core: &Core) {
        if let Some(palette) = &mut self.palette {
            let active = core.active_host().map(|host| &host.id);
            let hosts: Vec<_> = core
                .hosts()
                .filter(|(_, host)| host.outage().is_none())
                .map(|(config, host)| HostSnapshot {
                    id: &config.id,
                    name: &config.name,
                    instance: host.instance(),
                    threads: &host.threads,
                    projects: &host.projects,
                })
                .collect();
            palette.refresh(active, core.daemon_enabled(), &hosts);
        }
    }

    pub(crate) fn new_thread(core: &mut Core) {
        let screen = core
            .active_host()
            .map_or(Screen::Home, |host| Screen::NewThread {
                host: host.id.clone(),
                project: None,
            });
        core.navigate(screen);
    }

    pub(crate) fn open_settings(core: &mut Core) {
        core.navigate(Screen::Settings(if core.daemon_enabled() {
            SettingsPage::Daemon
        } else {
            SettingsPage::General
        }));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptFocus {
    Elsewhere,
    Typing,
    Parked,
    Returning,
}

impl PromptFocus {
    fn observe(self, ui: &aqua::UiApp) -> Self {
        let prompt = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("composer-prompt"));
        let mounted = ui.tree().sole_node_with_key(prompt).is_some();
        let focused = ui
            .tree()
            .focused()
            .and_then(|node| ui.tree().get(node))
            .is_some_and(|record| record.key == Some(prompt));
        match (self, mounted, focused) {
            (_, true, true) => Self::Typing,
            (Self::Typing | Self::Parked, false, _) => Self::Parked,
            (Self::Parked, true, false) => Self::Returning,
            (Self::Elsewhere | Self::Typing | Self::Returning, _, _) => Self::Elsewhere,
        }
    }
}

fn keyed_node(ui: &aqua::UiApp, key: aqua_ui::element::Key) -> Option<aqua_core::NodeId> {
    let hash = aqua_ui::tree::hash_key(key);
    ui.tree().sole_node_with_key(hash)
}

fn keyed_descendant(
    ui: &aqua::UiApp,
    root: aqua_core::NodeId,
    key: aqua_ui::element::Key,
) -> Option<aqua_core::NodeId> {
    let hash = aqua_ui::tree::hash_key(key);
    let mut pending = vec![root];
    let mut found = None;
    while let Some(node) = pending.pop() {
        let record = ui.tree().get(node)?;
        if record.key == Some(hash) && found.replace(node).is_some() {
            return None;
        }
        pending.extend(record.children.iter().copied());
    }
    found
}

fn workspace_sidebar() -> crate::sidebar::controller::Sidebar {
    let sidebar = crate::sidebar::controller::Sidebar::new();
    #[cfg(all(not(target_arch = "wasm32"), feature = "capture"))]
    if std::env::var_os("ARTISAN_EDITOR_SCRIPT").is_some() {
        return sidebar;
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    let sidebar = match std::env::current_exe() {
        Ok(executable) => sidebar.with_system_dialogs(executable),
        Err(error) => {
            tracing::warn!(%error, "Could not locate the Editor to launch a project dialog");
            sidebar
        }
    };
    sidebar
}

fn popup_anchor(kind: crate::composer::view::PopupKind, ui: &aqua::UiApp) -> &'static str {
    use crate::composer::view::PopupKind;
    match kind {
        PopupKind::Model => "composer-model",
        PopupKind::Project => "composer-project",
        PopupKind::Host => "composer-host",
        PopupKind::Mentions => mention_anchor(ui),
    }
}

fn model_popup(
    owner: &crate::composer::view::ComposerOwner,
    ui: &aqua::UiApp,
    theme: &crate::ui::theme::ArtisanTheme,
    host: &editor_core::HostData,
    assets: &aqua::images::ImageAssets,
    now: web_time::Instant,
) -> Option<aqua_ui::element::Element> {
    match owner.model_menu(
        theme,
        host,
        ui.overlay_area().size(),
        crate::shell::wheel::kept_offset(ui, crate::ui::scroll::MODEL_MENU).y,
        assets,
        now,
    ) {
        Ok(content) => Some(content),
        Err(error) => {
            tracing::warn!(%error, "could not build composer model menu");
            None
        }
    }
}

pub(crate) fn sync_model_options(
    owner: &mut crate::composer::view::ComposerOwner,
    ui: &mut aqua::UiApp,
    theme: &crate::ui::theme::ArtisanTheme,
    host: &editor_core::HostData,
    at: f64,
) {
    if let Err(error) = owner.sync_model_options(ui, theme, host, at) {
        tracing::warn!(error = %diagnostics::chain(&error), "could not synchronize composer model options");
    }
}

fn mention_anchor(ui: &aqua::UiApp) -> &'static str {
    match keyed_node(ui, "composer-tab-card-body".into()) {
        Some(_) => "composer-tab-card-body",
        None => "composer",
    }
}

#[cfg(test)]
#[path = "../../tests/shell/drain_coalescing.rs"]
mod drain_coalescing_tests;
