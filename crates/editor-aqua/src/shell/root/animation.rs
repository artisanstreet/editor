use super::{RootViews, reveal};
use crate::core::Screen;
use crate::shell::host::Shell;
use crate::shell::refresh::Cause;
use aqua::prelude::AquaWindowId;
use aqua::{AppCtx, UiApp};

const IMPRINT_POLL: std::time::Duration = std::time::Duration::from_millis(16);

impl RootViews {
    pub(super) fn sync_imprint(
        &mut self,
        shell: &Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        let wanted = match shell.preferences.artwork {
            editor_core::DisplayedArtwork::None => Some(None),
            editor_core::DisplayedArtwork::Shown(artwork) => ui
                .find_debug_selector(crate::frame::seam::SHEET)
                .and_then(|node| ui.tree().rect(node))
                .and_then(|sheet| {
                    crate::frame::imprint::engraving::Canvas::of_sheet(sheet, self.imprint_scale)
                })
                .map(|canvas| {
                    Some(crate::frame::imprint::Wanted {
                        artwork,
                        canvas,
                        mode: shell.preferences.theme,
                    })
                }),
        };
        let Some(wanted) = wanted else {
            return;
        };
        match self.imprint.want(wanted) {
            Ok(changed) => self.imprint_dirty |= changed,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not engrave the displayed artwork");
            }
        }
        self.schedule_imprint(ctx, window);
    }

    fn poll_imprint(&mut self, shell: &Shell, ctx: &mut AppCtx<'_>, window: AquaWindowId) -> bool {
        match self.imprint.poll(shell.images()) {
            Ok(changed) => self.imprint_dirty |= changed,
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not show the displayed artwork");
            }
        }
        self.schedule_imprint(ctx, window);
        std::mem::take(&mut self.imprint_dirty)
    }

    fn schedule_imprint(&self, ctx: &mut AppCtx<'_>, window: AquaWindowId) {
        if self.imprint_dirty {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        if self.imprint.rendering() {
            ctx.request_animation_deadline(window, ctx.now() + IMPRINT_POLL);
        }
    }

    pub(super) fn tick_work_clock(
        &mut self,
        shell: &Shell,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        now: web_time::Instant,
    ) -> bool {
        let working = match shell.core.screen() {
            Screen::Thread { host, thread } => shell.core.host(host).is_some_and(|host| {
                host.status == crate::core::ConnectionStatus::Live && host.is_working(thread)
            }),
            Screen::Home
            | Screen::NewThread { .. }
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => false,
        };
        if !working {
            self.work_clock = None;
            return false;
        }
        let due = self.work_clock.is_none_or(|at| now >= at);
        let next = if let (false, Some(at)) = (due, self.work_clock) {
            at
        } else {
            let into_second = shell
                .core
                .clock()
                .timestamp()
                .rem_euclid(1_000)
                .unsigned_abs();
            now + std::time::Duration::from_millis(1_000 - into_second)
        };
        self.work_clock = Some(next);
        ctx.request_animation_deadline(window, ctx.now() + next.saturating_duration_since(now));
        due
    }

    pub(super) fn tick_cache_expiry(
        &mut self,
        shell: &Shell,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        let top_level = shell
            .entry
            .workspace()
            .is_none_or(|workspace| workspace.conversation.agent.is_none());
        let Screen::Thread { host, thread } = shell.core.screen() else {
            self.cache_expiry = None;
            return false;
        };
        if !top_level {
            self.cache_expiry = None;
            return false;
        }
        let run = shell.core.host(host).and_then(|host| host.runs.get(thread));
        match crate::shell::cache_banner::sync_watch(
            &mut self.cache_expiry,
            host,
            thread,
            run,
            shell.core.clock().timestamp(),
        ) {
            crate::shell::cache_banner::ExpiryCheck::Idle => false,
            crate::shell::cache_banner::ExpiryCheck::Schedule(wait) => {
                ctx.request_animation_deadline(window, ctx.now() + wait);
                false
            }
            crate::shell::cache_banner::ExpiryCheck::Expired => true,
        }
    }

    pub(super) fn reduced(ui: &UiApp) -> bool {
        ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce
    }

    fn animate_overlays(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        now: web_time::Instant,
    ) {
        let preview_changed = self.animate_image_preview(shell, ui, ctx, window, now);
        self.noted.note(Cause::ImagePreview, preview_changed);
        if self.navigation_views.composer_glide.sync(ui, now) {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        if Self::sync_transcript_reveal(shell, ui) {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        let (moving, gone) = self.navigation_views.latest.sync(ui, now);
        if moving {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        if gone {
            self.noted.note(Cause::ConversationInvalidated, true);
        }
        if self.sync_navigation(ui, ctx, window, now) {
            crate::core::diagnostics::rebuild_stats::record_event("inv_nav_wake");
            let rebuild = self.refresh_navigation(shell, ui, ctx, window);
            self.noted.note(Cause::Navigation, rebuild);
        }
        if let Some(menu) = &mut self.menus.color_menu {
            match menu.advance(ui, ctx.now().as_secs_f64()) {
                Ok(true) => ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not advance color copy menu");
                }
            }
        }
        match self
            .sidebar_views
            .sidebar_overlays
            .advance(ui, ctx.now().as_secs_f64())
        {
            Ok(true) => ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not advance sidebar overlays");
            }
        }
        self.sync_edges(shell, ui, ctx, window);
    }

    fn play_intro(
        shell: &mut Shell,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        reduced: bool,
    ) -> bool {
        use crate::shell::entry::setup::Wake;
        let (changed, wake) = shell.entry.setup.play_intro(ctx.now(), reduced);
        match wake {
            Some(Wake::NextFrame) => {
                ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
            }
            Some(Wake::After(wait)) => ctx.request_animation_deadline(window, ctx.now() + wait),
            None => {}
        }
        changed
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn turn_downloads(
        shell: &mut Shell,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        now: web_time::Instant,
        reduced: bool,
    ) -> bool {
        let onboarding = shell.entry.controller.turn_downloads(now, reduced);
        let settings = shell
            .entry
            .workspace_mut()
            .map(|workspace| workspace.settings.turn_downloads(now, reduced));
        let mut changed = false;
        for turning in std::iter::once(onboarding).chain(settings) {
            if turning.running {
                ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
            }
            changed |= turning.changed;
        }
        changed
    }

    #[cfg(target_arch = "wasm32")]
    const fn turn_downloads(
        _shell: &mut Shell,
        _ctx: &mut AppCtx<'_>,
        _window: AquaWindowId,
        _now: web_time::Instant,
        _reduced: bool,
    ) -> bool {
        false
    }

    fn tick_reveal(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> reveal::Progress {
        let revealing = self.advance_reveal(shell, ui);
        if revealing != reveal::Progress::Idle {
            ctx.request_animation_deadline(window, ctx.now() + reveal::POLL);
        }
        if revealing == reveal::Progress::Acted {
            self.transcript.conversation_invalidated.set(true);
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
        revealing
    }

    pub(super) fn step_animation(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        self.sync_context(shell, ui, ctx, window);
        let reduced = Self::reduced(ui);
        let now = shell.core.clock().now();
        self.animate_overlays(shell, ui, ctx, window, now);
        let connecting = self.lost.animating(reduced);
        if let Some(key) = self.thread_loading.animated_key(
            now,
            reduced || matches!(shell.core.screen(), Screen::Settings(_)),
        ) {
            crate::shell::wheel::repaint(ui, key);
        }
        let disclosing = self.transcript.rows.is_some()
            && shell
                .entry
                .workspace()
                .is_some_and(|workspace| workspace.conversation.disclosures.active());
        let row_motion = self
            .transcript
            .rows
            .as_ref()
            .is_some_and(|rows| rows.motion_active(ui));
        let text_motion = self
            .transcript
            .mounted_reveals
            .borrow()
            .animating(ui.tree());
        let sliding = self.restart.tick(now, reduced);
        if disclosing || row_motion || text_motion || sliding {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        let signing_in = shell.entry.setup.signing_in();
        let signing =
            (signing_in && shell.entry.sign_in.tick(now)) | std::mem::take(&mut self.sign_in_dirty);
        let imprinted = self.poll_imprint(shell, ctx, window);
        if signing_in && shell.entry.sign_in.animating() {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        let introducing = Self::play_intro(shell, ctx, window, reduced);
        let turning = Self::turn_downloads(shell, ctx, window, now, reduced);
        let sidebar_resizing = self.sidebar_views.sidebar.resizing();
        let revealing = self.tick_reveal(shell, ui, ctx, window);
        let sidebar_events = self.sidebar_views.sidebar.take_events(now, reduced);
        let clock = self.tick_work_clock(shell, ctx, window, now);
        let cache_expired = self.tick_cache_expiry(shell, ctx, window);
        let sidebar_moved = self.sidebar_views.sidebar.tick(now, reduced);
        if self.sidebar_views.search_motion.borrow().moving()
            && self.refresh_search_indicator(shell, ui)
        {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        let sidebar = match (sidebar_resizing, self.sidebar_views.sidebar.resizing()) {
            (true, false) => Cause::SidebarSettled,
            (true | false, true) => Cause::SidebarResize,
            (false, false) => Cause::SidebarAnimation,
        };
        let causes = [
            (Cause::ConnectionAnimation, connecting),
            (Cause::Disclosure, disclosing),
            (Cause::LayoutMotion, row_motion),
            (Cause::Reveals, text_motion),
            (Cause::RevealActed, revealing == reveal::Progress::Acted),
            (Cause::SidebarEvents, sidebar_events),
            (Cause::WorkClock, clock),
            (Cause::CacheExpiry, cache_expired || sliding),
            (sidebar, sidebar_moved),
            (Cause::Signing, signing),
            (Cause::Introduction, introducing),
            (Cause::SpeechDownload, turning),
            (Cause::Artwork, imprinted),
        ];
        let mut changed = false;
        for (cause, fired) in causes {
            if fired {
                crate::core::diagnostics::rebuild_stats::record_event(cause.label());
            }
            changed |= self.noted.note(cause, fired);
        }
        self.apply_account_effects(shell, ctx, window, reduced);
        if self.sidebar_views.sidebar.menu().open() && sidebar_moved {
            self.sync_account_menu(shell, ui, ctx, window);
        }

        match self
            .sidebar_views
            .account_popup
            .advance(ui, ctx.now().as_secs_f64())
        {
            Ok(true) => ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not animate the account menu");
            }
        }
        self.schedule_sidebar(ctx, window, now);
        changed
    }
}
