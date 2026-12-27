pub mod setup;
use crate::core::{AccountPhase, Core, CoreEvent, EntryGate, Screen};

use crate::shell::workspace::{NotificationEffects, Workspace};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

const EMAIL_FIELD: &str = "artisan-sign-in-email";
const CODE_FIELD: &str = "artisan-sign-in-code";

pub struct Entry {
    pub(crate) setup: setup::Setup,
    workspace: Option<(EntryGate, Workspace)>,
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios", feature = "test-support")))]
    updates: Option<crate::core::runtime::AbortOnDropHandle<()>>,
    held_drafts: Option<crate::composer::persistence::DraftSessions>,
    failure: Option<crate::core::Problem>,
    landed: bool,
    pub(crate) controller: crate::settings::controller::SettingsController,
    actions: Rc<RefCell<VecDeque<crate::settings::view::ViewAction>>>,
    selections: crate::shell::selection::SelectionAllocator,
    pub(crate) sign_in: crate::frame::sign_in::SignIn,
}

fn drafts_of(account: &EntryGate) -> crate::composer::shelf::DraftKeeper {
    use crate::composer::shelf::DraftKeeper;
    match account {
        EntryGate::Ready { account_id } => DraftKeeper::Account(account_id.clone()),
        EntryGate::Local => DraftKeeper::ThisComputer,
        EntryGate::Restoring | EntryGate::SignedOut => {
            unreachable!("invariant: a workspace only opens once the entry gate is open")
        }
    }
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry").finish_non_exhaustive()
    }
}

impl Entry {
    #[must_use]
    pub const fn sign_in(&self) -> &crate::frame::sign_in::SignIn {
        &self.sign_in
    }

    pub fn new(
        failure: Option<crate::core::Problem>,
        selections: crate::shell::selection::SelectionAllocator,
    ) -> Self {
        Self {
            setup: setup::Setup::default(),
            workspace: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "ios", feature = "test-support")))]
            updates: None,
            held_drafts: None,
            failure,
            landed: false,
            controller: crate::settings::controller::SettingsController::default(),
            actions: Rc::new(RefCell::new(VecDeque::new())),
            selections,
            sign_in: crate::frame::sign_in::SignIn::default(),
        }
    }

    pub(crate) fn emit(&self) -> Rc<dyn Fn(crate::settings::view::ViewAction)> {
        let actions = Rc::clone(&self.actions);
        Rc::new(move |action| actions.borrow_mut().push_back(action))
    }

    pub(crate) fn bind(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        ctx.bind_mailbox(window, self.controller.wake_mailbox());
    }

    pub fn dispatch(
        &mut self,
        core: &mut Core,
    ) -> (Vec<crate::shell::workspace::SettingsPlatformEffect>, bool) {
        let mut effects = Vec::new();
        let mut changed = self.setup_actions(core);
        for action in std::mem::take(&mut *self.actions.borrow_mut()) {
            if matches!(action, crate::settings::view::ViewAction::SetTheme(_)) {
                self.setup.theme_changed();
            }
            effects.extend(crate::shell::workspace::SettingsPlatformEffect::of(
                core, &action,
            ));
            changed |= crate::settings::view::dispatch(&mut self.controller, core, action);
        }
        if matches!(self.setup.page, setup::Page::SignIn | setup::Page::Start) {
            changed |= self.dispatch_sign_in(core, &mut effects);
        }
        (effects, changed)
    }

    fn dispatch_sign_in(
        &mut self,
        core: &mut Core,
        effects: &mut Vec<crate::shell::workspace::SettingsPlatformEffect>,
    ) -> bool {
        use crate::core::account::SecondFactor;
        use crate::frame::sign_in::{Event, model};
        let mut changed = false;
        for event in self.sign_in.take_events() {
            let view = model::view_of(core.account().phase(), self.sign_in.problem);
            match event {
                Event::SubmitEmail if !model::locked(&view) => {
                    let typed = self.controller.sign_in.email.borrow().text().to_owned();
                    match model::checked_email(&typed) {
                        Err(problem) => self.sign_in.problem = Some(problem),
                        Ok(email) => {
                            self.sign_in.problem = None;
                            let device = core.device_name().to_owned();
                            core.account_mut().request_link(email, device);
                        }
                    }
                }
                Event::SubmitCode
                    if matches!(view, model::View::SecondFactor { .. })
                        && !model::locked(&view) =>
                {
                    let typed = self
                        .controller
                        .sign_in
                        .second_factor
                        .borrow()
                        .text()
                        .to_owned();
                    core.account_mut()
                        .finish_sign_in(SecondFactor::parse(&typed));
                }
                Event::Browser(method) if !model::locked(&view) => {
                    self.sign_in.problem = None;
                    effects.extend(
                        crate::shell::workspace::SettingsPlatformEffect::browser_sign_in(
                            core, method,
                        ),
                    );
                }
                Event::Passkey if !model::locked(&view) => {
                    self.sign_in.problem = None;
                    core.account_mut().sign_in_with_passkey();
                }
                Event::Hover(page, inside) => {
                    if inside {
                        self.sign_in.hovered = Some(page);
                    } else if self.sign_in.hovered == Some(page) {
                        self.sign_in.hovered = None;
                    }
                }
                Event::Edited => {
                    self.sign_in.problem = None;
                    clear_account_problem(core);
                }
                Event::Open(link) => effects.push(
                    crate::shell::workspace::SettingsPlatformEffect::OpenUrl(link.url()),
                ),
                Event::Cancel if model::cancellable(&view) => {
                    self.sign_in.problem = None;
                    core.account_mut().dismiss_error();
                    self.controller
                        .sign_in
                        .second_factor
                        .borrow_mut()
                        .set_text("");
                }
                Event::SubmitEmail
                | Event::SubmitCode
                | Event::Browser(_)
                | Event::Passkey
                | Event::Cancel => {}
            }
            changed = true;
        }
        changed
    }

    fn advance_sign_in(&mut self, core: &mut Core) -> bool {
        use crate::frame::sign_in::model;
        if !matches!(self.setup.page, setup::Page::SignIn | setup::Page::Start) {
            return false;
        }
        #[cfg(target_os = "ios")]
        if !matches!(core.account().phase(), AccountPhase::Browser { .. }) {
            aqua::platform::web_sign_in::close();
        }
        let approved = matches!(
            core.account().phase(),
            AccountPhase::EmailApproved { approval, rejected: None } if !approval.challenge.needs_code()
        );
        if approved {
            core.account_mut().finish_sign_in(None);
        }
        let view = model::view_of(core.account().phase(), self.sign_in.problem);
        let feedback = model::feedback_of(&view);
        let none = model::Feedback::None;
        let slots = match model::page_of(&view) {
            model::Page::Email => (&feedback, &none),
            model::Page::Code => (&none, &feedback),
        };
        let reduced = self.sign_in.reduced;
        approved
            | self.sign_in.present(
                model::page_of(&view),
                model::locked(&view),
                slots,
                model::instruction_of(&view),
                core.clock().now(),
                reduced,
            )
    }

    pub(crate) fn drain(&mut self, core: &mut Core) -> bool {
        self.controller.drain(core) | self.advance_sign_in(core) | self.local_setup(core)
    }

    pub(crate) fn view(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
        titlebar: &crate::shell::titlebar::Titlebar,
        window: &aqua::prelude::ObservedWindowState,
    ) -> Option<aqua_ui::element::Element> {
        if self.setup.page == setup::Page::SignIn {
            return Some(self.sign_in_screen(core, theme, titlebar, window));
        }
        self.setup.visible().then(|| {
            self.setup_screen(
                core,
                theme,
                titlebar.entry(theme, window),
                crate::measure::narrow(window.inner_size.width),
                crate::measure::narrow(window.inner_size.height),
            )
        })
    }

    fn sign_in_screen(
        &self,
        core: &Core,
        theme: &crate::ui::theme::ArtisanTheme,
        titlebar: &crate::shell::titlebar::Titlebar,
        window: &aqua::prelude::ObservedWindowState,
    ) -> aqua_ui::element::Element {
        use crate::frame::sign_in::{Event, card, model};
        use crate::ui::text::{
            Mode,
            mount::{EditorController, EditorEvent},
        };
        use aqua_core::TextPurpose;
        let phase = if self.setup.previewing() {
            &AccountPhase::SignedOut { ended: None }
        } else {
            core.account().phase()
        };
        let view = model::view_of(phase, self.sign_in.problem);
        let emit = self.sign_in.emit();
        let settings = self.emit();
        let editor = |state, purpose, key: &'static str, placeholder: &str, submit: Event| {
            let emit = Rc::clone(&emit);
            let settings = Rc::clone(&settings);
            EditorController::from_shared(state, move |event| match event {
                EditorEvent::Submitted => emit(submit),
                EditorEvent::Changed => emit(Event::Edited),
                EditorEvent::PresentationChanged => {
                    settings(crate::settings::view::ViewAction::AccountPresentationChanged);
                }
                EditorEvent::SelectionChanged { .. }
                | EditorEvent::List(_)
                | EditorEvent::PastedFiles { .. } => {}
            })
            .purpose(purpose)
            .element_with_notice_keyed(
                key,
                Mode::SingleLine,
                theme,
                placeholder,
                true,
                false,
            )
        };
        let email = editor(
            Rc::clone(&self.controller.sign_in.email),
            TextPurpose::Email,
            EMAIL_FIELD,
            "you@artisan.email",
            Event::SubmitEmail,
        );
        let code_field = editor(
            Rc::clone(&self.controller.sign_in.second_factor),
            TextPurpose::OneTimeCode,
            CODE_FIELD,
            "123456",
            Event::SubmitCode,
        );
        let card = card::card(
            theme,
            card::Props {
                view: &view,
                sign_in: &self.sign_in,
                email,
                code: code_field,
                busy: model::locked(&view),
                passkeys: core.account().passkeys_supported(),
                width: card::width(theme, crate::measure::narrow(window.inner_size.width)),
                now: core.clock().now(),
                emit,
            },
        );
        card::screen(
            theme,
            titlebar.entry(theme, window),
            card,
            self.sign_in_exit(core, theme),
        )
    }

    pub(crate) fn sync_editors(&self, ui: &mut aqua::UiApp) {
        if self.workspace.is_some() && !self.setup.visible() {
            return;
        }
        self.controller.sync_editors(ui);
        for (key, editor) in [
            (EMAIL_FIELD, &self.controller.sign_in.email),
            (CODE_FIELD, &self.controller.sign_in.second_factor),
        ] {
            if let Some(node) = crate::shell::wheel::keyed_node(ui, key) {
                crate::ui::text::mount::EditorController::from_shared(Rc::clone(editor), |_| {})
                    .sync(ui.tree_mut(), node);
            }
        }
    }

    pub fn workspace(&self) -> Option<&Workspace> {
        self.workspace.as_ref().map(|(_, workspace)| workspace)
    }

    #[cfg(feature = "qualification")]
    pub(crate) fn qualification_account(&self) -> Option<&str> {
        self.workspace.as_ref().and_then(|(gate, _)| match gate {
            EntryGate::Ready { account_id } => Some(account_id.as_str()),
            EntryGate::Local | EntryGate::Restoring | EntryGate::SignedOut => None,
        })
    }

    pub(crate) fn show_display_rate(
        &mut self,
        rate: crate::settings::display::DisplayRate,
    ) -> bool {
        let changed = self.controller.display_rate != rate;
        self.controller.display_rate = rate;
        if let Some((_, workspace)) = &mut self.workspace {
            workspace.settings.display_rate = rate;
        }
        changed
    }

    pub fn workspace_mut(&mut self) -> Option<&mut Workspace> {
        self.workspace.as_mut().map(|(_, workspace)| workspace)
    }

    pub fn sync(&mut self, core: &Core) -> Option<NotificationEffects> {
        let ready = core.entry_gate().open().then(|| core.entry_gate().clone());
        if self.workspace.as_ref().map(|(account, _)| account) == ready.as_ref()
            && self.setup.page != setup::Page::Start
        {
            if self.setup.page == setup::Page::Workspace && !self.setup.previewing() {
                let denied = core.account().is_local()
                    && core.active_host().is_none()
                    && core.account().last_error().is_some();
                let changed = !cfg!(any(
                    target_arch = "wasm32",
                    target_os = "ios",
                    feature = "test-support"
                )) && matches!(ready, Some(EntryGate::Ready { .. }))
                    && !core.account().setup_complete();
                if denied || changed {
                    self.setup = setup::Setup::begin(core);
                    self.setup.page = setup::Page::Connecting;
                }
            }
            return None;
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios", feature = "test-support")))]
        {
            self.updates = core.account().profile().map(|_| {
                crate::core::runtime::AbortOnDropHandle::new(
                    crate::core::runtime::runtime()
                        .spawn(artisan_updates::watch(artisan_paths::App::Editor)),
                )
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.controller.leave_speech();
        let retired = self.workspace.take().map(|(_, workspace)| {
            let (effects, held) = workspace.retire();
            self.held_drafts = Some(held);
            effects
        });
        self.setup = self.setup.begin_again(core);
        self.landed = false;
        let mounted = ready.map(|account| {
            let keeper = drafts_of(&account);
            let drafts = self
                .held_drafts
                .take()
                .filter(|held| *held.owner() == keeper)
                .unwrap_or_else(|| {
                    crate::composer::persistence::DraftSessions::open(&core.files().dir, keeper)
                });
            let (mut workspace, effects) = Workspace::new(
                core,
                self.failure.clone(),
                self.selections.workspace(),
                drafts,
            );
            workspace.settings.display_rate = self.controller.display_rate;
            self.workspace = Some((account, workspace));
            effects
        });
        match (retired, mounted) {
            (Some(mut retired), Some(mounted)) => {
                retired.show = mounted.show;
                retired.badge = mounted.badge.or(retired.badge);
                Some(retired)
            }
            (retired, mounted) => retired.or(mounted),
        }
    }

    pub(crate) fn land(&mut self, core: &mut Core) {
        if self.workspace.is_none() || self.landed {
            return;
        }
        match core.screen() {
            Screen::Home => {
                if let Some(host) = core.active_host().map(|host| host.id.clone()) {
                    self.landed = true;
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
            | Screen::Usage => self.landed = true,
        }
    }

    pub(crate) fn finish_events(
        &mut self,
        core: &mut Core,
        ui: &mut aqua::UiApp,
    ) -> Option<NotificationEffects> {
        if self.setup.visible() {
            if matches!(
                self.setup.page,
                setup::Page::Engines | setup::Page::Accounts
            ) {
                self.controller.finish_setup_events(core);
            } else {
                self.controller.finish_events(core);
            }
        }
        self.workspace_mut()
            .and_then(|workspace| workspace.finish_events(core, ui))
    }

    pub fn handle_event(
        &mut self,
        core: &mut Core,
        event: &CoreEvent,
        window_active: bool,
        ui: &mut aqua::UiApp,
    ) -> Option<NotificationEffects> {
        if self.setup.visible() {
            self.controller.core_event(core, event);
        }
        let ready = core.entry_gate().open().then_some(core.entry_gate());
        if self.workspace.as_ref().map(|(account, _)| account) != ready
            && let Some((_, workspace)) = &mut self.workspace
        {
            workspace.dispose_composer_popups(ui);
            workspace.conversation_selection.clear(ui);
            workspace.markdown.borrow_mut().rebind(ui, None);
            workspace.inspector.release(ui);
        }
        let mounted = self.sync(core);
        self.land(core);
        let effects = self
            .workspace_mut()
            .map(|workspace| workspace.handle_event(core, event, window_active));
        match (mounted, effects) {
            (Some(mut mounted), Some(effects)) => {
                mounted.withdraw.extend(effects.withdraw);
                mounted.show.extend(effects.show);
                if effects.badge.is_some() {
                    mounted.badge = effects.badge;
                }
                Some(mounted)
            }
            (mounted, effects) => mounted.or(effects),
        }
    }
}

fn clear_account_problem(core: &mut Core) {
    match core.account().phase() {
        AccountPhase::Error { .. } => core.account_mut().dismiss_error(),
        AccountPhase::EmailApproved {
            rejected: Some(_), ..
        } => core.account_mut().clear_rejection(),
        AccountPhase::SignedOut { .. }
        | AccountPhase::Restoring
        | AccountPhase::Requesting
        | AccountPhase::Browser { .. }
        | AccountPhase::DeviceApproval { .. }
        | AccountPhase::Passkey
        | AccountPhase::Pending { .. }
        | AccountPhase::EmailApproved { .. }
        | AccountPhase::Finalizing { .. }
        | AccountPhase::Authenticated { .. } => {}
    }
}
