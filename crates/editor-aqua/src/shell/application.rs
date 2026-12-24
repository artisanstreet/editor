use crate::shell::host::{Shell, ShellResources, ShellUpdates, set_window_scale};
use crate::shell::native_notifications::NativeNotifications;
use crate::shell::refresh::{Cause, Invalidation, Refresh};
use aqua::prelude::{
    A11yActionRequest, A11yNode, AquaWindowId, CursorIcon, DragRegions, FrameReason, InputEvent,
    Instant, ManagedUiApp, NodeId, ObservedWindowState, Scene, WindowEvent,
};
use aqua::{AppCtx, Application, ExternalFrame, UiApp};
use aqua_protocol::ViewInsets;
use aqua_ui::{
    element::{Container, Element},
    style::{Length, Style},
};

#[cfg(target_arch = "wasm32")]
mod browser_history;
#[cfg(target_arch = "wasm32")]
pub(in crate::shell) mod browser_input;
#[cfg(target_arch = "wasm32")]
mod browser_paste;
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) mod browser_startup;
#[cfg(test)]
#[path = "../../tests/shell/application/browser_startup.rs"]
mod browser_startup_tests;
#[cfg(target_arch = "wasm32")]
mod listener;
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
mod network;

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("the account workspace is gone")]
    NoWorkspace,
    #[error("Forge {host} is gone")]
    HostGone { host: crate::core::HostId },
    #[error("the conversation's Forge lifetime is gone")]
    ConversationGone,
    #[error("thread {thread} on Forge {host} has no action scope")]
    NoActionScope {
        host: crate::core::HostId,
        thread: artisan_api::ThreadId,
    },
    #[error("configure the conversation rows")]
    Rows(#[source] crate::conversation::view::factory::ConfigureRowsError),
    #[error("the conversation composer is not mounted")]
    NoComposer,
    #[error("the composer has no Forge lifetime on {host}")]
    ComposerHostGone { host: crate::core::HostId },
    #[error("register the {surface} for selection")]
    Selection {
        surface: &'static str,
        #[source]
        source: aqua_text::document::SelectionSourceError,
    },
    #[error("show the inspector")]
    Inspector(#[source] crate::inspector::BuildInspectorError),
}

pub trait SectionViews {
    fn takes_touches(&self, _ui: &UiApp, _at: aqua_core::Point) -> bool {
        false
    }

    fn hardware_key(
        &mut self,
        _shell: &Shell,
        _ctx: &mut AppCtx<'_>,
        _key: aqua_core::HardwareKey,
    ) -> bool {
        false
    }

    fn control_bar(
        &self,
        _shell: &Shell,
        _place: crate::frame::control_bar::Place,
    ) -> Option<Element> {
        None
    }
    fn take_invalidation(&mut self) -> Invalidation {
        Invalidation::default()
    }
    fn advance_glides(&mut self, _shell: &mut Shell, _ui: &mut UiApp, _now: Instant) -> bool {
        false
    }
    fn glide_active(&self) -> bool {
        false
    }
    fn take_events(
        &mut self,
        _shell: &mut Shell,
        _ui: &UiApp,
        _ctx: &mut AppCtx<'_>,
        _window: AquaWindowId,
    ) -> bool {
        false
    }
    fn animate(
        &mut self,
        _shell: &mut Shell,
        _ui: &mut UiApp,
        _ctx: &mut AppCtx<'_>,
        _window: AquaWindowId,
    ) -> bool {
        false
    }
    fn pre_input(
        &mut self,
        _shell: &mut Shell,
        _ui: &mut UiApp,
        _input: &InputEvent,
        _now: Instant,
    ) -> Option<bool> {
        None
    }
    fn touch_selected(&self) {}
    fn open_composer_images(&mut self, _shell: &mut Shell, _ui: &mut UiApp) -> bool {
        false
    }
    fn reader_moved_transcript(&mut self) {}
    fn resize_needs_rebuild(&self, _shell: &Shell, _window: &ObservedWindowState) -> bool {
        true
    }
    fn refresh_transcript(
        &mut self,
        _shell: &mut Shell,
        _ui: &mut UiApp,
        _window: &ObservedWindowState,
    ) -> bool {
        false
    }
    fn refresh_sidebar_frame(
        &self,
        _shell: &Shell,
        _ui: &mut UiApp,
        _window: &ObservedWindowState,
    ) -> bool {
        false
    }
    fn refresh_sidebar(
        &self,
        _shell: &Shell,
        _ui: &mut UiApp,
        _window: &ObservedWindowState,
    ) -> bool {
        false
    }
    fn build(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Result<Element, BuildError>;
    fn input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        input: &InputEvent,
        consumed: bool,
    ) -> bool;
    fn wake(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool;
    fn mounted(
        &mut self,
        _shell: &mut Shell,
        _ui: &mut UiApp,
        _ctx: &mut AppCtx<'_>,
        _window: AquaWindowId,
    ) {
    }
    fn frame_completed(
        &mut self,
        _shell: &mut Shell,
        _ui: &mut UiApp,
        _ctx: &mut AppCtx<'_>,
        _window: AquaWindowId,
        _sequence: u64,
    ) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationStart {
    Disabled,
    Pending,
    Started,
}

#[cfg_attr(
    target_arch = "wasm32",
    expect(
        private_interfaces,
        reason = "the browser hooks are reachable only through the wasm entry point"
    )
)]
pub struct ShellApplication<V> {
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    network: network::Monitor,
    pub shell: Shell,
    pub views: V,
    pub ui: ManagedUiApp,
    pub notifications: Option<NativeNotifications>,
    pub notifications_start: NotificationStart,
    pub initial: Option<ShellUpdates>,
    pub mounted: bool,
    pub font_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub microphone_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub speech_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    desktop_popups: [Option<crate::ui::popover::AnimatedPickerHost>; 5],
    pub streaming_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub artwork_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub browser_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub motion_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub zoom_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub subagent_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    model_popups: [Option<crate::ui::popover::AnimatedPickerHost>; 3],
    model_keys: [String; 3],
    pub daemon_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub retention_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub version_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub option_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub gear_popup: Option<crate::ui::popover::AnimatedPickerHost>,
    pub version_anchor: Option<String>,
    pub option_anchor: Option<String>,
    pub gear_anchor: Option<String>,
    pub usage_deadline: Option<Instant>,
    companion: super::companion::Companion,
    pub fit_launch: bool,
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) links: Option<crate::launch::instance::Receiver>,
    #[cfg(all(windows, feature = "capture"))]
    pub captured_transition: Option<aqua_core::scene::HslSnapshotTransition>,
    #[cfg(feature = "capture")]
    pub render_tap: Option<std::rc::Rc<std::cell::RefCell<Vec<aqua_protocol::RenderCommand>>>>,
    #[cfg(target_arch = "wasm32")]
    pub browser_startup: browser_startup::Startup<web_sys::HtmlCanvasElement>,
    #[cfg(target_arch = "wasm32")]
    pub browser_history: Option<browser_history::BrowserHistory>,
    #[cfg(target_arch = "wasm32")]
    pub browser_input: Option<browser_input::BrowserInput>,
    #[cfg(target_arch = "wasm32")]
    pub browser_paste: Option<browser_paste::BrowserPaste>,
}

impl<V> std::fmt::Debug for ShellApplication<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellApplication").finish_non_exhaustive()
    }
}

#[cfg(feature = "qualification")]
impl ShellApplication<crate::shell::root::RootViews> {
    pub fn qualification_observation(
        &self,
    ) -> Option<crate::qualification::observation::Observation> {
        self.views
            .qualification_observation(&self.shell, self.ui.ui())
    }
}

impl<V: SectionViews> ShellApplication<V> {
    fn apply_motion_policy(&mut self, ctx: &AppCtx<'_>) {
        let policy = match self.shell.preferences.motion() {
            editor_ui::theme::Motion::Reduced => aqua_ui::motion::ReducedMotion::Reduce,
            editor_ui::theme::Motion::Full => aqua_ui::motion::ReducedMotion::Full,
        };
        self.ui
            .ui_mut()
            .host_mut()
            .motion_mut()
            .set_reduced_motion(policy, ctx.now().as_secs_f64());
    }

    fn refresh_sections(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        refresh: Refresh,
    ) -> bool {
        if !self.mounted {
            return false;
        }
        let Some(window) = ctx.window_state(id).map(|state| self.shell.page(state)) else {
            return false;
        };
        let _span = tracing::trace_span!(
            target: crate::core::diagnostics::PROFILE_TARGET,
            "refresh_sections",
            ?refresh
        )
        .entered();
        let sidebar = matches!(refresh, Refresh::Sidebar | Refresh::Sections);
        let sidebar_frame = matches!(refresh, Refresh::SidebarFrame | Refresh::FrameSections);
        let transcript = matches!(
            refresh,
            Refresh::Transcript | Refresh::Sections | Refresh::FrameSections
        );
        let sidebar_done = if sidebar_frame {
            self.views
                .refresh_sidebar_frame(&self.shell, self.ui.ui_mut(), &window)
        } else {
            !sidebar
                || self
                    .views
                    .refresh_sidebar(&self.shell, self.ui.ui_mut(), &window)
        };
        let transcript_done = !transcript
            || self
                .views
                .refresh_transcript(&mut self.shell, self.ui.ui_mut(), &window);
        let updated = (sidebar || sidebar_frame || transcript) && sidebar_done && transcript_done;
        if updated {
            crate::core::diagnostics::rebuild_stats::record_event("section_refresh");
            ctx.request_frame(id, FrameReason::ANIMATION);
        }
        updated
    }

    fn composer_takes(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        event: &InputEvent,
    ) -> bool {
        let _tm = Tm::new("input.dismiss");
        let now = self.shell.core.clock().now();
        self.shell
            .entry
            .workspace_mut()
            .and_then(|workspace| workspace.composer.as_mut())
            .is_some_and(|owner| {
                if owner.steer_model_options(self.ui.ui(), event, now) {
                    ctx.request_frame(id, FrameReason::ANIMATION);
                }
                if owner.move_model_focus(self.ui.ui_mut(), event) {
                    return true;
                }
                match owner.dismiss_popups_for_event(self.ui.ui_mut(), event, ctx.now().as_secs_f64()) {
                    Ok(consumed) => consumed,
                    Err(error) => {
                        tracing::warn!(error = %diagnostics::chain(&error), "could not dismiss composer popup");
                        false
                    }
                }
            })
    }

    fn refresh_model_selection(&mut self, theme: &crate::ui::theme::ArtisanTheme, now: f64) {
        let images = self.shell.images().clone();
        let Some(owner) = self
            .shell
            .entry
            .workspace_mut()
            .and_then(|workspace| workspace.composer.as_mut())
        else {
            return;
        };
        let controller = owner.controller.borrow();
        let Some(host) = controller.host_instance().and_then(|instance| {
            self.shell
                .core
                .host_if_instance(controller.target.host(), instance)
        }) else {
            return;
        };
        drop(controller);
        let ui = self.ui.ui_mut();
        let kept = crate::shell::wheel::kept_offset(ui, crate::ui::scroll::MODEL_MENU);
        match owner.model_menu(
            theme,
            host,
            ui.overlay_area().size(),
            kept.y,
            &images,
            self.shell.core.clock().now(),
        ) {
            Ok(content) => {
                if let Err(error) = owner.refresh_popup_content(
                    crate::composer::view::PopupKind::Model,
                    ui,
                    content,
                    now,
                ) {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not refresh composer model popup");
                }
                crate::shell::workspace::sync_model_options(owner, ui, theme, host, now);
            }
            Err(error) => tracing::warn!(%error, "could not build composer model popup"),
        }
    }

    fn sync_composer_motion(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        let Some(workspace) = self.shell.entry.workspace_mut() else {
            return;
        };
        let now = self.shell.core.clock().now();
        if workspace.sync_composer_tooltip(self.ui.ui_mut(), &self.shell.preferences.theme(), now) {
            ctx.request_frame(id, FrameReason::ANIMATION);
        }
        if let Some(owner) = &workspace.composer {
            for deadline in [
                owner.tooltip_deadline(),
                owner.attachment_waiting_deadline(now),
            ]
            .into_iter()
            .flatten()
            {
                ctx.request_animation_deadline(
                    id,
                    ctx.now() + deadline.saturating_duration_since(now),
                );
            }
        }
    }

    fn schedule_workspace_clocks(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        let Some(workspace) = self.shell.entry.workspace() else {
            self.usage_deadline = None;
            return;
        };
        if matches!(
            self.shell.core.workspace_screen(),
            crate::core::Screen::Usage
        ) {
            let deadline = *self.usage_deadline.get_or_insert_with(|| {
                ctx.now() + crate::sidebar::usage::controller::CLOCK_INTERVAL
            });
            ctx.request_animation_deadline(id, deadline);
        } else {
            self.usage_deadline = None;
        }
        if let Some(at) = workspace.sidebar.next_tick() {
            let millis = at
                .saturating_sub(self.shell.core.clock().timestamp())
                .max(0);
            let delay = std::time::Duration::from_millis(millis.unsigned_abs());
            ctx.request_animation_deadline(id, ctx.now() + delay);
        }
    }

    fn advance_workspace_motion(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        causes: &mut Invalidation,
    ) {
        let theme = self.shell.preferences.theme();
        if let Some(owner) = self
            .shell
            .entry
            .workspace()
            .and_then(|workspace| workspace.composer.as_ref())
        {
            use crate::composer::view::ModelUpdate;
            causes.note(Cause::ComposerStrip, owner.needs_card_refresh());
            match owner.advance_model_menu(self.ui.ui_mut(), self.shell.core.clock().now()) {
                ModelUpdate::Unchanged => {}
                ModelUpdate::Repaint => ctx.request_frame(id, FrameReason::ANIMATION),
                ModelUpdate::Rebuild => {
                    self.refresh_model_selection(&theme, ctx.now().as_secs_f64());
                    ctx.request_frame(id, FrameReason::ANIMATION);
                }
            }
        }
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            let reduced = self.ui.ui().host().motion().reduced_motion()
                == aqua_ui::motion::ReducedMotion::Reduce;
            let now = self.shell.core.clock().now();
            if workspace.titles.advance(now, reduced) {
                ctx.request_frame(id, FrameReason::ANIMATION);
                causes.note(Cause::TitleReveal, true);
            }
            let sidebar_moving = workspace.sidebar.advance_motion(now, reduced)
                | workspace.settings_sidebar.advance_motion(now, reduced);
            if sidebar_moving {
                ctx.request_frame(id, FrameReason::ANIMATION);
                causes.note(Cause::SidebarMotion, true);
            }
            causes.note(Cause::CodeFrame, workspace.take_code_frame(ctx, id));
            if self
                .usage_deadline
                .is_some_and(|deadline| ctx.now() >= deadline)
            {
                workspace.usage.poll(&self.shell.core);
                self.usage_deadline = None;
                causes.note(Cause::UsageClock, true);
            }
            if let Some(at) = workspace.sidebar.next_tick() {
                let timestamp = self.shell.core.clock().timestamp();
                if at <= timestamp {
                    workspace.sidebar.sync(&self.shell.core, timestamp);
                    causes.note(
                        Cause::SidebarTick,
                        !matches!(self.shell.core.screen(), crate::core::Screen::Settings(_)),
                    );
                }
            }
            if workspace.marketplace.needs_animation() {
                crate::shell::wheel::repaint(
                    self.ui.ui_mut(),
                    crate::marketplace::view::LOADING_KEY,
                );
                ctx.request_frame(id, FrameReason::ANIMATION);
            }
        }
        self.schedule_workspace_clocks(ctx, id);
        if self.shell.grooving != self.companion.grooving {
            self.shell.grooving = self.companion.grooving;
            causes.note(Cause::WorkspaceActions, true);
        }
        if let Some(workspace) = self.shell.entry.workspace() {
            causes.note(
                Cause::WorkspaceActions,
                workspace
                    .settings
                    .report_groove_failure(self.companion.failed()),
            );
        }
        self.sync_composer_motion(ctx, id);
    }

    fn advance_hover_animations(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        for popup in [
            &mut self.font_popup,
            &mut self.speech_popup,
            &mut self.microphone_popup,
            &mut self.streaming_popup,
            &mut self.artwork_popup,
            &mut self.browser_popup,
            &mut self.motion_popup,
            &mut self.zoom_popup,
            &mut self.subagent_popup,
            &mut self.retention_popup,
            &mut self.daemon_popup,
            &mut self.version_popup,
            &mut self.option_popup,
            &mut self.gear_popup,
        ]
        .into_iter()
        .chain(self.desktop_popups.iter_mut())
        .chain(self.model_popups.iter_mut())
        .flatten()
        {
            if popup.is_open(self.ui.ui()) {
                if let Err(error) = popup.advance(self.ui.ui_mut(), ctx.now().as_secs_f64()) {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not animate settings popup");
                }
                if popup.is_animating(self.ui.ui()) {
                    ctx.request_frame(id, FrameReason::ANIMATION);
                }
            }
        }
        if let Some(owner) = self
            .shell
            .entry
            .workspace_mut()
            .and_then(|workspace| workspace.composer.as_mut())
        {
            if let Err(error) = owner.advance_popups(self.ui.ui_mut(), ctx.now().as_secs_f64()) {
                tracing::warn!(error = %diagnostics::chain(&error), "could not advance composer popup");
            }
            owner.advance_note_ticker(self.ui.ui_mut(), ctx.now().as_secs_f64());
            owner.advance_primary(self.ui.ui_mut(), self.shell.core.clock().now());
            if owner.needs_animation(self.ui.ui()) {
                ctx.request_frame(id, FrameReason::ANIMATION);
            }
        }
        let reduced =
            self.ui.ui().host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let frame = editor_ui::kit::hover::live::advance(
            self.ui.ui_mut(),
            self.shell.core.clock().now(),
            reduced,
        );
        if frame.changed || frame.animating {
            ctx.request_frame(id, FrameReason::ANIMATION);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(files: crate::core::EditorFiles, resources: ShellResources, views: V) -> Self {
        let (shell, initial) = Shell::new(files, resources.images.clone());
        Self::from_shell(shell, initial, resources, views)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn opening(
        files: crate::core::EditorFiles,
        prefetch: crate::core::StartupPrefetch,
        resources: ShellResources,
        views: V,
        link: Option<crate::core::Screen>,
    ) -> Self {
        let (shell, initial) = Shell::opening(files, prefetch, resources.images.clone(), link);
        Self::from_shell(shell, initial, resources, views)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn browser(
        mut core: crate::core::Core,
        failures: &[crate::core::OpenCoreError],
        resources: ShellResources,
        views: V,
        canvas: web_sys::HtmlCanvasElement,
    ) -> Self {
        let history = match browser_history::BrowserHistory::install() {
            Ok((history, opening)) => {
                if let Some(screen) = opening {
                    core.navigate(screen);
                }
                Some(history)
            }
            Err(error) => {
                web_sys::console::warn_1(&error);
                None
            }
        };
        let (shell, initial) = Shell::browser(core, resources.images.clone(), failures);
        let mut app = Self::from_shell(shell, initial, resources, views);
        app.browser_history = history;
        match browser_input::BrowserInput::install(canvas.clone()) {
            Ok(input) => app.browser_input = Some(input),
            Err(error) => web_sys::console::warn_1(&error),
        }
        let proxy = app
            .browser_input
            .as_ref()
            .map(browser_input::BrowserInput::clipboard_target);
        match browser_paste::BrowserPaste::install(&canvas, proxy) {
            Ok(paste) => app.browser_paste = Some(paste),
            Err(error) => web_sys::console::warn_1(&error),
        }
        app.browser_startup = browser_startup::Startup::FirstFrame(canvas);
        app
    }

    #[cfg(feature = "qualification")]
    pub fn for_qualification(core: crate::core::Core, resources: ShellResources, views: V) -> Self {
        let (shell, initial) = Shell::for_qualification(core, resources.images.clone());
        let mut app = Self::from_shell(shell, initial, resources, views);
        app.notifications_start = NotificationStart::Disabled;
        app
    }

    fn from_shell(
        shell: Shell,
        initial: ShellUpdates,
        resources: ShellResources,
        views: V,
    ) -> Self {
        Self {
            #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
            network: network::Monitor::new(shell.core.wake_mailbox().sender()),
            shell,
            views,
            ui: resources.into_managed(),
            notifications: None,
            notifications_start: NotificationStart::Pending,
            initial: Some(initial),
            mounted: false,
            font_popup: None,
            microphone_popup: None,
            speech_popup: None,
            desktop_popups: Default::default(),
            streaming_popup: None,
            artwork_popup: None,
            browser_popup: None,
            motion_popup: None,
            zoom_popup: None,
            subagent_popup: None,
            model_popups: Default::default(),
            model_keys: Default::default(),
            daemon_popup: None,
            retention_popup: None,
            version_popup: None,
            option_popup: None,
            gear_popup: None,
            version_anchor: None,
            option_anchor: None,
            gear_anchor: None,
            usage_deadline: None,
            companion: Default::default(),
            fit_launch: false,
            #[cfg(any(windows, target_os = "linux"))]
            links: None,
            #[cfg(all(windows, feature = "capture"))]
            captured_transition: None,
            #[cfg(feature = "capture")]
            render_tap: None,
            #[cfg(target_arch = "wasm32")]
            browser_startup: browser_startup::Startup::Finished,
            #[cfg(target_arch = "wasm32")]
            browser_history: None,
            #[cfg(target_arch = "wasm32")]
            browser_input: None,
            #[cfg(target_arch = "wasm32")]
            browser_paste: None,
        }
    }

    #[cfg(all(windows, feature = "capture"))]
    pub(crate) fn tap_render(
        &mut self,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<aqua_protocol::RenderCommand>>> {
        std::rc::Rc::clone(self.render_tap.get_or_insert_with(Default::default))
    }

    fn start_notifications(&mut self, ctx: &AppCtx<'_>, id: AquaWindowId) -> bool {
        if self.notifications_start != NotificationStart::Pending {
            return false;
        }
        self.notifications_start = NotificationStart::Started;
        match NativeNotifications::new() {
            Ok(notifications) => {
                notifications.bind(ctx, id);
                let pending = notifications.has_pending()
                    || cfg!(any(target_os = "ios", target_arch = "wasm32"));
                self.notifications = Some(notifications);
                pending
            }
            Err(error) => {
                tracing::warn!(%error, "system notifications unavailable");
                false
            }
        }
    }

    #[cfg(target_os = "ios")]
    fn open_sign_in_page(&mut self, url: String) -> bool {
        use crate::frame::sign_in::Event;
        use aqua::platform::web_sign_in::{self, WebSignInEnd};
        let emit = self.shell.entry.sign_in.emit();
        let wake = self.shell.entry.controller.wake_mailbox().sender();
        let opened = web_sign_in::open(&url, "artisan", move |end| match end {
            WebSignInEnd::Returned(_) => {}
            WebSignInEnd::Dismissed => {
                emit(Event::Cancel);
                match wake.send(()) {
                    Ok(()) | Err(aqua::mailbox::SendError::Full(())) => {}
                    Err(aqua::mailbox::SendError::Closed(())) => {
                        tracing::debug!("the sign-in page closed after the Editor's window");
                    }
                }
            }
        });
        match opened {
            Ok(()) => false,
            Err(error) => {
                self.shell.failures.link(url, &error);
                true
            }
        }
    }

    fn export_diagnostics(&self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        if let Some(workspace) = self.shell.entry.workspace() {
            let emit = workspace.settings_emit();
            let report = self.shell.build.diagnostics(self.shell.core.active_host());
            crate::ui::dialogs::save_file(
                ctx,
                id,
                &self.shell.dialogs,
                "artisan-diagnostics.txt",
                move |outcome| {
                    use crate::settings::view::ViewAction;
                    let result = match crate::ui::dialogs::chosen_path(outcome) {
                        Ok(Some(path)) => write_diagnostics(&path, &report),
                        Ok(None) => return,
                        Err(error) => Err(crate::core::Problem::detailed(
                            "Couldn't choose where to save diagnostics.",
                            error,
                        )),
                    };
                    emit(ViewAction::DiagnosticsExported(result));
                },
            );
        }
    }

    #[cfg(target_os = "ios")]
    fn choose_picture(&self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        use crate::settings::{management, view::ViewAction};
        if let Some(workspace) = self.shell.entry.workspace() {
            let emit = workspace.settings_emit();
            let request = ctx.dialog(id, crate::ui::dialogs::choose_picture_spec());
            self.shell.dialogs.route(request, move |outcome| {
                let chosen = crate::ui::dialogs::chosen_path(outcome).map_err(|error| {
                    crate::core::Problem::detailed("Couldn’t open the file picker.", error)
                });
                emit(ViewAction::Manage(management::Action::Picked(chosen)));
            });
        }
    }

    fn update(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, updates: ShellUpdates) -> bool {
        let mut failed = false;
        for effect in updates.settings_platform_effects {
            match effect {
                crate::shell::workspace::SettingsPlatformEffect::OpenUrl(url) => {
                    if let Err(error) = crate::shell::open_url(&url) {
                        self.shell.failures.link(url, &error);
                        failed = true;
                    }
                }
                #[cfg(any(target_os = "linux", target_os = "macos", windows))]
                crate::shell::workspace::SettingsPlatformEffect::BrowserSignIn(url) => {
                    if let Err(error) = crate::shell::open_url(&url) {
                        self.shell.core.account_mut().browser_launch_failed(&error);
                        failed = true;
                    }
                }
                #[cfg(target_arch = "wasm32")]
                crate::shell::workspace::SettingsPlatformEffect::BrowserSignIn(url) => {
                    if let Err(error) = crate::shell::navigate_to_sign_in(&url) {
                        self.shell.failures.link(url, &error);
                        failed = true;
                    }
                }
                #[cfg(target_os = "ios")]
                crate::shell::workspace::SettingsPlatformEffect::BrowserSignIn(url) => {
                    failed |= self.open_sign_in_page(url);
                }
                crate::shell::workspace::SettingsPlatformEffect::ExportDiagnostics => {
                    self.export_diagnostics(ctx, id);
                }
                #[cfg(target_os = "ios")]
                crate::shell::workspace::SettingsPlatformEffect::ChoosePicture => {
                    self.choose_picture(ctx, id);
                }
                crate::shell::workspace::SettingsPlatformEffect::CopyText(text) => {
                    if let Err(error) = ctx.clipboard().set_text(text) {
                        self.shell
                            .failures
                            .copy(crate::shell::action_failure::CopySubject::Text, &error);
                        failed = true;
                    }
                }
            }
        }
        if let Some(dark) = updates.theme_transition {
            let reduced = self.ui.ui().host().motion().reduced_motion()
                == aqua_ui::motion::ReducedMotion::Reduce;
            #[cfg(all(windows, feature = "capture"))]
            if self.render_tap.is_some() && !reduced {
                self.captured_transition = Some(theme_shimmer(dark));
            }
            begin_theme_transition(ctx, id, dark, reduced);
        }
        if updates.preferences_changed {
            self.apply_motion_policy(ctx);
            if let Err(error) = self.shell.apply_preferences(ctx, id) {
                tracing::error!(
                    error = %::diagnostics::chain(&error),
                    "could not apply window preferences"
                );
            }
        }
        if !updates.notifications.is_empty() {
            self.start_notifications(ctx, id);
        }
        if let Some(center) = &mut self.notifications {
            for effects in updates.notifications {
                if let Err(error) = center.apply(effects, &self.shell, ctx, id) {
                    tracing::warn!(
                        error = %::diagnostics::chain(&error),
                        "could not apply notification effects"
                    );
                }
            }
        }
        failed
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one rebuild pass: popups, views, mount and the frame request in order"
    )]
    fn rebuild(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        reason: FrameReason,
        invalidation: &Invalidation,
    ) {
        let _tm = Tm::new("rebuild");
        let _rebuild_span = crate::core::diagnostics::rebuild_stats::span("rb_total");
        self.shell.live.flushed(self.shell.core.clock().now());
        let notes = crate::core::diagnostics::rebuild_stats::take_notes();
        let mut reasons = invalidation.labels();
        reasons.extend(notes.iter().copied());
        crate::core::diagnostics::rebuild_stats::record_rebuild(&reasons);
        let Some(observed) = ctx.window_state(id).cloned() else {
            return;
        };
        let overlays = self.shell.overlay_insets(&observed);
        self.ui
            .ui_mut()
            .set_overlay_insets_beside(overlays.resting, overlays.beside);
        let insets = self.shell.page_insets(&observed);
        let window = self.shell.page(&observed);
        tracing::trace!(
            target: crate::core::diagnostics::PROFILE_TARGET,
            window = id.raw(),
            ?reason,
            causes = ?invalidation,
            ?notes,
            "rebuild"
        );
        let was_mounted = self.mounted;
        self.ui
            .ui_mut()
            .set_selection_background(Some(crate::ui::chrome::card::polar_selection()));
        self.ui.ui_mut().set_selection_ink(Some(
            crate::ui::chrome::card::POLAR_INK.to_reference_paint(),
        ));
        let epoch = self.ui.ui().tree().invalidation_epoch();
        let reduced =
            self.ui.ui().host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            workspace.marketplace.reduced_motion = reduced;
            if let Some(owner) = &mut workspace.composer {
                owner.set_reduced_motion(reduced);
            }
        }
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            if workspace.conversation.question_pages.source_view.is_none() {
                workspace.release_question_source(self.ui.ui_mut());
            }
            if workspace
                .conversation
                .question_pages
                .options_browser()
                .is_none()
            {
                workspace.release_question_options(self.ui.ui_mut());
            }
        }
        aqua_ui::style::set_root_letter_spacing_em(Some(
            self.shell.preferences.theme().typography.tracking_em,
        ));
        let build_span = crate::core::diagnostics::rebuild_stats::span("rb_build");
        self.companion.prepare(&self.shell);
        let built = self.views.build(&mut self.shell, self.ui.ui_mut(), &window);
        drop(build_span);
        aqua_core::checkpoint::reach();
        let element = match built {
            Ok(element) => window_root(
                element,
                self.views.control_bar(
                    &self.shell,
                    crate::frame::control_bar::Place {
                        daemon: self.shell.core.daemon_enabled(),
                        window_height: crate::measure::narrow(observed.inner_size.height),
                        bottom: insets.bottom,
                    },
                ),
                insets,
                &self.shell.preferences.theme(),
            ),
            Err(error) => {
                let problem = crate::core::Problem::caused_by(
                    "Something went wrong drawing this view.",
                    &error,
                );
                tracing::error!(error = ?problem.detail(), "could not build Editor view");
                self.show_failure(&problem, ctx, id, reason);
                self.shell.bind(ctx, id);
                return;
            }
        };
        let refresh_span = crate::core::diagnostics::rebuild_stats::span("rb_refresh");
        let result = if self.mounted {
            self.ui.ui_mut().refresh(vec![element])
        } else {
            self.ui.ui_mut().mount(|_| element)
        };
        drop(refresh_span);
        aqua_core::checkpoint::reach();
        match result {
            Ok(()) => {
                self.mounted = true;
                self.shell.entry.sync_editors(self.ui.ui_mut());
                let mounted_span = crate::core::diagnostics::rebuild_stats::span("rb_mounted");
                self.views
                    .mounted(&mut self.shell, self.ui.ui_mut(), ctx, id);
                drop(mounted_span);
                aqua_core::checkpoint::reach();
                let settings_visible =
                    matches!(self.shell.core.screen(), crate::core::Screen::Settings(_));
                let assets = self.shell.images().clone();
                if let Some(workspace) = self.shell.entry.workspace_mut() {
                    workspace.sync_marketplace_ui(self.ui.ui_mut());
                    workspace.sync_editor_ui(self.ui.ui_mut(), settings_visible);
                    workspace
                        .sync_composer_dialog(self.ui.ui_mut(), &self.shell.preferences.theme());
                    if workspace.sync_composer_popups(
                        &self.shell.core,
                        self.ui.ui_mut(),
                        &self.shell.preferences.theme(),
                        &assets,
                        ctx.now().as_secs_f64(),
                    ) {
                        ctx.request_frame(id, FrameReason::ANIMATION);
                    }
                }
                aqua_core::checkpoint::reach();
                self.sync_settings_popups(ctx.now().as_secs_f64());
                self.schedule_workspace_clocks(ctx, id);
                if let Some(delay) = self
                    .shell
                    .entry
                    .workspace()
                    .and_then(|workspace| workspace.conversation.landing_wait())
                {
                    ctx.request_animation_deadline(id, ctx.now() + delay);
                }
                if !was_mounted || self.ui.ui().tree().invalidation_epoch() != epoch {
                    ctx.request_frame(id, reason);
                }
            }
            Err(error) => {
                tracing::error!(%error, "could not mount Editor view");
                self.show_failure(
                    &crate::core::Problem::caused_by(
                        "Something went wrong drawing this view.",
                        &error,
                    ),
                    ctx,
                    id,
                    reason,
                );
            }
        }
        self.shell.bind(ctx, id);
    }

    fn refresh_transcript(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        reason: FrameReason,
    ) -> bool {
        let Some(window) = ctx.window_state(id).map(|state| self.shell.page(state)) else {
            return false;
        };
        let _tm = Tm::new("rebuild_transcript");
        let epoch = self.ui.ui().tree().invalidation_epoch();
        let refreshed = self
            .views
            .refresh_transcript(&mut self.shell, self.ui.ui_mut(), &window);
        if !refreshed {
            return false;
        }
        crate::core::diagnostics::rebuild_stats::record_event("transcript_subtree");
        self.shell.live.flushed(self.shell.core.clock().now());
        self.views
            .mounted(&mut self.shell, self.ui.ui_mut(), ctx, id);
        if self.ui.ui().tree().invalidation_epoch() != epoch {
            ctx.request_frame(id, reason);
        }
        self.shell.bind(ctx, id);
        true
    }

    fn refresh_drained(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        refresh: Refresh,
    ) -> bool {
        match refresh {
            Refresh::None | Refresh::Workspace => false,
            Refresh::Transcript => self.refresh_transcript(ctx, id, FrameReason::INPUT),
            Refresh::Sidebar | Refresh::SidebarFrame => self.refresh_sections(ctx, id, refresh),
            Refresh::Sections | Refresh::FrameSections => {
                let refreshed = self.refresh_sections(ctx, id, refresh);
                if refreshed {
                    let _mounted = crate::core::diagnostics::rebuild_stats::span("mounted");
                    self.shell.live.flushed(self.shell.core.clock().now());
                    self.views
                        .mounted(&mut self.shell, self.ui.ui_mut(), ctx, id);
                    self.shell.bind(ctx, id);
                }
                refreshed
            }
        }
    }

    fn show_failure(
        &mut self,
        problem: &crate::core::Problem,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        reason: FrameReason,
    ) {
        let card = failure_card(
            problem,
            page_insets(self.shell.insets),
            &self.shell.preferences.theme(),
        );
        let shown = if self.mounted {
            self.ui.ui_mut().refresh(vec![card])
        } else {
            self.ui.ui_mut().mount(|_| card)
        };
        match shown {
            Ok(()) => self.mounted = true,
            Err(error) => tracing::error!(%error, "could not show failure card"),
        }
        ctx.request_frame(id, reason);
    }

    fn close_settings_popups(&mut self) {
        close_popup(self.ui.ui_mut(), &mut self.font_popup);
        close_popup(self.ui.ui_mut(), &mut self.microphone_popup);
        close_popup(self.ui.ui_mut(), &mut self.speech_popup);
        for popup in &mut self.desktop_popups {
            close_popup(self.ui.ui_mut(), popup);
        }
        close_popup(self.ui.ui_mut(), &mut self.streaming_popup);
        close_popup(self.ui.ui_mut(), &mut self.artwork_popup);
        close_popup(self.ui.ui_mut(), &mut self.browser_popup);
        close_popup(self.ui.ui_mut(), &mut self.motion_popup);
        close_popup(self.ui.ui_mut(), &mut self.zoom_popup);
        close_popup(self.ui.ui_mut(), &mut self.subagent_popup);
        close_popup(self.ui.ui_mut(), &mut self.retention_popup);
        for slot in self.model_popups.iter_mut().rev() {
            close_popup(self.ui.ui_mut(), slot);
        }
        close_popup(self.ui.ui_mut(), &mut self.daemon_popup);
        close_popup(self.ui.ui_mut(), &mut self.version_popup);
        close_popup(self.ui.ui_mut(), &mut self.option_popup);
        close_popup(self.ui.ui_mut(), &mut self.gear_popup);
        self.version_anchor = None;
        self.option_anchor = None;
        self.gear_anchor = None;
    }

    fn sync_settings_popups(&mut self, now: f64) {
        let Some(workspace) = self.shell.entry.workspace() else {
            self.close_settings_popups();
            return;
        };
        let setup = self.shell.entry.setup.visible();
        let settings = if setup {
            &self.shell.entry.controller
        } else {
            &workspace.settings
        };
        let emit = || {
            if setup {
                self.shell.entry.emit()
            } else {
                workspace.settings_emit()
            }
        };
        let settings_open =
            setup || matches!(self.shell.core.screen(), crate::core::Screen::Settings(_));
        let font_open = settings_open && settings.font_select.borrow().is_open();
        #[cfg(not(target_arch = "wasm32"))]
        let speech_visible = self.shell.entry.setup.speech()
            || settings.shows(&self.shell.core, editor_core::SettingsPage::Speech);
        let streaming_open = settings_open && settings.streaming_select.borrow().is_open();
        let zoom_open = settings_open && settings.zoom_select.borrow().is_open();
        let subagent_open = settings_open && settings.subagent_select.borrow().is_open();
        let retention_open = settings_open && settings.retention_select.borrow().is_open();
        let theme = self.shell.preferences.theme();
        let font = font_open.then(|| {
            crate::settings::view::font_menu(settings, &self.shell.core, &theme, emit())
                .into_parts()
        });
        #[cfg(not(target_arch = "wasm32"))]
        let microphone = (speech_visible && settings.microphone_open()).then(|| {
            crate::settings::view::microphone_menu(settings, &self.shell.core, &theme, emit())
        });
        #[cfg(target_arch = "wasm32")]
        let microphone = None;
        #[cfg(not(target_arch = "wasm32"))]
        let speech = (speech_visible && settings.speech_select.borrow().is_open()).then(|| {
            crate::settings::view::speech_menu(settings, &self.shell.core, &theme, emit())
        });
        #[cfg(target_arch = "wasm32")]
        let speech = None;
        let streaming = streaming_open.then(|| {
            crate::settings::view::streaming_menu(settings, &self.shell.core, &theme, emit())
                .into_parts()
        });
        let zoom = zoom_open.then(|| {
            crate::settings::view::zoom_menu(settings, &self.shell.core, &theme, emit())
                .into_parts()
        });
        let host = self.shell.core.active_host();
        let subagent = host.filter(|_| subagent_open).map(|host| {
            crate::settings::view::subagent_menu(settings, host, &theme, emit()).into_parts()
        });
        let retention = host.filter(|_| retention_open).map(|host| {
            crate::settings::archive_view::retention_menu(settings, host, &theme, emit())
                .into_parts()
        });
        let (daemon_key, daemon) = if settings_open
            && let Some((key, menu)) = crate::settings::daemon::menu(settings, &theme, emit())
        {
            (key, Some(menu.into_parts()))
        } else {
            ("settings-daemon", None)
        };
        let menus = if settings_open && let Some(host) = host {
            let app = self.ui.ui();
            crate::settings::daemon::models::popups(
                settings,
                host,
                self.shell.core.clock().timestamp(),
                &theme,
                emit(),
                app.overlay_area().size(),
                crate::shell::wheel::kept_offset(app, crate::ui::scroll::MODEL_MENU).y,
            )
        } else {
            [None, None, None]
        };
        let ui = self.ui.ui_mut();
        for (index, menu) in menus.into_iter().enumerate() {
            let key = menu.as_ref().map_or("", |(key, _, _)| key.as_str());
            if self.model_keys[index] != key {
                for slot in self.model_popups[index..].iter_mut().rev() {
                    close_popup(ui, slot);
                }
                self.model_keys[index] = key.to_owned();
            }
            if let Some((key, element, options)) = menu {
                sync_popup(
                    ui,
                    &mut self.model_popups[index],
                    &key,
                    Some((element, options)),
                    now,
                );
            }
        }
        for (popup, key, content) in [
            (&mut self.daemon_popup, daemon_key, daemon),
            (&mut self.font_popup, "settings-font-set", font),
            (&mut self.speech_popup, "settings-speech-language", speech),
            (
                &mut self.microphone_popup,
                "settings-microphone",
                microphone,
            ),
            (
                &mut self.streaming_popup,
                "settings-streaming-mode",
                streaming,
            ),
            (&mut self.zoom_popup, "settings-zoom", zoom),
            (&mut self.subagent_popup, "settings-subagents", subagent),
            (
                &mut self.retention_popup,
                "settings-thread-retention",
                retention,
            ),
        ] {
            sync_popup(ui, popup, key, content, now);
        }
        if settings.shows(&self.shell.core, editor_core::SettingsPage::RemoteDesktops) {
            let menus = settings.desktops.popups(
                &self.shell.core.settings().preferences().remote_desktops,
                &theme,
                &emit(),
            );
            for (popup, (key, content)) in self.desktop_popups.iter_mut().zip(menus) {
                sync_popup(ui, popup, key, content, now);
            }
        } else {
            for popup in &mut self.desktop_popups {
                close_popup(ui, popup);
            }
        }
        self.sync_settings_menus(settings_open, now);
        self.sync_workspace_select_popups(settings_open, now);
    }

    fn sync_workspace_select_popups(&mut self, settings_open: bool, now: f64) {
        let Some(workspace) = self.shell.entry.workspace() else {
            return;
        };
        let open = settings_open && workspace.settings.artwork_select.borrow().is_open();
        let theme = self.shell.preferences.theme();
        let content = open.then(|| {
            crate::settings::view::artwork_menu(
                &workspace.settings,
                &self.shell.core,
                &theme,
                workspace.settings_emit(),
            )
            .into_parts()
        });
        sync_popup(
            self.ui.ui_mut(),
            &mut self.artwork_popup,
            "settings-displayed-artwork",
            content,
            now,
        );
        let open = settings_open && workspace.settings.browser_select.borrow().is_open();
        let content = open.then(|| {
            crate::settings::view::browser_menu(
                &workspace.settings,
                &self.shell.core,
                &theme,
                workspace.settings_emit(),
            )
            .into_parts()
        });
        sync_popup(
            self.ui.ui_mut(),
            &mut self.browser_popup,
            "settings-search-browser",
            content,
            now,
        );
        let open = settings_open && workspace.settings.motion_select.borrow().is_open();
        let content = open.then(|| {
            crate::settings::view::motion_menu(
                &workspace.settings,
                &self.shell.core,
                &theme,
                workspace.settings_emit(),
            )
            .into_parts()
        });
        sync_popup(
            self.ui.ui_mut(),
            &mut self.motion_popup,
            "settings-reduce-motion",
            content,
            now,
        );
    }

    fn sync_settings_menus(&mut self, settings_open: bool, now: f64) {
        let Some(workspace) = self.shell.entry.workspace() else {
            return;
        };
        let theme = self.shell.preferences.theme();
        let version = settings_open
            .then(|| {
                crate::settings::view::engine_version_menu(
                    &workspace.settings,
                    &self.shell.core,
                    &theme,
                    workspace.settings_emit(),
                )
            })
            .flatten()
            .map(|(key, menu)| (key, menu.into_parts()));
        let option = settings_open
            .then(|| {
                crate::settings::model_options::menu(
                    &workspace.settings,
                    &self.shell.core,
                    &theme,
                    workspace.settings_emit(),
                )
            })
            .flatten()
            .map(|(key, menu)| (key, menu.into_parts()));
        let gear = settings_open
            .then(|| {
                crate::settings::view::gear_menu(
                    &workspace.settings,
                    &self.shell.core,
                    &theme,
                    workspace.settings_emit(),
                )
            })
            .flatten()
            .map(|(key, menu)| (key, menu.into_parts()));
        let ui = self.ui.ui_mut();
        for (popup, shown_at, menu) in [
            (&mut self.version_popup, &mut self.version_anchor, version),
            (&mut self.option_popup, &mut self.option_anchor, option),
            (&mut self.gear_popup, &mut self.gear_anchor, gear),
        ] {
            let anchor = menu.as_ref().map(|(key, _)| key.clone());
            if anchor.is_some() && anchor != *shown_at {
                close_popup(ui, popup);
            }
            match menu {
                Some((key, content)) => sync_popup(ui, popup, &key, Some(content), now),
                None => sync_popup(ui, popup, "", None, now),
            }
            *shown_at = anchor;
        }
    }

    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    fn apply_network(&mut self) -> bool {
        let network = self.network.network();
        let changed = self.shell.core.set_network(network);
        if changed
            && !self.shell.core.network_available()
            && let Some(notifications) = &mut self.notifications
        {
            notifications.suspend();
        }
        changed
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one drain pass over shell, views and native effects with shared timing"
    )]
    fn drain(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, sections_changed: bool) {
        for control in self.shell.titlebar.take_actions() {
            let request = match control {
                aqua::prelude::CaptionControl::Minimize => {
                    aqua::prelude::WindowRequest::SetMinimized(id, true)
                }
                aqua::prelude::CaptionControl::Maximize => {
                    let Some(window) = ctx.window_state(id) else {
                        continue;
                    };
                    aqua::prelude::WindowRequest::SetMaximized(id, !window.maximized)
                }
                aqua::prelude::CaptionControl::Close => aqua::prelude::WindowRequest::Close(id),
            };
            if let Err(error) = ctx.request_window(request) {
                tracing::warn!(%error, "could not apply caption action");
            }
        }
        let active = ctx.window_state(id).is_some_and(|window| window.focused);
        if let Some(notifications) = &mut self.notifications
            && let Err(error) = notifications.drain(&mut self.shell, ctx, id)
        {
            tracing::warn!(
                error = %::diagnostics::chain(&error),
                "could not activate notification"
            );
        }
        let mut causes = Invalidation::default();
        let noted = self.views.take_invalidation();
        let mut domain_changed = causes.note(Cause::Sections, sections_changed) | !noted.is_empty();
        causes.extend(noted);
        domain_changed |= causes.note(Cause::Titlebar, self.shell.titlebar.take_changed());
        domain_changed |= causes.note(
            Cause::ViewEvents,
            self.views
                .take_events(&mut self.shell, self.ui.ui(), ctx, id),
        );
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            domain_changed |= causes.note(
                Cause::CodeActions,
                workspace.drain_code_actions(&mut self.shell.failures, ctx, id),
            );
            domain_changed |= causes.note(
                Cause::QuestionSource,
                workspace.drain_question_source(&self.shell.core, &self.shell.dialogs, ctx, id),
            );
            domain_changed |= causes.note(
                Cause::Inspector,
                workspace.drain_inspector(
                    &mut self.shell.core,
                    &self.shell.dialogs,
                    self.ui.ui_mut(),
                    ctx,
                    id,
                ),
            );
        }
        let drain_span = crate::core::diagnostics::rebuild_stats::span("shell_drain");
        let mut updates = self.shell.drain(active, self.ui.ui_mut());
        drop(drain_span);
        let drained = std::mem::take(&mut updates.causes);
        domain_changed |= !drained.is_empty();
        causes.extend(drained);
        domain_changed |= causes.note(
            Cause::ComposerImage,
            self.views
                .open_composer_images(&mut self.shell, self.ui.ui_mut()),
        );
        if let Some(wait) = self.shell.live.remaining(self.shell.core.clock().now()) {
            ctx.request_animation_deadline(id, ctx.now() + wait);
        }
        aqua_core::checkpoint::reach();
        domain_changed |= causes.note(Cause::WorkspaceActions, self.update(ctx, id, updates));
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            workspace.choose_composer_files(&self.shell.dialogs, ctx, id);
        }
        aqua_core::checkpoint::reach();
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            workspace.sync_marketplace_ui(self.ui.ui_mut());
            let settings_visible =
                matches!(self.shell.core.screen(), crate::core::Screen::Settings(_));
            workspace.sync_editor_ui(self.ui.ui_mut(), settings_visible);
        }
        self.sync_composer_motion(ctx, id);
        self.shell.bind(ctx, id);
        if !self.mounted {
            causes.note(Cause::Unmounted, true);
        }
        if domain_changed || !self.mounted {
            ctx.request_frame(id, FrameReason::ANIMATION);
            if !traced_refresh(id, RefreshPath::Drain, &causes, || {
                self.refresh_drained(ctx, id, causes.refresh())
            }) {
                self.rebuild(ctx, id, FrameReason::INPUT, &causes);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(paste) = &self.browser_paste {
            paste.sync(self.ui.ui());
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(history) = self.browser_history.as_mut() {
            history.sync(&self.shell.core);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(input) = &self.browser_input {
            input.sync(self.ui.ui());
        }
        #[cfg(target_arch = "wasm32")]
        self.update_browser_startup(browser_startup::Event::Drained);
    }

    #[cfg(target_arch = "wasm32")]
    fn update_browser_startup(&mut self, event: browser_startup::Event) {
        self.browser_startup.update(event, |canvas| {
            let core = &self.shell.core;
            let ready = crate::web::finish_startup(canvas, core, self.ui.ui());
            if !ready {
                update_browser_startup_stage(canvas, core);
            }
            ready
        });
    }

    #[cfg(target_arch = "wasm32")]
    fn drain_browser_input(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        if let Some(input) = self.browser_input.as_mut() {
            for (target, event) in input.drain() {
                if self.ui.ui().tree().focused() == Some(target) {
                    self.on_input(ctx, id, &event);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum RefreshPath {
    Drain,
    Animation,
    FrameCompleted,
}

fn traced_refresh(
    id: AquaWindowId,
    path: RefreshPath,
    causes: &Invalidation,
    refresh: impl FnOnce() -> bool,
) -> bool {
    let refreshed = refresh();
    tracing::trace!(
        target: crate::core::diagnostics::PROFILE_TARGET,
        window = id.raw(),
        ?path,
        ?causes,
        refreshed,
        "refresh"
    );
    refreshed
}

impl<V: SectionViews> Application for ShellApplication<V> {
    fn on_external_file_drag(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        event: &aqua::ExternalFileDrag,
    ) {
        self.ui.on_external_file_drag(ctx, id, event);
        self.drain(ctx, id, false);
    }

    fn input_invalidation_epoch(&self, id: AquaWindowId) -> u64 {
        self.ui.ui().input_invalidation_epoch(id)
    }

    fn color_profile(&self) -> aqua_core::ColorProfile {
        self.ui.color_profile()
    }
    fn color_profile_for(&self, id: AquaWindowId) -> aqua_core::ColorProfile {
        self.ui.color_profile_for(id)
    }
    fn on_click_settings(&mut self, settings: aqua_core::ClickSettings) {
        self.ui.on_click_settings(settings);
    }
    fn on_start(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        self.ui.on_start(ctx, id);
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        self.apply_network();
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(links) = &self.links {
            links.bind(ctx, id);
        }
        if let Some(window) = ctx.window_state(id) {
            let ui = self.ui.ui_mut();
            ui.set_viewport(
                crate::measure::narrow(window.inner_size.width),
                crate::measure::narrow(window.inner_size.height),
                crate::measure::narrow(window.scale_factor),
            );
            set_window_scale(ui, crate::measure::narrow(window.scale_factor));
        }
        self.shell.preferences.system =
            editor_ui::preferences::SystemAccess::from_os(ctx.system_preferences());
        self.shell.bind(ctx, id);
        #[cfg(target_arch = "wasm32")]
        if let Some(input) = &self.browser_input {
            input.bind(ctx, id);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(paste) = &self.browser_paste {
            paste.bind(ctx, id);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(history) = &self.browser_history {
            history.bind(ctx, id);
        }
        if let Some(updates) = self.initial.take() {
            self.update(ctx, id, updates);
        }
        if self.fit_launch {
            fit_launch_to_display(ctx, id);
        }
        self.drain(ctx, id, true);
    }
    fn can_close(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) -> bool {
        self.ui.can_close(ctx, id)
    }
    fn on_wake(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        let _tm = Tm::new("wake");
        let _span = crate::core::diagnostics::rebuild_stats::span("on_wake");
        self.ui.on_wake(ctx, id);
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        let network_changed = self.apply_network();
        let changed = self.views.wake(&mut self.shell, self.ui.ui_mut(), ctx, id);
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        let changed = network_changed || changed;
        #[cfg(any(windows, target_os = "linux"))]
        let changed = self
            .links
            .as_mut()
            .is_some_and(|links| links.deliver(ctx, id, &mut self.shell))
            || changed;
        #[cfg(target_arch = "wasm32")]
        self.drain_browser_input(ctx, id);
        #[cfg(target_arch = "wasm32")]
        if let Some(screen) = self
            .browser_history
            .as_mut()
            .and_then(browser_history::BrowserHistory::popped)
        {
            self.shell.navigate(screen);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(paste) = self.browser_paste.as_mut() {
            let delivered = paste.deliver(self.ui.ui_mut());
            if !delivered.files.is_empty() {
                let count = delivered.files.len();
                let attached = self
                    .shell
                    .entry
                    .workspace()
                    .and_then(|workspace| workspace.composer())
                    .is_some_and(|composer| composer.attach_browser_files(delivered.files));
                if !attached {
                    tracing::warn!(count, "dropped or pasted files have no composer to land in");
                }
            }
            if delivered.changed {
                ctx.request_frame(id, FrameReason::INPUT);
            }
        }
        self.drain(ctx, id, changed);
    }
    fn on_animation_frame(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, _now: Instant) {
        if ctx.window_state(id).is_some_and(|window| window.occluded) {
            return;
        }
        let _tm = Tm::new("animation");
        let landed = self
            .shell
            .entry
            .workspace_mut()
            .is_some_and(|workspace| workspace.conversation.expire_landing());
        let animated = self
            .views
            .animate(&mut self.shell, self.ui.ui_mut(), ctx, id);
        let mut causes = self.views.take_invalidation();
        causes.note(Cause::LandingExpiry, landed);
        self.advance_workspace_motion(ctx, id, &mut causes);
        if (animated || !causes.is_empty())
            && !traced_refresh(id, RefreshPath::Animation, &causes, || {
                self.refresh_sections(ctx, id, causes.refresh())
            })
        {
            self.rebuild(ctx, id, FrameReason::ANIMATION, &causes);
        }
        self.advance_hover_animations(ctx, id);
        if let Some(wait) = self.shell.live.remaining(self.shell.core.clock().now()) {
            if wait.is_zero() {
                self.drain(ctx, id, false);
            } else {
                ctx.request_animation_deadline(id, ctx.now() + wait);
            }
        }
    }
    fn on_frame_completed(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, sequence: u64) {
        #[cfg(feature = "qualification")]
        if self.notifications_start == NotificationStart::Disabled
            && let Err(error) =
                crate::qualification::observation::record_native_state(&self.shell, sequence)
        {
            tracing::warn!(
                error = %::diagnostics::chain(&error),
                "could not record qualification state"
            );
        }
        let _tm = Tm::new("fc");
        let _span = crate::core::diagnostics::rebuild_stats::span("on_fc");
        let signed_in = self.shell.entry.workspace().is_some();
        if (signed_in || !cfg!(any(target_vendor = "apple", target_arch = "wasm32")))
            && self.start_notifications(ctx, id)
        {
            self.drain(ctx, id, false);
        }
        crate::core::diagnostics::open_timing::presented();
        self.ui.on_frame_completed(ctx, id, sequence);
        #[cfg(target_arch = "wasm32")]
        self.update_browser_startup(browser_startup::Event::Presented);
        self.shell.bind(ctx, id);
        let views_changed =
            self.views
                .frame_completed(&mut self.shell, self.ui.ui_mut(), ctx, id, sequence);
        let mut causes = Invalidation::default();
        let noted = self.views.take_invalidation();
        let mut refresh = causes.note(Cause::ViewsFrame, views_changed) | !noted.is_empty();
        causes.extend(noted);
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            refresh |= causes.note(
                Cause::CodeActions,
                workspace.drain_code_actions(&mut self.shell.failures, ctx, id),
            );
            if workspace
                .markdown
                .borrow()
                .reveal_heatmaps(self.ui.ui_mut())
            {
                ctx.request_frame(id, FrameReason::ANIMATION);
            }
        }
        if refresh
            && !traced_refresh(id, RefreshPath::FrameCompleted, &causes, || {
                self.refresh_sections(ctx, id, causes.refresh())
            })
        {
            self.rebuild(ctx, id, FrameReason::ANIMATION, &causes);
        }
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(self.ui.ui().cursor())
    }
    fn cursor_for(&self, id: AquaWindowId) -> Option<CursorIcon> {
        self.ui.cursor_for(id)
    }
    fn step_input(&mut self, id: AquaWindowId, input: aqua::RuntimeInput) {
        let _tm = Tm::new("step");
        self.ui.step_input(id, input);
    }
    fn take_output(&mut self, id: AquaWindowId) -> aqua::RuntimeOutput {
        let _tm = Tm::new("take");
        let output = self.ui.take_output(id);
        #[cfg(feature = "capture")]
        if let Some(tap) = &self.render_tap {
            tap.borrow_mut().extend(output.render.iter().cloned());
        }
        output
    }
    fn on_dialog(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        request: aqua_protocol::RequestId,
        outcome: aqua_protocol::DialogOutcome,
    ) {
        if !self.shell.dialogs.complete(request, outcome.clone()) {
            self.ui.on_dialog(ctx, id, request, outcome);
        }
        self.drain(ctx, id, false);
    }
    fn on_window_event(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, event: &WindowEvent) {
        let _tm = Tm::new("winev");
        self.ui.on_window_event(ctx, id, event);
        if matches!(event, WindowEvent::Destroyed(..)) {
            self.shell.dialogs.clear();
        }
        if let WindowEvent::ScaleChanged(_, scale) = event {
            set_window_scale(self.ui.ui_mut(), crate::measure::narrow(*scale));
        }
        match event {
            WindowEvent::Resized(..) => {
                let rebuild = !self.mounted
                    || ctx
                        .window_state(id)
                        .map(|state| self.shell.page(state))
                        .is_none_or(|window| self.views.resize_needs_rebuild(&self.shell, &window));
                self.drain(ctx, id, rebuild);
            }
            WindowEvent::ScaleChanged(..) | WindowEvent::Fullscreen(..) => {
                self.drain(ctx, id, true);
            }
            WindowEvent::ThemeChanged(..) | WindowEvent::PreferencesChanged(..) => {
                let system =
                    editor_ui::preferences::SystemAccess::from_os(ctx.system_preferences());
                if self.shell.preferences.system != system {
                    self.shell.preferences.system = system;
                    self.apply_motion_policy(ctx);
                    self.drain(ctx, id, true);
                }
            }
            WindowEvent::Focused(_, focused) => {
                self.drain(ctx, id, true);
                if *focused {
                    ctx.request_frame(id, FrameReason::ANIMATION);
                }
            }
            WindowEvent::DisplayChanged(_, display) => {
                let rate = crate::settings::display::DisplayRate::of(display.refresh);
                if self.shell.entry.show_display_rate(rate) {
                    self.drain(ctx, id, true);
                }
            }
            WindowEvent::InsetsChanged(_, insets) => {
                if self.shell.insets != *insets {
                    self.shell.insets = *insets;
                    self.drain(ctx, id, true);
                }
            }
            WindowEvent::PostureChanged(_, posture) => {
                if self.shell.posture != *posture {
                    self.shell.posture = *posture;
                    self.drain(ctx, id, true);
                }
            }
            WindowEvent::Occluded(_, hidden) => {
                #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
                {
                    self.network.cover(*hidden);
                    self.apply_network();
                }
                self.drain(ctx, id, false);
                if !hidden {
                    ctx.request_frame(id, FrameReason::ANIMATION);
                }
            }
            WindowEvent::CloseRequested(_)
            | WindowEvent::RedrawRequested(_)
            | WindowEvent::Destroyed(_) => {}
        }
    }
    fn on_open_url(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, url: &str) {
        if let Some(screen) = link_screen(url) {
            self.shell.navigate(screen);
            self.drain(ctx, id, true);
        }
    }
    fn on_editing_conventions(&mut self, conventions: aqua_core::EditingConventions) {
        self.ui.on_editing_conventions(conventions);
    }
    fn touch_target(&self, id: AquaWindowId, at: aqua_core::Point) -> aqua_core::TouchTarget {
        if self.views.takes_touches(self.ui.ui(), at) {
            aqua_core::TouchTarget::Contacts
        } else {
            self.ui.touch_target(id, at)
        }
    }
    fn edit_menu(&self, id: AquaWindowId) -> Option<aqua_core::EditMenu> {
        let menu = self.ui.edit_menu(id);
        if cfg!(not(target_os = "ios")) && menu == Some(aqua_core::EditMenu::Reading) {
            self.views.touch_selected();
        }
        menu
    }
    fn leave_text(&mut self, id: AquaWindowId, exit: aqua_core::TextExit) -> bool {
        self.ui.leave_text(id, exit)
    }
    fn on_hardware_key(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        key: aqua_core::HardwareKey,
    ) {
        if self.views.hardware_key(&self.shell, ctx, key) {
            self.drain(ctx, id, true);
        }
    }
    fn on_input(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, event: &InputEvent) {
        let _tm = Tm::new("input");
        #[cfg(target_arch = "wasm32")]
        self.drain_browser_input(ctx, id);
        if self.model_popups[0].is_some() {
            if let InputEvent::PointerDown(pointer, aqua_core::PointerButton::Secondary) = event
                && self.model_popups[0]
                    .as_ref()
                    .and_then(|popup| popup.bounds(self.ui.ui()))
                    .is_some_and(|rect| rect.contains(pointer.position))
                && let Some(workspace) = self.shell.entry.workspace()
                && let Some(host) = self.shell.core.active_host()
                && crate::settings::daemon::models::context(
                    &workspace.settings,
                    self.ui.ui(),
                    host,
                    self.shell.core.clock().timestamp(),
                    pointer.position,
                    workspace.settings_emit(),
                )
            {
                self.drain(ctx, id, true);
                ctx.request_frame(id, FrameReason::ANIMATION);
                return;
            }
            let outside = match event {
                InputEvent::PointerDown(pointer, aqua_core::PointerButton::Primary) => {
                    !self.model_popups.iter().flatten().any(|popup| {
                        popup
                            .bounds(self.ui.ui())
                            .is_some_and(|bounds| bounds.contains(pointer.position))
                    })
                }
                InputEvent::KeyDown(key) => {
                    key.key == aqua_core::Key::Named(aqua_core::NamedKey::Escape)
                }
                _ => false,
            };
            if outside {
                for popup in self.model_popups.iter_mut().rev() {
                    close_popup(self.ui.ui_mut(), popup);
                }
                self.drain(ctx, id, true);
                ctx.request_frame(id, FrameReason::ANIMATION);
                return;
            }
        }
        for popup in [
            &mut self.font_popup,
            &mut self.speech_popup,
            &mut self.microphone_popup,
            &mut self.streaming_popup,
            &mut self.artwork_popup,
            &mut self.browser_popup,
            &mut self.motion_popup,
            &mut self.zoom_popup,
            &mut self.subagent_popup,
            &mut self.retention_popup,
            &mut self.daemon_popup,
            &mut self.version_popup,
            &mut self.option_popup,
            &mut self.gear_popup,
        ]
        .into_iter()
        .chain(self.desktop_popups.iter_mut())
        .flatten()
        {
            match popup.request_dismissal(self.ui.ui_mut(), event, ctx.now().as_secs_f64()) {
                Ok(true) => {
                    ctx.request_frame(id, FrameReason::ANIMATION);
                    return;
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not dismiss settings popup");
                }
            }
        }
        let dismissed = self.composer_takes(ctx, id, event);
        if dismissed {
            ctx.request_frame(id, FrameReason::ANIMATION);
            self.drain(ctx, id, false);
            return;
        }
        let mut glided = false;
        let consumed = {
            let _tm = Tm::new("input.route");
            let pre = {
                let _tm = Tm::new("input.pre");
                self.views
                    .pre_input(&mut self.shell, self.ui.ui_mut(), event, ctx.now())
            };
            if let Some(consumed) = pre {
                glided = matches!(event, InputEvent::Scroll { .. });
                consumed
            } else {
                let _tm = Tm::new("input.ui");
                self.ui.on_input(ctx, id, event);
                self.ui.ui().last_input_consumed()
            }
        };
        if let Some(workspace) = self.shell.entry.workspace_mut() {
            let _tm = Tm::new("input.switch_dialog");
            workspace.sync_switch_dialog_input(self.ui.ui_mut());
        }
        let changed = {
            let _tm = Tm::new("input.views");
            self.views
                .input(&mut self.shell, self.ui.ui_mut(), ctx, id, event, consumed)
        };
        if glided && !changed {
            return;
        }
        let _tm_drain = Tm::new("input.drain");
        self.drain(ctx, id, changed);
        self.advance_hover_animations(ctx, id);
    }
    fn on_files_dropped_at(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        paths: &[std::path::PathBuf],
        at: Option<aqua_core::Point>,
    ) {
        self.ui.on_files_dropped_at(ctx, id, paths, at);
        self.drain(ctx, id, false);
    }
    fn on_a11y_action(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        request: &A11yActionRequest,
    ) {
        let moves = moves_the_transcript(self.ui.ui(), request);
        self.ui.on_a11y_action(ctx, id, request);
        if moves {
            self.views.reader_moved_transcript();
        }
        self.drain(ctx, id, false);
    }
    fn prepare_accessibility(
        &mut self,
        window: &ObservedWindowState,
        now: Instant,
    ) -> Option<Instant> {
        self.ui.prepare_accessibility(window, now)
    }
    fn a11y_nodes(&self) -> Option<(NodeId, NodeId, Vec<A11yNode>)> {
        self.ui.a11y_nodes()
    }
    fn a11y_nodes_for(&self, id: AquaWindowId) -> Option<(NodeId, NodeId, Vec<A11yNode>)> {
        self.ui.a11y_nodes_for(id)
    }
    fn a11y_revision_for(&self, id: AquaWindowId) -> Option<u64> {
        self.ui.ui().a11y_revision_for(id)
    }
    fn chrome_regions(&self, window: &ObservedWindowState) -> Option<DragRegions> {
        let mut regions = self
            .shell
            .titlebar
            .regions()
            .or_else(|| self.ui.chrome_regions(window));
        if cfg!(target_os = "macos") {
            let regions = regions.get_or_insert_with(DragRegions::default);
            regions.draggable.push((
                0.0,
                0.0,
                window.inner_size.width,
                f64::from(crate::shell::layout::TITLEBAR_HEIGHT) / window.zoom,
            ));
        }
        regions
    }
    fn externals(&mut self, frame: &mut ExternalFrame<'_>) {
        let _tm = Tm::new("ext");
        self.views
            .advance_glides(&mut self.shell, self.ui.ui_mut(), frame.now);
        let supported = Some(false);
        if self.shell.meshes_supported.replace(supported) != supported {
            self.shell.meshes_changed.set(true);
            let _queued = self.shell.core.wake_mailbox().sender().send(());
        }
        if self
            .shell
            .live
            .remaining(self.shell.core.clock().now())
            .is_some_and(|wait| wait.is_zero())
        {
            let _queued = self.shell.core.wake_mailbox().sender().send(());
        }
        crate::core::diagnostics::open_timing::externals_begin();
        let started = crate::shell::stopwatch::Stopwatch::start();
        self.ui.externals(frame);
        crate::core::diagnostics::open_timing::scene(started.measured());
    }
    fn build_scene(&mut self, window: &ObservedWindowState, now: Instant) -> Option<Instant> {
        let _tm = Tm::new("scene");
        let reduced =
            self.ui.ui().host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let next = self
            .companion
            .step(&self.shell, self.ui.ui_mut(), reduced, now);
        let deadline = self
            .ui
            .build_scene(window, now)
            .into_iter()
            .chain(next)
            .min();
        if self.views.glide_active() {
            Some(now)
        } else {
            deadline
        }
    }
    fn scene_mut(&mut self, id: AquaWindowId) -> Option<&mut Scene> {
        self.ui.scene_mut(id)
    }
    fn reactive_runtime(&self) -> Option<&aqua_reactive::Runtime> {
        self.ui.reactive_runtime()
    }
    fn reactive_runtime_for(&self, id: AquaWindowId) -> Option<&aqua_reactive::Runtime> {
        self.ui.reactive_runtime_for(id)
    }
}

#[cfg(target_arch = "wasm32")]
fn update_browser_startup_stage(canvas: &web_sys::HtmlCanvasElement, core: &crate::core::Core) {
    use crate::core::{ConnectionStatus, EntryGate};

    let stage = if core.account().browser_session_pending()
        || matches!(core.entry_gate(), EntryGate::Restoring)
    {
        "session"
    } else {
        match core.active_host().map(|host| &host.status) {
            Some(ConnectionStatus::Connecting) => "computer",
            Some(ConnectionStatus::Reconnecting { .. }) => "reconnecting",
            None if core.opening_forge() => "computer",
            Some(ConnectionStatus::Live | ConnectionStatus::Offline { .. }) | None => "workspace",
        }
    };
    let attribute = "data-startup-stage";
    if canvas.get_attribute(attribute).as_deref() != Some(stage)
        && let Err(error) = canvas.set_attribute(attribute, stage)
    {
        web_sys::console::error_1(&error);
    }
}

fn moves_the_transcript(ui: &UiApp, request: &A11yActionRequest) -> bool {
    use aqua_protocol::A11yAction;
    let Some(transcript) = crate::shell::wheel::keyed_node(ui, "conversation-transcript") else {
        return false;
    };
    match request.action {
        A11yAction::Scroll(_) | A11yAction::SetScrollOffset => request.node == transcript,
        A11yAction::ScrollIntoView => {
            std::iter::successors(Some(request.node), |node| ui.tree().get(*node)?.parent)
                .any(|node| node == transcript)
        }
        A11yAction::Press
        | A11yAction::Focus
        | A11yAction::SetValue
        | A11yAction::ReplaceSelectedText
        | A11yAction::Expand
        | A11yAction::Collapse
        | A11yAction::Increment
        | A11yAction::Decrement
        | A11yAction::ShowContextMenu
        | A11yAction::Other(_) => false,
    }
}

fn close_popup(ui: &mut UiApp, slot: &mut Option<crate::ui::popover::AnimatedPickerHost>) {
    if let Some(popup) = slot.take() {
        popup.dispose(ui);
    }
}

fn sync_popup(
    ui: &mut UiApp,
    slot: &mut Option<crate::ui::popover::AnimatedPickerHost>,
    key: &str,
    content: Option<(Element, aqua_ui::popup::PopupOptions)>,
    now: f64,
) {
    if slot.as_ref().is_some_and(|popup| !popup.is_open(ui)) {
        *slot = None;
    }
    let Some((element, options)) = content else {
        if let Some(popup) = slot.as_mut().filter(|popup| !popup.is_closing())
            && let Err(error) = popup.begin_close(ui, now)
        {
            tracing::warn!(error = %diagnostics::chain(&error), "could not close settings popup");
        }
        return;
    };
    if let Some(popup) = slot.as_mut() {
        if let Err(error) = popup.refresh_content(ui, element) {
            tracing::warn!(error = %diagnostics::chain(&error), "could not refresh settings popup");
        }
        return;
    }
    let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
    let mut nodes = ui.tree().nodes_with_key(hash).into_iter();
    let Some(owner) = nodes.next() else {
        return;
    };
    if nodes.next().is_some() {
        return;
    }
    match crate::ui::popover::AnimatedPickerHost::open_options(ui, owner, element, options, now) {
        Ok(popup) => *slot = Some(popup),
        Err(error) => {
            tracing::warn!(error = %diagnostics::chain(&error), "could not open settings popup");
        }
    }
}

pub(crate) fn link_screen(url: &str) -> Option<crate::core::Screen> {
    use crate::core::{DeepLinkError, Screen};
    match Screen::from_link(url) {
        Ok(screen) => Some(screen),
        Err(DeepLinkError::NotALink) => None,
        Err(DeepLinkError::Url { source, .. }) => {
            tracing::warn!(error = %source, "ignored an invalid Editor link");
            None
        }
        Err(DeepLinkError::Refused { reason, .. }) => {
            tracing::warn!(reason, "ignored an unsupported Editor link");
            None
        }
    }
}

fn fit_launch_to_display(ctx: &mut AppCtx<'_>, id: AquaWindowId) {
    let Some(desired) = ctx.window_state(id).map(|window| window.inner_size) else {
        return;
    };
    let mut minimum = desired;
    minimum.width = f64::from(crate::shell::layout::MIN_WINDOW_WIDTH);
    minimum.height = f64::from(crate::shell::layout::MIN_WINDOW_HEIGHT);
    let Some(fitted) = ctx
        .display(id)
        .and_then(|display| display.fit_window(desired, minimum))
    else {
        return;
    };
    if fitted == desired {
        return;
    }
    let requested = ctx
        .request_window(aqua::prelude::WindowRequest::SetInnerSize(id, fitted))
        .and_then(|()| ctx.request_window(aqua::prelude::WindowRequest::Center(id)));
    if let Err(error) = requested {
        tracing::warn!(%error, "could not fit the launch window to the display");
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "the safe area comes from the platform, not from a spacing token"
)]
fn failure_card(
    problem: &crate::core::Problem,
    insets: aqua_core::Insets,
    theme: &crate::ui::theme::ArtisanTheme,
) -> Element {
    use crate::ui::kit::pane::sheet;
    const WIDTH: f32 = 480.0;
    let card = crate::ui::kit::ProblemNotice::new("view-failure-problem", *theme, problem)
        .build()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .max_width(Length::Px(WIDTH)),
        );
    window_root(
        Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .layout("column")
            .style(
                Style::new()
                    .align(aqua_ui::AlignItems::CENTER)
                    .justify(aqua_ui::JustifyContent::CENTER),
            )
            .style(sheet(theme))
            .child(card)
            .build(),
        None,
        insets,
        theme,
    )
}

#[expect(
    clippy::disallowed_types,
    reason = "the safe area comes from the platform, not from a spacing token"
)]
pub(crate) fn page_insets(insets: ViewInsets) -> aqua_core::Insets {
    aqua_core::Insets {
        left: crate::measure::narrow(insets.left),
        right: crate::measure::narrow(insets.right),
        top: crate::measure::narrow(insets.top),
        bottom: crate::measure::narrow(insets.bottom_edge()),
    }
}

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the safe area comes from the platform, not from a spacing token"
)]
fn window_root(
    element: Element,
    control_bar: Option<Element>,
    insets: aqua_core::Insets,
    theme: &crate::ui::theme::ArtisanTheme,
) -> Element {
    let page = if insets == aqua_core::Insets::default() {
        element
    } else {
        Container::column()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0))
                    .padding_insets(insets),
            )
            .style(crate::ui::kit::surface::frame(theme))
            .child(element.style(
                Style::new().background_paint(aqua_core::BackgroundPaint::Solid(
                    theme.colors.frame.fade(0.0).to_reference_paint(),
                )),
            ))
            .children(control_bar)
            .build()
    };
    page.role(aqua_core::Role::Group)
        .aria_label(crate::shell::host::WINDOW_NAME)
        .aria_language(crate::shell::host::INTERFACE_LANGUAGE)
}

pub(crate) struct Tm {
    name: &'static str,
    started: crate::shell::stopwatch::Stopwatch,
    heap: aqua::profile::alloc::HeapCounts,
    _span: crate::core::diagnostics::rebuild_stats::Span,
}
const DEFAULT_THRESHOLD_MS: f64 = 3.0;

impl Tm {
    fn threshold_ms() -> Option<f64> {
        static VALUE: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
        *VALUE.get_or_init(|| match std::env::var("AQUA_TM_MS") {
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => {
                tracing::warn!(%error, "AQUA_TM_MS is unreadable; timing spans over 3 ms");
                Some(DEFAULT_THRESHOLD_MS)
            }
            Ok(value) => Some(value.parse().unwrap_or_else(|error| {
                tracing::warn!(%error, value, "AQUA_TM_MS is not a number; timing spans over 3 ms");
                DEFAULT_THRESHOLD_MS
            })),
        })
    }

    pub(crate) fn new(name: &'static str) -> Self {
        crate::core::diagnostics::rebuild_stats::record_event(name);
        Self {
            name,
            started: crate::shell::stopwatch::Stopwatch::start(),
            heap: aqua::profile::alloc::snapshot(),
            _span: crate::core::diagnostics::rebuild_stats::span(name),
        }
    }
}
impl Drop for Tm {
    fn drop(&mut self) {
        let ms = self.started.measured().as_secs_f64() * 1000.0;
        if aqua::profile::enabled() {
            let heap = aqua::profile::alloc::snapshot().since(self.heap);
            if ms > 0.25 || heap.allocs > 8 {
                let name = self.name;
                aqua::profile::note(|| format!("{name}={ms:.2}ms/a{}", heap.allocs));
            }
        }
        if Self::threshold_ms().is_some_and(|threshold| ms > threshold) {
            tracing::info!(target: "tm", what = self.name, ms);
        }
    }
}

#[cfg(all(test, feature = "qualification"))]
#[path = "../../tests/qualification/native.rs"]
mod native_tests;

pub(crate) fn begin_theme_transition(
    ctx: &mut AppCtx<'_>,
    id: AquaWindowId,
    dark: bool,
    reduced: bool,
) {
    if reduced {
        return;
    }
    let transition = theme_shimmer(dark);
    if let Err(error) = ctx.request_window(
        aqua::prelude::WindowRequest::BeginHslSnapshotTransition(id, transition),
    ) {
        tracing::warn!(%error, "could not start theme transition");
    }
}

fn theme_shimmer(dark: bool) -> aqua_core::scene::HslSnapshotTransition {
    let mode = if dark {
        crate::ui::theme::ThemeMode::Dark
    } else {
        crate::ui::theme::ThemeMode::Light
    };
    let shimmer = crate::ui::theme::ArtisanTheme::for_mode(mode)
        .colors
        .link
        .fade(0.45)
        .to_reference_text_color();
    aqua_core::scene::HslSnapshotTransition {
        duration: std::time::Duration::from_millis(700),
        band: 0.18,
        shimmer,
    }
}

#[cfg(test)]
#[path = "../../tests/shell/application/idle_wakes.rs"]
mod idle_wakes;

#[cfg(not(target_arch = "wasm32"))]
fn write_diagnostics(path: &std::path::Path, report: &str) -> Result<(), crate::core::Problem> {
    std::fs::write(path, report.as_bytes()).map_err(|source| {
        let error = crate::settings::about::WriteDiagnosticsError {
            path: path.to_path_buf(),
            source,
        };
        crate::core::Problem::caused_by("Couldn't save the diagnostics file.", &error)
    })
}

#[cfg(target_arch = "wasm32")]
fn write_diagnostics(path: &std::path::Path, report: &str) -> Result<(), crate::core::Problem> {
    let parts = web_sys::js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(report));
    crate::core::browser_download::text(&path.to_string_lossy(), &parts).map_err(|error| {
        crate::core::Problem::caused_by("Couldn't save the diagnostics file.", &error)
    })
}
