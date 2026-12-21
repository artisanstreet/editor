use self::open_thread::PendingStall;
use crate::core::Screen;
use crate::shell::refresh::Invalidation;
use crate::shell::{
    application::{BuildError, SectionViews},
    host::Shell,
    layout,
};
use aqua::prelude::{AquaWindowId, InputEvent, ObservedWindowState};
use aqua::{AppCtx, UiApp};
use aqua_ui::element::Element;
use std::{cell::Cell, collections::HashMap, rc::Rc};

mod account;
mod activity;
mod animation;
mod build;
mod computers;
#[cfg(not(target_arch = "wasm32"))]
mod desktop;
mod dispatch;
mod frame;
mod image_preview;
mod input;
mod menus;
mod navigation;
mod open_thread;
mod owners;
mod palette;
#[cfg(feature = "qualification")]
mod qualification;
mod rail_refresh;
mod read_watch;
pub mod reveal;
mod sidebar;
mod sources;
mod thread_content;
mod transcript;
mod wheel_sync;

enum ConversationAction {
    Source(crate::conversation::view::row_sources::RowSourceAction),
    Link(
        crate::conversation::presentation::PresentationScope,
        crate::ui::markdown::visual::LinkAction,
    ),
    Color(
        crate::conversation::presentation::PresentationScope,
        crate::ui::rich::actions::ShowCopyMenu,
    ),
    Copy(
        crate::conversation::presentation::PresentationScope,
        crate::conversation::view::source_actions::CopySource,
    ),
    RetryControls(crate::conversation::presentation::PresentationScope),
    RetryThread(crate::conversation::presentation::PresentationScope),
    RetryLoad(crate::conversation::presentation::PresentationScope),
    Blob(
        crate::conversation::presentation::PresentationScope,
        artisan_api::ItemId,
        u64,
        crate::conversation::view::factory::BlobAction,
    ),
    Media(
        crate::conversation::presentation::PresentationScope,
        crate::conversation::presentation::BodyKey,
        u64,
        crate::ui::media::preview::Effect,
    ),
}

struct ConversationMedia {
    player: editor_audio::Player,
    host: crate::core::HostId,
    instance: crate::core::HostInstance,
    thread: artisan_api::ThreadId,
    fetcher: crate::ui::media::source::MediaFetcher,
    owners: HashMap<artisan_api::ItemId, u64>,
    models: crate::ui::media::model::load::ModelAssets,
    audio: crate::ui::media::audio::AudioAssets,
    index: Option<MediaIndex>,
}

struct MediaIndex {
    items: Option<(u64, u64)>,
    preview: Option<Vec<u64>>,
    providers: thread_content::MediaProviders,
}

impl Drop for ConversationMedia {
    fn drop(&mut self) {
        self.player.pause();
        self.fetcher.close_resources();
        self.models.drain();
        self.audio.drain();
    }
}

struct AppMedia {
    audio_assets: crate::ui::media::audio::AudioAssets,
    model_assets: crate::ui::media::model::load::ModelAssets,
    image_assets: aqua::images::ImageAssets,
    model_capability: Rc<dyn Fn() -> Option<crate::ui::media::model::load::RendererCapability>>,
    scale: f32,
}

type BrowserLookup = std::sync::mpsc::Receiver<crate::shell::browser::Found>;

struct ResolvedBrowser {
    preferred: Option<String>,
    browser: Option<crate::shell::browser::Browser>,
    icon: Option<aqua::images::ImageHandle>,
}

enum PreviewOrigin {
    Conversation(crate::conversation::presentation::PresentationScope),
    Composer,
}

struct ImagePreview {
    origin: PreviewOrigin,
    owner: Option<std::sync::Arc<[u64]>>,
    view: crate::ui::media::preview::Preview,
    sampled_at: web_time::Instant,
    focus_pending: bool,
}

#[derive(Default)]
pub struct RootViews {
    computers: computers::Grid,
    #[cfg(not(target_arch = "wasm32"))]
    desktop: desktop::Desktop,
    noted: Invalidation,
    #[cfg(feature = "qualification")]
    qualification_paint: crate::qualification::observation::PaintCollector,
    workspace_key: Option<u64>,
    rows_invalidated: Rc<Cell<bool>>,
    retained_rows: Option<u64>,
    ui_now: aqua::Instant,
    sign_in_dirty: bool,
    work_clock: Option<web_time::Instant>,
    restart: crate::shell::restart_banner::Stack,
    cache_expiry: Option<crate::shell::cache_banner::ExpiryWatch>,
    cache_dismissals: crate::shell::cache_banner::Dismissals,
    cache_dismiss_requests: crate::shell::cache_banner::DismissRequests,
    context_reading: Option<crate::shell::context_meter::ContextReading>,
    lost: crate::shell::lost::LostScreen,
    departures: crate::shell::departures::Departures,
    thread_loading: crate::shell::connection::WordmarkLoader,
    pending_stall: PendingStall,
    read_watch: Option<read_watch::ReadWatch>,
    composer_measurement: Rc<Cell<Option<f32>>>,
    composer_height: Option<f32>,
    side_panel_toggled: Rc<Cell<bool>>,
    resize_key: Option<ResizeKey>,
    dialogs: owners::DialogHosts,
    transcript: owners::TranscriptViews,
    media_views: owners::MediaViews,
    sidebar_views: owners::SidebarViews,
    scroll: owners::ScrollState,
    menus: owners::Menus,
    browser_lookup: owners::BrowserResolver,
    navigation_views: owners::NavigationViews,
}

impl std::fmt::Debug for RootViews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootViews").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ResizeKey {
    overview: bool,
    size: [u32; 2],
}

impl ResizeKey {
    fn of(screen: &Screen, card_width: f32, window: layout::Size, daemon: bool) -> Self {
        Self {
            overview: overview_shown(screen, card_width, daemon),
            size: [window.width.to_bits(), window.height.to_bits()],
        }
    }
}

fn overview_shown(screen: &Screen, card_width: f32, daemon: bool) -> bool {
    matches!(screen, Screen::Thread { thread, .. } if !daemon || thread.is_daemon())
        && crate::frame::overview::fits(card_width)
}

impl RootViews {
    #[cfg(not(target_arch = "wasm32"))]
    fn desktop_input_allowed(&self, shell: &Shell) -> bool {
        !matches!(shell.core.screen(), Screen::Settings(_))
            && self.media_views.image_preview.is_none()
            && self.dialogs.palette.is_none()
            && shell.entry.workspace().is_some()
    }
}

impl SectionViews for RootViews {
    #[cfg(target_os = "ios")]
    fn desktop_network(&mut self, shell: &Shell, network: editor_core::store::Network) {
        self.desktop.network(&shell.core, network);
    }

    fn control_bar(
        &self,
        shell: &Shell,
        place: crate::frame::control_bar::Place,
    ) -> Option<Element> {
        (!matches!(shell.core.screen(), Screen::Settings(_)))
            .then(|| self.duo_controls(shell, place))
            .flatten()
    }
    fn refresh_transcript(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> bool {
        if !self.transcript_refreshable(shell, ui) {
            crate::core::diagnostics::rebuild_stats::record_event("tf_not_refreshable");
            return false;
        }
        let theme = shell.preferences.theme();
        let swift = shell.preferences.streaming == crate::ui::preferences::StreamingMode::Swift;
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let app_media = Self::app_media(shell, window);
        let Some(workspace) = shell.entry.workspace_mut() else {
            return false;
        };
        let width = self.sidebar_views.sidebar.sheet_width(
            crate::measure::narrow(window.inner_size.width),
            shell.core.clock().now(),
        );
        let element = match self.thread_content(
            workspace,
            &shell.core,
            ui,
            &theme,
            app_media,
            thread_content::ContentPass {
                width,
                reduced_motion: reduced,
                swift,
                now: shell.core.clock().now(),
                transcript_only: true,
            },
        ) {
            Ok(element) => element,
            Err(error) => {
                tracing::warn!(%error, "could not build transcript");
                return false;
            }
        };
        let announcer = crate::conversation::announce::announcer(
            &crate::conversation::announce::current(&workspace.conversation),
        );
        if let Err(error) =
            ui.refresh_subtree(crate::conversation::announce::ANNOUNCER_KEY, announcer)
        {
            tracing::warn!(%error, "could not refresh the reply announcement");
        }
        match ui.refresh_subtree("conversation-transcript", element) {
            Ok(refreshed) => {
                if !refreshed {
                    crate::core::diagnostics::rebuild_stats::record_event("tf_subtree_false");
                }
                refreshed
            }
            Err(error) => {
                tracing::warn!(%error, "could not refresh transcript");
                false
            }
        }
    }

    fn refresh_sidebar_frame(
        &self,
        shell: &Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> bool {
        let Some(workspace) = shell.entry.workspace() else {
            return false;
        };
        if !matches!(self.dialogs.activity, activity::Activity::Closed)
            || matches!(shell.core.screen(), Screen::Settings(_))
        {
            return false;
        }
        let theme = shell.preferences.theme();
        let now = shell.core.clock().now();
        let reduced = Self::reduced(ui);
        let height = crate::shell::wheel::viewport_height(ui, crate::sidebar::view::ROOT_KEY)
            .unwrap_or_else(|| (crate::measure::narrow(window.inner_size.height) - 260.0).max(0.0));
        let tree = workspace
            .sidebar
            .host
            .as_ref()
            .and_then(|host| shell.core.host(host))
            .map(|_| {
                crate::frame::inbox::view(
                    &workspace.sidebar,
                    &workspace.titles,
                    &shell.core,
                    theme,
                    self.sidebar_views.sidebar.inbox(&shell.core, height, now),
                    reduced,
                    &self.tree_emit(workspace),
                )
            });
        let dest = crate::frame::search::Destinations::of(&shell.core);
        let (search, tree, overlay) = self.search_parts(workspace, &theme, tree, dest, now);
        let account = self.account_snapshot(shell);
        let element = crate::frame::view::sidebar_view(
            &theme,
            self.sidebar_model(&theme, search, tree, account.as_ref(), dest, now),
        );

        [
            (crate::frame::view::SIDEBAR, element),
            (crate::frame::search::OVERLAY, overlay),
        ]
        .into_iter()
        .all(|(key, element)| match ui.refresh_subtree(key, element) {
            Ok(refreshed) => refreshed,
            Err(error) => {
                tracing::warn!(%error, key, "could not refresh sidebar frame");
                false
            }
        })
    }

    fn refresh_sidebar(&self, shell: &Shell, ui: &mut UiApp, window: &ObservedWindowState) -> bool {
        let Some(workspace) = shell.entry.workspace() else {
            return false;
        };
        if !matches!(self.dialogs.activity, activity::Activity::Closed)
            || matches!(shell.core.screen(), Screen::Settings(_))
        {
            return false;
        }
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let height = crate::shell::wheel::viewport_height(ui, crate::sidebar::view::ROOT_KEY)
            .unwrap_or_else(|| (crate::measure::narrow(window.inner_size.height) - 260.0).max(0.0));
        let element = crate::frame::inbox::view(
            &workspace.sidebar,
            &workspace.titles,
            &shell.core,
            shell.preferences.theme(),
            self.sidebar_views
                .sidebar
                .inbox(&shell.core, height, shell.core.clock().now()),
            reduced,
            &self.tree_emit(workspace),
        );
        match ui.refresh_subtree(crate::sidebar::view::ROOT_KEY, element) {
            Ok(refreshed) => refreshed,
            Err(error) => {
                tracing::warn!(%error, "could not refresh sidebar");
                false
            }
        }
    }

    fn resize_needs_rebuild(&self, shell: &Shell, window: &ObservedWindowState) -> bool {
        let Some(built) = self.resize_key else {
            return true;
        };
        if shell.entry.workspace().is_none() {
            return true;
        }
        let quiet = matches!(shell.core.screen(), Screen::Thread { .. })
            && self.scroll.transcript_viewport.is_some()
            && self.media_views.image_preview.is_none()
            && self.dialogs.settings.is_none()
            && matches!(self.dialogs.activity, activity::Activity::Closed)
            && self.dialogs.palette.is_none()
            && self.dialogs.palette_dialog.is_none()
            && self.menus.color_menu.is_none()
            && self.sidebar_views.sidebar_drag.is_none();
        let viewport = layout::Size {
            width: crate::measure::narrow(window.inner_size.width),
            height: crate::measure::narrow(window.inner_size.height),
        };
        let card_width = self
            .sidebar_views
            .sidebar
            .sheet_width(viewport.width, shell.core.clock().now());
        let key = ResizeKey::of(
            shell.core.workspace_screen(),
            card_width,
            viewport,
            shell.core.daemon_enabled(),
        );
        !(quiet && key == built)
    }

    fn advance_glides(&mut self, shell: &mut Shell, ui: &mut UiApp, now: aqua::Instant) -> bool {
        self.advance_wheel_glides(shell, ui, now)
    }

    fn glide_active(&self) -> bool {
        self.sidebar_views.sidebar.resizing()
            || self.scroll.wheel.active()
            || self.transcript.observations.has_deferred_scroll()
            || self.scroll.smooth_scroll.active()
    }

    fn open_composer_images(&mut self, shell: &mut Shell, ui: &mut UiApp) -> bool {
        self.open_composer_image(shell, ui)
    }

    fn take_events(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        let changed = self
            .sidebar_views
            .sidebar
            .take_events(shell.core.clock().now(), Self::reduced(ui));
        self.apply_account_effects(shell, ctx, window, Self::reduced(ui));
        let pictured = self
            .sidebar_views
            .avatar
            .drain(shell.images(), shell.core.clock().now());
        self.schedule_sidebar(ctx, window, shell.core.clock().now());
        let changed = changed | pictured | self.computers.dispatch(&mut shell.core);
        #[cfg(not(target_arch = "wasm32"))]
        let changed = changed | self.desktop.take_events(shell, ctx, window);
        changed
    }

    fn take_invalidation(&mut self) -> Invalidation {
        std::mem::take(&mut self.noted)
    }

    fn animate(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.desktop.presenting() {
            return false;
        }
        self.step_animation(shell, ui, ctx, window) | self.confirm_landing(shell, ui, ctx, window)
    }

    fn reader_moved_transcript(&mut self) {
        self.transcript.observations.note_reader_move();
        self.scroll.wheel.cancel_transcript();
        self.scroll.scroll_request = None;
        self.scroll.smooth_scroll.cancel();
    }
    fn pre_input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        input: &InputEvent,
        now: aqua::Instant,
    ) -> Option<bool> {
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(
            input,
            InputEvent::KeyDown(_)
                | InputEvent::KeyUp(_)
                | InputEvent::TextInput { .. }
                | InputEvent::Ime(_)
        ) && shell
            .entry
            .workspace()
            .is_some_and(|workspace| workspace.settings.recording_shortcut())
        {
            return Some(true);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.desktop_input_allowed(shell) && self.desktop.captures(input) {
            return Some(true);
        }
        self.intercept_input(shell, ui, input, now)
    }
    fn touch_selected(&self) {
        self.menus.touch_selection.set(true);
    }
    fn build(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Result<Element, BuildError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(view) = self.desktop.build(shell, window) {
            return Ok(view);
        }
        self.build_root(shell, ui, window)
    }

    fn mounted(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.desktop.presenting() {
            return;
        }
        self.after_mount(shell, ui, ctx, window);
    }

    fn frame_completed(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        frame: u64,
    ) -> bool {
        self.complete_frame(shell, ui, ctx, window, frame)
    }

    fn input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        input: &InputEvent,
        consumed: bool,
    ) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let InputEvent::KeyDown(key) = input
            && let Some(workspace) = shell.entry.workspace_mut()
            && workspace.settings.recording_shortcut()
        {
            if !key.repeat
                && key.key == aqua_core::Key::Named(aqua_core::NamedKey::Escape)
                && key.modifiers.is_empty()
            {
                workspace.settings.record_shortcut(&mut shell.core, None);
            } else if let Some(chord) = desktop::shortcut(input) {
                workspace
                    .settings
                    .record_shortcut(&mut shell.core, Some(chord));
            }
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.desktop_input_allowed(shell)
            && let Some(changed) = self.desktop.input(shell, ctx, input, consumed)
        {
            return changed;
        }
        self.route_input(shell, ui, ctx, window, input, consumed)
    }

    fn wake(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        self.wake_views(shell, ui, ctx, window)
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "../../tests/shell/preview.rs"]
mod tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../../tests/shell/blob_images.rs"]
mod blob_tests;

#[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
#[path = "../../tests/shell/root/audio.rs"]
mod audio_tests;
