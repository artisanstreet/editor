use self::open_thread::PendingStall;
use crate::core::Screen;
use crate::shell::refresh::{Cause, Invalidation, Outcome, Section};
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
mod desktop;
mod dispatch;
mod frame;
mod image_preview;
mod input;
mod menus;
mod navigation;
mod open_thread;
mod owners;
mod page;
mod palette;
#[cfg(feature = "qualification")]
mod qualification;
mod rail_refresh;
mod read_watch;
pub mod reveal;
mod sections;
pub(super) use sections::HEADER;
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
    OutlineImage(
        crate::conversation::presentation::PresentationScope,
        artisan_api::BlobHash,
        artisan_api::Edge,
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

pub(crate) type HeaderTool = Box<dyn Fn(&crate::ui::theme::ArtisanTheme) -> Element>;

#[derive(Default)]
pub struct RootViews {
    pub(crate) header_tool: Option<HeaderTool>,
    computers: computers::Grid,
    desktop: desktop::Desktop,
    noted: Invalidation,
    workspace_key: Option<u64>,
    rows_invalidated: Rc<Cell<bool>>,
    retained_rows: Option<u64>,
    ui_now: aqua::Instant,
    work_clock: Option<web_time::Instant>,
    restart: crate::shell::restart_banner::Stack,
    sidebar_notices: crate::shell::sidebar_notices::SidebarNotices,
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
    resize_key: Option<ResizeKey>,
    dialogs: owners::DialogHosts,
    transcript: owners::TranscriptViews,
    media_views: owners::MediaViews,
    sidebar_views: owners::SidebarViews,
    scroll: owners::ScrollState,
    menus: owners::Menus,
    browser_lookup: owners::BrowserResolver,
    navigation_views: owners::NavigationViews,
    panel_slot: page::PanelSlot,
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
    #[cfg(all(windows, feature = "capture"))]
    pub(crate) fn note_staged(&mut self, change: crate::core::HostChange) {
        self.noted.note(Cause::Host(change), true);
    }
    fn desktop_input_allowed(&self, shell: &Shell) -> bool {
        !matches!(shell.core.screen(), Screen::Settings(_))
            && self.media_views.image_preview.is_none()
            && self.dialogs.palette.is_none()
            && shell.entry.workspace().is_some()
    }
}

impl SectionViews for RootViews {
    fn takes_touches(&self, ui: &UiApp, at: aqua_core::Point) -> bool {
        self.desktop.takes_touches(ui, at)
    }

    fn hardware_key(
        &mut self,
        shell: &Shell,
        ctx: &mut AppCtx<'_>,
        key: aqua_core::HardwareKey,
    ) -> bool {
        self.desktop_input_allowed(shell) && self.desktop.hardware_key(ctx, key)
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
    fn refresh(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
        section: Section,
    ) -> Outcome {
        self.refresh_section(shell, ui, window, section)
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

    fn open_composer_images(&mut self, shell: &mut Shell, ui: &mut UiApp) -> Invalidation {
        let mut causes = Invalidation::default();
        causes.note(Cause::ImagePreview, self.open_composer_image(shell, ui));
        causes
    }

    fn take_events(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        let now = shell.core.clock().now();
        self.take_sidebar_events(now, Self::reduced(ui));
        self.apply_account_effects(shell, ctx, window, Self::reduced(ui));
        let pictured = self.sidebar_views.avatar.drain(shell.images(), now);
        self.noted.note(Cause::Avatar, pictured);
        self.schedule_sidebar(ctx, window, now);
        let listed = self.computers.dispatch(&mut shell.core);
        self.noted.note(Cause::PageActions, listed);
        let desktop = self.desktop.take_events(shell, ctx, window);
        self.noted.note(Cause::Desktop, desktop);
        std::mem::take(&mut self.noted)
    }

    fn animate(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        let desktop = self.desktop.animate(ui, ctx, window);
        self.noted.note(Cause::Desktop, desktop);
        if self.desktop.shown(shell) {
            return std::mem::take(&mut self.noted);
        }
        self.step_animation(shell, ui, ctx, window);
        self.confirm_landing(shell, ui, ctx, window);
        std::mem::take(&mut self.noted)
    }

    fn record_transcript_scroll(&self, distance: f32) {
        self.transcript.observations.record_scroll_input(distance);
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
        if self.desktop.dismiss(ui, input, now.as_secs_f64()) {
            return Some(true);
        }
        if self.desktop_input_allowed(shell) && self.desktop.captures(ui, input) {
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
        self.desktop.mounted(shell, ui, ctx, window);
        if self.desktop.shown(shell) {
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
        _frame: u64,
    ) -> Invalidation {
        self.complete_frame(shell, ui, ctx, window);
        std::mem::take(&mut self.noted)
    }

    fn input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        input: &InputEvent,
        consumed: bool,
    ) -> Invalidation {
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
            return Cause::SettingsActions.into();
        }
        if self.desktop_input_allowed(shell)
            && let Some(changed) = self.desktop.input(shell, ui, ctx, window, input, consumed)
        {
            self.noted.note(Cause::Desktop, changed);
            return std::mem::take(&mut self.noted);
        }
        self.route_input(shell, ui, ctx, window, input, consumed);
        std::mem::take(&mut self.noted)
    }

    fn wake(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        self.wake_views(shell, ui, ctx, window);
        std::mem::take(&mut self.noted)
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

#[cfg(all(test, feature = "test-support"))]
#[path = "../../tests/shell/root/dialogs.rs"]
mod dialog_tests;
