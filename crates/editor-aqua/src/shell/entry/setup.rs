use super::{Core, Entry, EntryGate, Screen};
use crate::core::{HostId, LocalForge, Problem};
use crate::ui::text::{Editor, Mode};
use aqua::Instant;
use artisan_api::{EngineCommand, EngineId, InstallState, Permissions, ProjectId, SettingOwner};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

mod intro;
mod save;
mod view;

pub(crate) use intro::Wake;
use intro::{Intro, Scene};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Start,
    Welcome,
    Choice,
    SignIn,
    Computer,
    Restore,
    Engines,
    Features,
    Speech,
    ComputerUse,
    Defaults,
    Project,
    Saving,
    Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Feature {
    Voice,
    Notifications,
    Suggestions,
    Resume,
    ComputerUse,
    Telemetry,
}

impl Feature {
    const ALL: [Self; 6] = [
        Self::Voice,
        Self::Notifications,
        Self::Suggestions,
        Self::Resume,
        Self::ComputerUse,
        Self::Telemetry,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::Voice => "voice_enabled",
            Self::Notifications => "notifications",
            Self::Suggestions => "suggestions",
            Self::Resume => "continue_after_restart",
            Self::ComputerUse => "computer_use",
            Self::Telemetry => "telemetry",
        }
    }

    fn read(self, core: &Core) -> bool {
        let decl = artisan_api::switch_decl(self.key());
        let value = match decl.owner {
            SettingOwner::Editor => core.settings().get(decl.key),
            SettingOwner::Forge => core.active_host().and_then(|host| host.setting(decl.key)),
        };
        decl.switch(value).on()
    }
}

#[derive(Clone, Debug, Default)]
enum Destination {
    #[default]
    Workspace,
    Folder,
    Project(ProjectId),
}

#[derive(Clone, Debug)]
enum Action {
    Local,
    Back,
    Next,
    Pair,
    #[cfg(not(target_arch = "wasm32"))]
    ConfirmVoice(Option<crate::settings::view::VoiceSetup>),
    DeclineComputerUse,
    Refresh,
    Prefer(EngineId),
    Permissions(Permissions),
    Install(EngineId),
    Enable(EngineId),
    Feature(Feature, bool),
    Open(Destination),
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Enrollment {
    #[default]
    Waiting,
    Claiming,
    Confirming,
}

impl Enrollment {
    fn automatic(self, forge: &LocalForge) -> bool {
        matches!(
            (self, forge),
            (Self::Waiting, LocalForge::Unenrolled) | (Self::Claiming, LocalForge::Claimed { .. })
        )
    }
}

pub(crate) struct Setup {
    pub(super) page: Page,
    previewing: bool,
    intro: Intro,
    scene: Scene,
    action: Rc<RefCell<Option<Action>>>,
    instructions: Rc<RefCell<Editor>>,
    selected: BTreeSet<EngineId>,
    preferred: Option<EngineId>,
    permissions: Permissions,
    features: BTreeMap<Feature, bool>,
    enrollment: Enrollment,
    loading_problem: Option<Problem>,
    save: save::Progress,
    reveal: Cell<bool>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            page: Page::Start,
            previewing: false,
            intro: Intro::Waiting,
            scene: Scene::default(),
            action: Rc::default(),
            instructions: Rc::new(RefCell::new(Editor::new("", Mode::Prompt))),
            selected: BTreeSet::new(),
            preferred: None,
            permissions: Permissions::Auto,
            features: BTreeMap::new(),
            enrollment: Enrollment::Waiting,
            loading_problem: None,
            save: save::Progress::Idle,
            reveal: Cell::new(false),
        }
    }
}

impl Setup {
    pub(super) fn begin(core: &Core) -> Self {
        let page = match core.entry_gate() {
            EntryGate::Restoring => Page::SignIn,
            EntryGate::SignedOut
                if cfg!(any(
                    target_arch = "wasm32",
                    target_os = "ios",
                    feature = "qualification"
                )) || core.account().upgrading()
                    || !matches!(core.account().phase(), crate::core::AccountPhase::SignedOut) =>
            {
                Page::SignIn
            }
            EntryGate::SignedOut => Page::Welcome,
            EntryGate::Ready { .. } | EntryGate::Local
                if (cfg!(any(
                    target_arch = "wasm32",
                    target_os = "ios",
                    feature = "test-support"
                )) && !core.account().is_local()
                    && !core.account().upgrading())
                    || core.account().setup_complete() =>
            {
                Page::Workspace
            }
            EntryGate::Local | EntryGate::Ready { .. } => Page::Computer,
        };
        Self {
            page,
            ..Self::default()
        }
    }

    #[cfg(all(windows, feature = "capture"))]
    pub(crate) fn start_here(&mut self) {
        *self = Self {
            page: Page::Welcome,
            ..Self::default()
        };
    }

    pub(crate) fn visible(&self) -> bool {
        !matches!(self.page, Page::Start | Page::Workspace)
    }

    pub(super) fn begin_again(&self, core: &Core) -> Self {
        let next = Self::begin(core);
        match (self.page, next.page) {
            (Page::Start, _) => next,
            (_, Page::Welcome) => Self {
                page: Page::Choice,
                ..next
            },
            (_, _) => next,
        }
    }

    pub(crate) fn play_intro(&mut self, now: Instant, reduced: bool) -> (bool, Option<Wake>) {
        let before = (self.page, self.scene);
        self.intro = match self.page {
            Page::Welcome => self.intro.play(now, reduced),
            Page::Choice => self.intro.settle(now),
            Page::Start
            | Page::SignIn
            | Page::Computer
            | Page::Restore
            | Page::Engines
            | Page::Features
            | Page::Speech
            | Page::ComputerUse
            | Page::Defaults
            | Page::Project
            | Page::Saving
            | Page::Workspace => return (false, None),
        };
        if self.page == Page::Welcome && self.intro.greeted(now) {
            self.page = Page::Choice;
            self.intro = self.intro.settle(now);
        }
        self.scene = self.intro.scene(now);
        (before != (self.page, self.scene), self.intro.wake(now))
    }

    pub(super) fn previewing(&self) -> bool {
        self.previewing
    }

    pub(crate) fn signing_in(&self) -> bool {
        self.page == Page::SignIn
    }

    pub(crate) fn speech(&self) -> bool {
        self.page == Page::Speech
    }

    pub(super) fn theme_changed(&self) {
        self.reveal.set(true);
    }

    pub(crate) fn take_reveal(&self) -> bool {
        self.reveal.take()
    }

    fn feature(&self, core: &Core, feature: Feature) -> bool {
        self.features
            .get(&feature)
            .copied()
            .unwrap_or_else(|| feature.read(core))
    }

    fn previous(&self, core: &Core) -> Page {
        match self.page {
            Page::SignIn => Page::Choice,
            Page::Features => Page::Engines,
            Page::Defaults if self.feature(core, Feature::ComputerUse) => Page::ComputerUse,
            Page::ComputerUse | Page::Defaults if self.feature(core, Feature::Voice) => {
                Page::Speech
            }
            Page::Speech | Page::ComputerUse | Page::Defaults => Page::Features,
            Page::Project => Page::Defaults,
            Page::Saving => Page::Project,
            Page::Engines
            | Page::Computer
            | Page::Restore
            | Page::Welcome
            | Page::Choice
            | Page::Workspace
            | Page::Start => self.page,
        }
    }

    fn next(&self, core: &Core) -> Page {
        match self.page {
            Page::Choice => Page::SignIn,
            Page::Engines => Page::Features,
            Page::Features if self.feature(core, Feature::Voice) => Page::Speech,
            Page::Features | Page::Speech if self.feature(core, Feature::ComputerUse) => {
                Page::ComputerUse
            }
            Page::Features | Page::Speech | Page::ComputerUse => Page::Defaults,
            Page::Defaults => Page::Project,
            Page::Start
            | Page::Welcome
            | Page::SignIn
            | Page::Computer
            | Page::Restore
            | Page::Saving
            | Page::Project
            | Page::Workspace => self.page,
        }
    }

    #[cfg(all(windows, feature = "capture"))]
    pub(crate) fn preview(&mut self, page: Page) {
        self.previewing = true;
        self.page = page;
        self.selected = BTreeSet::from([EngineId::Claude, EngineId::Codex]);
        self.preferred = Some(EngineId::Codex);
        if matches!(page, Page::Speech | Page::Defaults | Page::Project) {
            self.features.insert(Feature::Voice, true);
        }
        if page == Page::ComputerUse {
            self.features.insert(Feature::ComputerUse, true);
        }
    }
}

impl Entry {
    fn show_setup(&mut self, core: &mut Core, page: Page) {
        if self.setup.speech() && page != Page::Speech {
            #[cfg(not(target_arch = "wasm32"))]
            self.controller.leave_speech();
        }
        self.setup.page = page;
        if page == Page::Speech {
            #[cfg(not(target_arch = "wasm32"))]
            self.controller.enter_speech();
        }
        if page == Page::Engines {
            self.controller.sync(core);
            for engine in EngineId::ALL {
                self.controller.engines.prepare(engine);
            }
        }
    }

    fn install_selected(&mut self, core: &mut Core, engine: EngineId) {
        use crate::settings::view::{ViewAction, dispatch};
        self.setup.selected.insert(engine);
        self.setup.preferred.get_or_insert(engine);
        dispatch(
            &mut self.controller,
            core,
            ViewAction::EngineAction(engine, EngineCommand::Install {}),
        );
    }

    fn pair(&mut self, core: &mut Core) {
        if self.setup.loading_problem.take().is_some() {
            let local = if core.account().is_local() {
                Some(HostId::local())
            } else if let LocalForge::Enrolled { machine_id } = core.account().local_forge() {
                Some(HostId(machine_id))
            } else {
                None
            };
            if let Some(host) = local.and_then(|id| core.host_mut(&id)) {
                if host.prompt_load().error.is_some() {
                    host.load_prompt(true);
                }
                if host.catalog_load().error.is_some() {
                    host.load_skill_catalog(true);
                }
            }
        }
        if core.account().is_local() {
            core.connect_machine(&HostId::local().0);
            return;
        }
        match core.account().local_forge() {
            LocalForge::Unenrolled | LocalForge::Revoked { .. } => {
                self.setup.enrollment = Enrollment::Claiming;
                let name = core.device_name().to_owned();
                core.account_mut().enroll_named(Some(name));
            }
            LocalForge::Claimed { .. } => {
                self.setup.enrollment = Enrollment::Confirming;
                core.account_mut().confirm_forge();
            }
            LocalForge::Unknown | LocalForge::Pending => core.account_mut().refresh_local_forge(),
            LocalForge::Enrolled { machine_id } => core.connect_machine(&machine_id),
            LocalForge::OtherAccount => core.account_mut().sign_out(),
        }
    }

    pub(super) fn local_setup(&mut self, core: &mut Core) -> bool {
        if self.setup.previewing {
            return false;
        }
        match self.setup.page {
            Page::Saving => self.poll_save(core),
            Page::Restore => self.restore_ready(core),
            Page::Computer => self.prepare_computer(core),
            Page::Start
            | Page::Workspace
            | Page::SignIn
            | Page::Welcome
            | Page::Choice
            | Page::Engines
            | Page::Features
            | Page::Speech
            | Page::ComputerUse
            | Page::Defaults
            | Page::Project => false,
        }
    }

    fn prepare_computer(&mut self, core: &mut Core) -> bool {
        if core.account().is_local() {
            if core.account().setup_complete() {
                if core
                    .active_host()
                    .is_some_and(crate::core::HostData::is_live)
                {
                    self.show_setup(core, Page::Workspace);
                    return true;
                }
                return false;
            }
            return self.read_workspace(core, HostId::local(), false);
        }
        if core.account().pairing() {
            return false;
        }
        let forge = core.account().local_forge();
        if self.setup.enrollment.automatic(&forge)
            && core.account().last_error().is_none()
            && matches!(
                core.account().phase(),
                crate::core::AccountPhase::Authenticated { verified: true, .. }
            )
        {
            self.pair(core);
            return true;
        }
        match forge {
            LocalForge::Enrolled { machine_id } => {
                let Some(fleet) = core.account().fleet() else {
                    return false;
                };
                self.read_workspace(core, HostId(machine_id), fleet.preferences.setup_complete())
            }
            LocalForge::Unknown
            | LocalForge::Claimed { .. }
            | LocalForge::Unenrolled
            | LocalForge::Pending
            | LocalForge::Revoked { .. }
            | LocalForge::OtherAccount => false,
        }
    }

    fn read_workspace(&mut self, core: &mut Core, id: HostId, restore: bool) -> bool {
        let Some(host) = core.host(&id).filter(|host| host.is_live()) else {
            return false;
        };
        let need_skills = !restore && !core.account().is_local() && host.skill_catalog().is_none();
        let need_prompt = !restore && host.global_prompt.is_none();
        if let Some(error) = host
            .prompt_load()
            .error
            .as_ref()
            .filter(|_| need_prompt)
            .or_else(|| host.catalog_load().error.as_ref().filter(|_| need_skills))
        {
            let first = self.setup.loading_problem.is_none();
            self.setup.loading_problem = Some(error.clone());
            return first;
        }
        if need_skills || need_prompt {
            let host = core
                .host_mut(&id)
                .expect("invariant: the local Forge is live");
            if need_skills {
                host.load_skill_catalog(false);
            }
            if need_prompt {
                host.load_prompt(false);
            }
            return false;
        }
        let installed: BTreeSet<_> = EngineId::ALL
            .into_iter()
            .filter(|engine| {
                host.engines.get(engine).is_some_and(|s| {
                    matches!(
                        s.install,
                        InstallState::Installed { .. }
                            | InstallState::Downloading { .. }
                            | InstallState::Verifying { .. }
                    )
                })
            })
            .collect();
        self.setup.selected = installed
            .iter()
            .copied()
            .filter(|engine| {
                artisan_api::switch_decl(engine.enabled_setting())
                    .switch(host.setting(engine.enabled_setting()))
                    .on()
            })
            .collect();
        let prior = host.settings.default_engine_config();
        self.setup.preferred = prior
            .map(|config| config.engine)
            .filter(|engine| self.setup.selected.contains(engine))
            .or_else(|| self.setup.selected.first().copied());
        if let Some(config) = prior {
            self.setup.permissions = config.permissions;
        }
        if let Some(prompt) = &host.global_prompt {
            self.setup.instructions.borrow_mut().set_text(&prompt.text);
        }
        if core.active_host().is_none_or(|host| host.id != id) {
            core.navigate(Screen::NewThread {
                host: id,
                project: None,
            });
        }
        self.controller.sync(core);
        if restore {
            let preferences = &core
                .account()
                .fleet()
                .expect("invariant: restoring a saved fleet")
                .preferences;
            self.setup.selected = EngineId::ALL
                .into_iter()
                .filter(|&engine| preferences.selected(engine))
                .collect();
            self.show_setup(core, Page::Restore);
            for &engine in self.setup.selected.clone().difference(&installed) {
                self.install_selected(core, engine);
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.controller.restore_speech(core);
        } else if core.account().upgrading() {
            self.save_setup(core, Destination::Workspace);
        } else {
            self.show_setup(core, Page::Engines);
            self.refresh_accounts(core);
        }
        true
    }

    fn refresh_accounts(&mut self, core: &mut Core) {
        use crate::settings::view::{ViewAction, dispatch};
        use artisan_api::{DiscoveryState, SignInState};
        for engine in EngineId::ALL {
            let stale = core
                .active_host()
                .and_then(|host| host.engines.get(&engine))
                .is_some_and(|status| {
                    matches!(status.install, InstallState::Installed { .. })
                        && !matches!(status.sign_in, SignInState::LoggingIn { .. })
                        && !matches!(
                            status.discovery,
                            DiscoveryState::Fresh { .. } | DiscoveryState::Refreshing { .. }
                        )
                });
            if stale {
                dispatch(
                    &mut self.controller,
                    core,
                    ViewAction::EngineAction(engine, EngineCommand::Refresh {}),
                );
            }
        }
    }

    fn restore_ready(&mut self, core: &mut Core) -> bool {
        let Some(host) = core.active_host().filter(|host| host.is_live()) else {
            return false;
        };
        if self.setup.selected.iter().all(|engine| {
            host.engines
                .get(engine)
                .is_some_and(|s| matches!(s.install, InstallState::Installed { .. }))
        }) {
            self.finish_setup(core, Destination::Workspace);
            return true;
        }
        false
    }

    fn back(&mut self, core: &mut Core) {
        if !self.setup.previewing {
            match self.setup.page {
                Page::SignIn if core.account().upgrading() => {
                    core.account_mut().sign_out();
                    return;
                }
                Page::SignIn => {
                    core.account_mut().dismiss_error();
                    self.sign_in.problem = None;
                }
                Page::Computer if core.account().is_local() && core.account().setup_complete() => {
                    core.account_mut().upgrade();
                    return;
                }
                Page::Computer | Page::Engines if core.account().is_local() => {
                    core.account_mut().cancel_local_setup();
                    return;
                }
                Page::Computer | Page::Engines => {
                    core.account_mut().sign_out();
                    return;
                }
                Page::Restore
                | Page::Choice
                | Page::Welcome
                | Page::Features
                | Page::ComputerUse
                | Page::Speech
                | Page::Defaults
                | Page::Project
                | Page::Saving
                | Page::Start
                | Page::Workspace => {}
            }
        }
        let page = self.setup.previous(core);
        self.show_setup(core, page);
    }

    pub(super) fn setup_actions(&mut self, core: &mut Core) -> bool {
        let action = self.setup.action.take();
        let Some(action) = action else {
            return false;
        };
        match action {
            Action::Local => {
                if self.setup.previewing {
                    self.show_setup(core, Page::Engines);
                } else {
                    core.account_mut().use_local();
                }
            }
            Action::Back => self.back(core),
            Action::Next => {
                let page = self.setup.next(core);
                self.show_setup(core, page);
            }
            Action::Pair => self.pair(core),
            #[cfg(not(target_arch = "wasm32"))]
            Action::ConfirmVoice(choice) => {
                let next = self.setup.next(core);
                self.show_setup(core, next);
                match choice {
                    Some(setup) => self.controller.confirm_voice(core, setup),
                    None => {
                        self.setup.features.insert(Feature::Voice, false);
                    }
                }
            }
            Action::DeclineComputerUse => {
                self.setup.features.insert(Feature::ComputerUse, false);
                self.show_setup(core, Page::Defaults);
            }
            Action::Refresh => core.account_mut().refresh_fleet(),
            Action::Prefer(engine) => self.setup.preferred = Some(engine),
            Action::Permissions(value) => self.setup.permissions = value,
            Action::Install(engine) => self.install_selected(core, engine),
            Action::Enable(engine) => {
                self.setup.selected.insert(engine);
                self.setup.preferred.get_or_insert(engine);
            }
            Action::Feature(feature, enabled) => {
                self.setup.features.insert(feature, enabled);
            }
            Action::Retry => self.retry_save(core),
            Action::Open(destination) => {
                if self.setup.previewing || self.setup.page == Page::Restore {
                    self.finish_setup(core, destination);
                } else {
                    self.save_setup(core, destination);
                }
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "../../../tests/shell/entry/setup.rs"]
mod tests;
