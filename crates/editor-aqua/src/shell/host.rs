use crate::core::{
    Core, CoreEvent, EditorFiles, HostEvent, HostId, Screen, SettingsPage, SettingsSection,
    ThreadChange,
};
use crate::settings::about::BuildInfo;
use crate::shell::entry::Entry;
use crate::shell::refresh::{Cause, Invalidation};
use crate::shell::reveal::Reveals;
use crate::shell::workspace::{NotificationEffects, Workspace};
use crate::ui::preferences::Preferences;
use crate::ui::rich::actions::OpenReference;
use aqua::AppCtx;
use aqua::images::ImageAssets;
use aqua::prelude::AquaWindowId;
use artisan_api::ThreadId;

pub(crate) const INTERFACE_LANGUAGE: &str = "en";
pub(crate) const WINDOW_NAME: &str = "Artisan Editor";

pub struct Shell {
    pub(crate) titlebar: crate::shell::titlebar::Titlebar,
    pub(crate) failures: crate::shell::action_failure::ActionFailureDialog,
    reveals: Reveals,
    pub core: Core,
    pub entry: Entry,
    pub preferences: Preferences,
    pub(crate) audio_assets: crate::ui::media::audio::AudioAssets,
    pub(crate) models: crate::ui::media::model::load::ModelAssets,
    pub(crate) meshes_supported: std::rc::Rc<std::cell::Cell<Option<bool>>>,
    pub(crate) grooving: bool,
    pub(crate) meshes_changed: std::cell::Cell<bool>,
    pub dialogs: crate::ui::dialogs::DialogRoutes,
    pub(crate) live: crate::shell::live_throttle::LiveThrottle,
    pub(crate) build: BuildInfo,
    images: ImageAssets,
    pub(crate) window_active: bool,
    pub(crate) insets: aqua_protocol::ViewInsets,
    pub(crate) posture: aqua_protocol::Posture,
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shell").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct ShellUpdates {
    pub(crate) notifications: Vec<NotificationEffects>,
    pub(crate) preferences_changed: bool,
    pub(crate) theme_transition: Option<bool>,
    pub(crate) settings_platform_effects: Vec<crate::shell::workspace::SettingsPlatformEffect>,
    pub(crate) causes: Invalidation,
}

fn running_build() -> BuildInfo {
    #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
    static LICENCES: &[artisan_payload::licences::Licence] =
        artisan_payload::licences!("licences.rs");
    BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: env!("EDITOR_COMMIT").to_owned(),
        profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .to_owned(),
        target: env!("EDITOR_TARGET").to_owned(),
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        executable: None,
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        executable: match std::env::current_exe() {
            Ok(executable) => Some(executable),
            Err(error) => {
                tracing::warn!("find the running Editor's executable for About: {error}");
                None
            }
        },
        #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
        licences: LICENCES,
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        licences: crate::setup::LICENCES,
    }
}

fn window_size(window: &aqua::prelude::ObservedWindowState) -> crate::shell::layout::Size {
    crate::shell::layout::Size {
        width: crate::measure::narrow(window.inner_size.width),
        height: crate::measure::narrow(window.inner_size.height),
    }
}

impl Shell {
    pub(crate) fn page(
        &self,
        window: &aqua::prelude::ObservedWindowState,
    ) -> aqua::prelude::ObservedWindowState {
        let insets = self.page_insets(window);
        let mut page = window.clone();
        page.inner_size.width =
            (page.inner_size.width - f64::from(insets.left) - f64::from(insets.right)).max(0.0);
        page.inner_size.height =
            (page.inner_size.height - f64::from(insets.top) - f64::from(insets.bottom)).max(0.0);
        page
    }

    #[expect(
        clippy::disallowed_types,
        reason = "the safe area comes from the platform, not from a spacing token"
    )]
    pub(crate) fn page_insets(
        &self,
        window: &aqua::prelude::ObservedWindowState,
    ) -> aqua_core::Insets {
        let safe = crate::shell::application::page_insets(self.insets);
        match self.duo() {
            Some(duo) if self.entry.workspace().is_none() => {
                crate::shell::duo::entry_insets(safe, window_size(window), duo)
            }
            duo => crate::shell::duo::workspace_insets(safe, duo),
        }
    }

    pub(crate) fn overlay_insets(
        &self,
        window: &aqua::prelude::ObservedWindowState,
    ) -> crate::shell::duo::OverlayInsets {
        let safe = crate::shell::application::page_insets(self.insets);
        if matches!(self.core.screen(), Screen::Settings(_)) {
            return crate::shell::duo::OverlayInsets::whole(safe);
        }
        crate::shell::duo::overlay_insets(safe, window_size(window), self.duo())
    }

    pub(crate) fn duo(&self) -> Option<crate::shell::duo::Duo> {
        crate::shell::duo::Duo::of(self.posture, self.insets)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(files: EditorFiles, images: ImageAssets) -> (Self, ShellUpdates) {
        Self::opening(files, crate::core::StartupPrefetch::empty(), images, None)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn opening(
        files: EditorFiles,
        prefetch: crate::core::StartupPrefetch,
        images: ImageAssets,
        link: Option<Screen>,
    ) -> (Self, ShellUpdates) {
        aqua::native::startup_mark("core_init_begin");
        let (mut core, failures) = Core::init_with_prefetch(files, prefetch);
        aqua::native::startup_mark("core_init_done");
        if let Some(screen) = link {
            core.navigate(screen);
        }
        Self::built(core, images, &failures)
    }

    fn built(
        core: Core,
        images: ImageAssets,
        failures: &[crate::core::OpenCoreError],
    ) -> (Self, ShellUpdates) {
        let failure = (!failures.is_empty()).then(|| {
            let causes: Vec<String> = failures
                .iter()
                .map(|failure| ::diagnostics::chain(failure))
                .collect();
            crate::core::Problem::detailed(
                "Couldn't read this device's Artisan files. They are kept as they are until they can be read.",
                causes.join("; "),
            )
        });
        Self::from_core(core, images, failure, running_build())
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn browser(
        core: Core,
        images: ImageAssets,
        failures: &[crate::core::OpenCoreError],
    ) -> (Self, ShellUpdates) {
        Self::built(core, images, failures)
    }

    #[cfg(feature = "qualification")]
    pub(crate) fn for_qualification(core: Core, images: ImageAssets) -> (Self, ShellUpdates) {
        Self::from_core(core, images, None, crate::qualification::build())
    }

    fn from_core(
        mut core: Core,
        images: ImageAssets,
        failure: Option<crate::core::Problem>,
        build: BuildInfo,
    ) -> (Self, ShellUpdates) {
        core.set_image_assets(images.clone());
        let mut entry = Entry::new(
            failure,
            crate::shell::selection::SelectionAllocator::default(),
        );
        let notifications = entry.sync(&core).into_iter().collect();
        entry.land(&mut core);
        let preferences =
            Preferences::from_core(&core, editor_ui::preferences::SystemAccess::default());
        (
            Self {
                titlebar: crate::shell::titlebar::Titlebar::default(),
                failures: crate::shell::action_failure::ActionFailureDialog::default(),
                reveals: Reveals::default(),
                core,
                entry,
                preferences,
                audio_assets: crate::ui::media::audio::AudioAssets::new(),
                models: crate::ui::media::model::load::ModelAssets::new(),
                meshes_supported: std::rc::Rc::default(),
                grooving: false,
                meshes_changed: std::cell::Cell::new(false),
                dialogs: crate::ui::dialogs::DialogRoutes::default(),
                live: crate::shell::live_throttle::LiveThrottle::default(),
                build,
                images,
                window_active: false,
                insets: aqua_protocol::ViewInsets::NONE,
                posture: aqua_protocol::Posture::PLAIN,
            },
            ShellUpdates {
                notifications,
                preferences_changed: true,
                theme_transition: None,
                settings_platform_effects: Vec::new(),
                causes: Invalidation::default(),
            },
        )
    }

    pub fn images(&self) -> &ImageAssets {
        &self.images
    }

    pub(crate) fn bind(&self, ctx: &AppCtx<'_>, window: AquaWindowId) {
        ctx.bind_mailbox(window, self.core.wake_mailbox());
        if let Some(mailbox) = self.reveals.wake_mailbox() {
            ctx.bind_mailbox(window, mailbox);
        }
        self.audio_assets.bind(ctx, window);
        self.models.bind(ctx, window);
        self.entry.bind(ctx, window);
        if let Some(palette) = self
            .entry
            .workspace()
            .and_then(|workspace| workspace.palette.as_ref())
            && let Some(mailbox) = palette.wake_mailbox()
        {
            ctx.bind_mailbox(window, mailbox);
        }
        if let Some(workspace) = self.entry.workspace() {
            ctx.bind_mailbox(window, workspace.draft_wake_mailbox());
            workspace.inspector.bind(ctx, window);
            if let Some(mailbox) = workspace.conversation.wake_mailbox() {
                ctx.bind_mailbox(window, mailbox);
            }
            workspace.markdown.borrow().bind_media(ctx, window);
            workspace.images.bind(ctx, window);
            for (_, _, content) in workspace.conversation.sources.iter() {
                ctx.bind_mailbox(window, content.action_wake());
                ctx.bind_mailbox(window, content.window().wake_mailbox());
            }
            workspace.bind_question_source(ctx, window);
            if let Some(source) = &workspace.conversation.question_pages.source_view {
                ctx.bind_mailbox(window, source.action_wake());
                ctx.bind_mailbox(window, source.window().wake_mailbox());
            }
            if let Some(mailbox) = workspace.conversation.question_pages.question_wake() {
                ctx.bind_mailbox(window, mailbox);
            }
            if let Some(browser) = workspace.conversation.question_pages.options_browser() {
                ctx.bind_mailbox(window, browser.borrow().window().wake_mailbox());
            }
            if let Some(mailbox) = workspace.usage.wake_mailbox() {
                ctx.bind_mailbox(window, mailbox);
            }
            ctx.bind_mailbox(window, workspace.marketplace.wake_mailbox());
            ctx.bind_mailbox(window, workspace.settings.wake_mailbox());
            ctx.bind_mailbox(window, workspace.home.wake_mailbox());
            if let Some(mailbox) = workspace.sidebar.wake_mailbox() {
                ctx.bind_mailbox(window, mailbox);
            }
            if let Some(owner) = &workspace.composer {
                if let Some(mailbox) = owner.answer_wake_mailbox() {
                    ctx.bind_mailbox(window, mailbox);
                }
                #[cfg(target_arch = "wasm32")]
                if let Some(mailbox) = owner.picked_files_wake_mailbox() {
                    ctx.bind_mailbox(window, mailbox);
                }
                let composer = owner.controller.borrow();
                if let Some(mailbox) = composer.uploads.wake_mailbox() {
                    ctx.bind_mailbox(window, mailbox);
                }
                if let Some(mailbox) = composer.turn_wake_mailbox() {
                    ctx.bind_mailbox(window, mailbox);
                }
                if let Some(session) = &composer.session {
                    ctx.bind_mailbox(window, session.wake_mailbox());
                }
                if let Some(attachments) = &composer.attachments
                    && let Some(mailbox) = attachments.wake_mailbox()
                {
                    ctx.bind_mailbox(window, mailbox);
                }
            }
        }
    }

    pub(crate) fn zoom(&mut self, step: editor_ui::preferences::ZoomStep) -> bool {
        let next = self.preferences.zoom.stepped(step);
        if next == self.preferences.zoom {
            return false;
        }
        match self
            .core
            .set_setting(artisan_api::ZOOM_KEY, next.percent().into())
        {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(
                    error = %::diagnostics::chain(&error),
                    percent = next.percent(),
                    "could not save the scaling"
                );
                false
            }
        }
    }

    pub(crate) fn apply_preferences(
        &self,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Result<(), editor_ui::preferences::ApplyWindowError> {
        self.preferences.apply_window(ctx, window)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one drain over core, entry and live events sharing the frame's time"
    )]
    pub(crate) fn drain(&mut self, window_active: bool, ui: &mut aqua::UiApp) -> ShellUpdates {
        const DRAIN_BUDGET: std::time::Duration = std::time::Duration::from_millis(4);
        let mut notifications = Vec::new();
        let mut causes = Invalidation::default();
        causes.note(
            Cause::MediaAssets,
            self.audio_assets.drain() | self.models.drain() | self.meshes_changed.replace(false),
        );
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
        if window_active && !self.window_active {
            self.core.reconnect_now();
        }
        self.window_active = window_active;
        let mut preferences_changed = false;
        let (mut entry_effects, entry_changed) = self.entry.dispatch(&mut self.core);
        causes.note(Cause::EntryActions, entry_changed);
        let (theme_transition, mut settings_platform_effects) =
            if let Some(workspace) = self.entry.workspace_mut() {
                causes.extend(workspace.dispatch_actions(&mut self.core));
                (
                    workspace.take_theme_transition(),
                    workspace.take_settings_platform_effects(),
                )
            } else {
                (None, Vec::new())
            };
        entry_effects.append(&mut settings_platform_effects);
        let mut settings_platform_effects = entry_effects;
        let open = entry_watched_thread(&self.entry);
        let shown = {
            let workspace = self.entry.workspace();
            let managing = workspace.is_some_and(|workspace| {
                workspace.settings.shows(&self.core, SettingsPage::Threads)
            });
            Shown {
                open: open.as_ref(),
                threads: if managing {
                    ThreadsShown::Managed
                } else {
                    ThreadsShown::on(self.core.screen())
                },
                assistant: self.core.daemon_enabled(),
                mentions: workspace
                    .is_some_and(|workspace| workspace.conversation.mentions_threads()),
            }
        };
        let entry = &mut self.entry;
        let live = &mut self.live;
        let clock = self.core.clock().clone();
        let now = clock.now();
        let mut live_events = super::live_batch::LiveBatch::default();
        let mut apply_event = |core: &mut Core, event: CoreEvent| {
            match event_cause(&event, &shown) {
                Some(cause @ (Cause::LiveText | Cause::ThreadItems)) => {
                    causes.note(cause, live.arrive(now));
                    causes.note(
                        Cause::AssistantItems,
                        shown.assistant && cause == Cause::ThreadItems,
                    );
                }
                Some(cause) => causes.note(cause, true),
                None => {}
            }
            preferences_changed |= matches!(event, CoreEvent::SettingsChanged);
            if let CoreEvent::OpenUrl(url) = &event {
                settings_platform_effects.push(
                    crate::shell::workspace::SettingsPlatformEffect::OpenUrl(url.clone()),
                );
            }
            if let Some(effects) = entry.handle_event(core, &event, window_active, ui) {
                notifications.push(effects);
            }
            if let Some(workspace) = entry.workspace_mut() {
                workspace.handle_domain_event(core, &event, window_active, ui);
            }
        };
        loop {
            let mut received = false;
            let pending = self.core.drain_step(|core, event| {
                received = true;
                if let Some(event) = live_events.push(event) {
                    apply_event(core, event);
                }
            });
            if !received && !pending {
                break;
            }
            if clock.now().saturating_duration_since(now) >= DRAIN_BUDGET {
                self.core.wake();
                break;
            }
        }
        for event in live_events.take() {
            apply_event(&mut self.core, event);
        }
        causes.note(Cause::LiveText, self.live.due(now));
        let unrevealed = self.reveals.drain();
        causes.note(Cause::ActionFailures, !unrevealed.is_empty());
        for error in unrevealed {
            self.failures.file(error.path(), &error);
        }
        let switched = self.entry.workspace().is_some() && self.core.reconcile_daemon();
        causes.note(Cause::Daemon, switched);
        notifications.extend(self.entry.finish_events(&mut self.core, ui));
        causes.note(Cause::EntryState, self.entry.drain(&mut self.core));
        if preferences_changed {
            self.preferences = Preferences {
                form: self.preferences.form,
                ..Preferences::from_core(&self.core, self.preferences.system)
            };
        }
        if let Some(workspace) = self.entry.workspace_mut() {
            causes.note(
                Cause::ComposerState,
                workspace.refresh_composer_mentions(&mut self.core, &self.preferences.theme()),
            );
            causes.extend(workspace.drain_domains(&mut self.core, &self.images));
            causes.note(
                Cause::MarkdownMedia,
                workspace.markdown.borrow().drain_media(),
            );
            causes.note(Cause::PaletteState, workspace.drain_palette(&self.core));
        }
        ShellUpdates {
            notifications,
            preferences_changed,
            theme_transition: theme_transition.or_else(|| {
                (self.entry.setup.take_reveal() || (switched && self.core.daemon_enabled()))
                    .then(|| self.preferences.theme.is_dark())
            }),
            settings_platform_effects,
            causes,
        }
    }

    pub(crate) fn open_palette(&mut self, ctx: &AppCtx<'_>, window: AquaWindowId) {
        if let Some(workspace) = self.entry.workspace_mut() {
            workspace.open_palette(&self.core);
        }
        self.bind(ctx, window);
    }

    pub(crate) fn open_reference(&mut self, reference: &OpenReference) {
        if let Err(error) = self.reveals.open(&self.core, reference) {
            self.failures.file(error.path(), &error);
        }
    }

    pub(crate) fn dismiss_palette(&mut self) {
        if let Some(workspace) = self.entry.workspace_mut() {
            workspace.dismiss_palette();
        }
    }

    pub(crate) fn new_thread(&mut self) {
        Workspace::new_thread(&mut self.core);
    }
    pub(crate) fn go_back(&mut self) {
        self.core.go_back();
    }
    pub(crate) fn open_settings(&mut self) {
        Workspace::open_settings(&mut self.core);
    }
    pub fn navigate(&mut self, screen: Screen) {
        self.core.navigate(screen);
    }
}

pub struct ShellResources {
    pub ui: aqua::UiApp,
    pub images: ImageAssets,
}

impl std::fmt::Debug for ShellResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellResources").finish_non_exhaustive()
    }
}

impl ShellResources {
    pub fn new(scale: f32) -> Option<Self> {
        Self::with_text(
            aqua_text::SharedFonts::new(),
            aqua_text::SharedRuns::new(),
            scale,
        )
    }

    pub fn for_runtime(runtime: &aqua::Aqua, scale: f32) -> Option<Self> {
        Self::with_text(runtime.fonts().clone(), runtime.runs().clone(), scale)
    }

    fn with_text(
        fonts: aqua_text::SharedFonts,
        runs: aqua_text::SharedRuns,
        scale: f32,
    ) -> Option<Self> {
        crate::ui::fonts::register_bundled_fonts(&fonts);
        let mut ui = aqua::UiApp::new(fonts, runs);
        ui.tree_mut().set_encoded_paint(true);
        if !ui.tree_mut().set_layout_pixel_scale(Some(scale)) {
            return None;
        }
        let images = ImageAssets::adaptive(preview_targets());
        Some(Self { ui, images })
    }

    pub(crate) fn with_color_profile(self, profile: aqua_core::ColorProfile) -> Self {
        Self {
            ui: aqua::UiApp::from_runtime(self.ui.into_runtime().with_color_profile(profile)),
            images: self.images,
        }
    }

    pub(crate) fn into_managed(self) -> aqua::images::ManagedUiApp {
        aqua::images::ManagedUiApp::new(self.ui, self.images)
    }
}

fn preview_targets() -> aqua::images::ImageAssetBudget {
    let defaults = aqua::images::ImageAssetBudget::default();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut system = sysinfo::System::new();
        system.refresh_memory_specifics(sysinfo::MemoryRefreshKind::new().with_ram());
        let available = system.available_memory();
        if available > 0 {
            let decoded_bytes =
                (available / 32).clamp(defaults.decoded_bytes / 4, defaults.decoded_bytes * 2);
            return aqua::images::ImageAssetBudget {
                decoded_bytes,
                pending_bytes: usize::try_from(decoded_bytes / 2)
                    .expect("invariant: bounded preview queue fits usize"),
                gpu_bytes: decoded_bytes,
                ..defaults
            };
        }
    }
    defaults
}

pub(crate) fn set_window_scale(ui: &mut aqua::UiApp, scale: f32) -> bool {
    ui.tree_mut().set_layout_pixel_scale(Some(scale))
}

fn entry_watched_thread(entry: &Entry) -> Option<(HostId, ThreadId)> {
    entry
        .workspace()
        .and_then(|workspace| workspace.conversation.open.clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadsShown {
    Transcript,
    Listed,
    Managed,
    Covered,
}

impl ThreadsShown {
    #[must_use]
    pub fn on(screen: &Screen) -> Self {
        match screen {
            Screen::Thread { .. } => Self::Transcript,
            Screen::Settings(
                SettingsPage::Threads
                | SettingsPage::Daemon
                | SettingsPage::Section(SettingsSection::Archive),
            ) => Self::Managed,
            Screen::Home
            | Screen::NewThread { .. }
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => Self::Listed,
            Screen::Settings(_) => Self::Covered,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    pub open: Option<&'a (HostId, ThreadId)>,
    pub threads: ThreadsShown,
    pub assistant: bool,
    pub mentions: bool,
}

impl Shown<'_> {
    fn reads(&self, host: &HostId, thread: &ThreadId) -> bool {
        self.threads == ThreadsShown::Transcript
            && self
                .open
                .is_some_and(|(open_host, open_thread)| open_host == host && open_thread == thread)
    }

    fn thread_cause(
        &self,
        host: &HostId,
        thread: &ThreadId,
        change: ThreadChange,
    ) -> Option<Cause> {
        match self.threads {
            ThreadsShown::Covered => None,
            ThreadsShown::Managed => Some(Cause::ManagedThread(change)),
            ThreadsShown::Transcript | ThreadsShown::Listed => Some(if self.reads(host, thread) {
                Cause::OpenThread(change)
            } else if self.assistant {
                Cause::AssistantThread(change)
            } else if self.mentions
                && matches!(change, ThreadChange::Title | ThreadChange::Presence)
            {
                Cause::MentionedThread(change)
            } else {
                Cause::ListedThread(change)
            }),
        }
        .filter(|cause| !cause.sections().is_empty())
    }
}

#[must_use]
pub fn event_cause(event: &CoreEvent, shown: &Shown<'_>) -> Option<Cause> {
    match event {
        CoreEvent::ScreenChanged => Some(Cause::Screen),
        CoreEvent::HostsChanged => Some(Cause::Hosts),
        CoreEvent::SettingsChanged | CoreEvent::AccessChanged => Some(Cause::EditorSettings),
        CoreEvent::Account(_) => Some(Cause::Account),
        CoreEvent::McpSignInChanged => Some(Cause::McpSignIn),
        CoreEvent::OpenUrl(_) => None,
        CoreEvent::Host { host, event } => match event {
            HostEvent::Reset => Some(Cause::HostReset),
            HostEvent::Changed(change) => Some(Cause::Host(*change)),
            HostEvent::ThreadChanged { thread_id, change } => {
                shown.thread_cause(host, thread_id, *change)
            }
            HostEvent::ThreadSummaryChanged { thread_id, change } => shown
                .reads(host, thread_id)
                .then_some(Cause::ThreadSummary(*change)),
            HostEvent::Live { thread_id, .. } => {
                shown.reads(host, thread_id).then_some(Cause::LiveText)
            }
            HostEvent::Item(item) => shown.reads(host, &item.thread_id).then(|| {
                if is_streaming_prose(item) {
                    Cause::LiveText
                } else {
                    Cause::ThreadItems
                }
            }),
            HostEvent::ImagesChanged => Some(Cause::HostImages),
            HostEvent::EngineInstall { .. } => Some(Cause::EngineInstall),
            HostEvent::WslDistro { .. } => Some(Cause::WslDistro),
            HostEvent::EditorCall { .. } => None,
        },
    }
}

fn is_streaming_prose(item: &artisan_api::Item) -> bool {
    item.status == artisan_api::Status::Running
        && matches!(item.kind, artisan_api::ItemKind::AssistantMessage { .. })
}
