use super::{Core, Entry, EntryGate};
use crate::core::Problem;
use crate::ui::text::{Editor, Mode};
use aqua::Instant;
use artisan_api::{EngineCommand, EngineId, InstallState, SettingOwner, SignInState};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

mod connecting;
mod intro;
mod save;
mod view;

use connecting::{Enrollment, Patience};
pub(crate) use intro::Wake;
use intro::{Intro, Scene};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Start,
    Welcome,
    Choice,
    SignIn,
    Connecting,
    Engines,
    Accounts,
    Features,
    Speech,
    Desktop,
    Defaults,
    Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Feature {
    Voice,
    Notifications,
    Suggestions,
    Resume,
    Usage,
    Crashes,
}

impl Feature {
    const ALL: &[Self] = &[
        #[cfg(not(target_arch = "wasm32"))]
        Self::Voice,
        Self::Notifications,
        Self::Suggestions,
        Self::Resume,
        Self::Usage,
        Self::Crashes,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::Voice => "voice_enabled",
            Self::Notifications => "notifications",
            Self::Suggestions => "suggestions",
            Self::Resume => "continue_after_restart",
            Self::Usage => editor_core::telemetry::USAGE_KEY,
            Self::Crashes => editor_core::telemetry::CRASHES_KEY,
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

#[derive(Clone, Debug)]
enum Action {
    Local,
    Back,
    Next,
    Pair,
    #[cfg(not(target_arch = "wasm32"))]
    ConfirmVoice(Option<crate::settings::view::VoiceSetup>),
    Install(EngineId),
    Enable(EngineId),
    Feature(Feature, bool),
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
    features: BTreeMap<Feature, bool>,
    offers_desktop: bool,
    enrollment: Enrollment,
    patience: Patience,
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
            features: BTreeMap::new(),
            offers_desktop: false,
            enrollment: Enrollment::Waiting,
            patience: Patience::Fresh,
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
                )) || !matches!(
                    core.account().phase(),
                    crate::core::AccountPhase::SignedOut { .. }
                ) =>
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
            EntryGate::Local | EntryGate::Ready { .. } => Page::Connecting,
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
            Page::Connecting => {
                let before = self.patience.stage();
                self.patience = self.patience.wait(now);
                return (before != self.patience.stage(), self.patience.wake(now));
            }
            Page::Start
            | Page::SignIn
            | Page::Engines
            | Page::Accounts
            | Page::Features
            | Page::Speech
            | Page::Desktop
            | Page::Defaults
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

    fn dictates(&self, core: &Core) -> bool {
        cfg!(not(target_arch = "wasm32")) && self.feature(core, Feature::Voice)
    }

    fn signing_in_here(&self) -> impl Iterator<Item = EngineId> + '_ {
        self.selected
            .iter()
            .copied()
            .filter(|engine| engine.signs_in_per_computer())
    }

    fn awaits_sign_in(&self, core: &Core) -> bool {
        self.signing_in_here().any(|engine| {
            !core
                .active_host()
                .and_then(|host| host.engines.get(&engine))
                .is_some_and(|status| {
                    std::iter::once(&status.sign_in)
                        .chain(status.accounts.iter().map(|seat| &seat.sign_in))
                        .any(|state| matches!(state, SignInState::SignedIn { .. }))
                })
        })
    }

    fn previous(&self, core: &Core) -> Page {
        match self.page {
            Page::SignIn => Page::Choice,
            Page::Features => Page::Engines,
            Page::Defaults if self.offers_desktop => Page::Desktop,
            Page::Defaults | Page::Desktop if self.dictates(core) => Page::Speech,
            Page::Speech | Page::Desktop | Page::Defaults => Page::Features,
            Page::Engines
            | Page::Accounts
            | Page::Connecting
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
            Page::Features if self.dictates(core) => Page::Speech,
            Page::Features | Page::Speech if self.offers_desktop => Page::Desktop,
            Page::Features | Page::Speech | Page::Desktop => Page::Defaults,
            Page::Accounts | Page::Defaults => Page::Workspace,
            Page::Start | Page::Welcome | Page::SignIn | Page::Connecting | Page::Workspace => {
                self.page
            }
        }
    }

    #[cfg(all(windows, feature = "capture"))]
    pub(crate) fn preview(&mut self, page: Page) {
        self.previewing = true;
        self.page = page;
        self.selected = BTreeSet::from([EngineId::Claude, EngineId::Codex]);
        self.preferred = Some(EngineId::Codex);
        if matches!(page, Page::Speech | Page::Defaults) {
            self.features.insert(Feature::Voice, true);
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
        self.controller.scroll_edges.reset();
        self.setup.patience = Patience::Fresh;
        if page == Page::Speech {
            #[cfg(not(target_arch = "wasm32"))]
            self.controller.enter_speech();
        }
        #[cfg(not(target_arch = "wasm32"))]
        match page {
            Page::Engines => self.controller.check_computer(core),
            Page::Workspace => self.controller.leave_computer(),
            Page::Start
            | Page::Welcome
            | Page::Choice
            | Page::SignIn
            | Page::Connecting
            | Page::Accounts
            | Page::Features
            | Page::Speech
            | Page::Desktop
            | Page::Defaults => {}
        }
        if matches!(page, Page::Engines | Page::Accounts) {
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

    fn refresh_accounts(&mut self, core: &mut Core) {
        use crate::settings::view::{ViewAction, dispatch};
        use artisan_api::DiscoveryState;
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

    fn back(&mut self, core: &mut Core) {
        self.setup.save = save::Progress::Idle;
        if !self.setup.previewing {
            match self.setup.page {
                Page::SignIn if core.account().upgrading() => {
                    core.account_mut().sign_out();
                    self.show_setup(core, Page::Connecting);
                    return;
                }
                Page::SignIn => {
                    core.account_mut().dismiss_error();
                    self.sign_in.problem = None;
                }
                Page::Connecting
                    if core.account().is_local() && core.account().setup_complete() =>
                {
                    core.account_mut().upgrade();
                    self.show_setup(core, Page::SignIn);
                    return;
                }
                Page::Connecting | Page::Engines if core.account().is_local() => {
                    core.account_mut().cancel_local_setup();
                    return;
                }
                Page::Connecting | Page::Engines => {
                    core.account_mut().sign_out();
                    return;
                }
                Page::Choice
                | Page::Welcome
                | Page::Accounts
                | Page::Features
                | Page::Speech
                | Page::Desktop
                | Page::Defaults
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
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.setup.page, Page::Features | Page::Speech) {
            self.setup.offers_desktop =
                !core.account().is_local() && self.controller.computer_awaits_setup();
        }
        match action {
            Action::Local => {
                if self.setup.previewing {
                    self.show_setup(core, Page::Engines);
                } else {
                    core.account_mut().use_local();
                }
            }
            Action::Back => self.back(core),
            Action::Next if self.setup.page == Page::Defaults => {
                if self.setup.previewing {
                    self.finish_setup(core);
                } else {
                    self.save_setup(core);
                }
            }
            Action::Next if self.setup.page == Page::Accounts => self.finish_setup(core),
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
            Action::Install(engine) => self.install_selected(core, engine),
            Action::Enable(engine) => {
                self.setup.selected.insert(engine);
                self.setup.preferred.get_or_insert(engine);
            }
            Action::Feature(feature, enabled) => {
                self.setup.features.insert(feature, enabled);
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "../../../tests/shell/entry/setup.rs"]
mod tests;
