use super::RootViews;
use crate::shell::host::Shell;
use crate::shell::refresh::Cause;
use crate::shell::zoom::Gesture;
use aqua::prelude::{AquaWindowId, InputEvent};
use aqua::{AppCtx, UiApp};

fn content_zooms(ui: &UiApp, at: aqua_core::Point) -> bool {
    let tree = ui.tree();
    std::iter::successors(aqua_ui::events::hit_test(tree, at), |node| {
        tree.get(*node).and_then(|record| record.parent)
    })
    .any(|node| {
        matches!(
            tree.get(node)
                .and_then(|record| record.debug_selector.as_deref()),
            Some(
                crate::ui::preferences::ZOOMS_ITS_OWN_CONTENT | crate::ui::preferences::WHEEL_ZOOM
            )
        )
    })
}

fn zoom_key(key: aqua_core::Key, shifted: bool) -> Option<crate::ui::preferences::ZoomStep> {
    use crate::ui::preferences::ZoomStep;
    match (key, shifted) {
        (aqua_core::Key::Char('=' | '+'), _) => Some(ZoomStep::In),
        (aqua_core::Key::Char('-' | '_'), _) => Some(ZoomStep::Out),
        (aqua_core::Key::Char('0'), false) => Some(ZoomStep::Reset),
        _ => None,
    }
}

impl RootViews {
    fn scroll_transcript(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        at: aqua_core::Point,
        delta_y: f32,
        now: aqua::Instant,
    ) {
        use crate::conversation::controller::ScrollAction;
        let Some(clip) = crate::shell::wheel::keyed_node(ui, "conversation-transcript")
            .and_then(|node| ui.tree().visual_rect(node))
            .filter(|clip| clip.contains(at))
        else {
            return;
        };
        let Some(workspace) = shell.entry.workspace_mut() else {
            return;
        };
        let conversation = &mut workspace.conversation;
        if conversation.is_landing() {
            return;
        }
        let toward_end = delta_y > 0.0;
        let edge = self
            .transcript
            .observations
            .current_viewport(conversation)
            .filter(|viewport| {
                if toward_end {
                    viewport.distance_from_end <= 0.5
                } else {
                    viewport.distance_from_start <= 0.5
                }
            });
        if !crate::shell::wheel::targets_transcript(ui, at, delta_y) {
            return;
        }
        self.take_scroll_request(conversation);
        self.settle_hold(conversation, ui, now);
        self.scroll
            .scroll_request
            .take_if(|request| *request != ScrollAction::Hold);
        self.scroll.smooth_scroll.cancel();
        if !toward_end {
            if edge.is_some_and(|viewport| viewport.distance_from_end <= 0.5) {
                crate::conversation::scroll::leave_tail(ui);
            } else {
                crate::conversation::scroll::pause_tail(ui);
            }
        }
        self.transcript
            .observations
            .note_reader_direction(toward_end);
        if let (Some(viewport), Some(rows)) = (edge, &self.transcript.rows)
            && let Err(error) = self.transcript.observations.observe_viewport(
                conversation,
                &shell.core,
                ui,
                rows.scope(),
                viewport,
                clip,
            )
        {
            tracing::warn!(%error, "could not observe scroll at the edge of the transcript");
        }
    }

    pub(super) fn intercept_input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        input: &InputEvent,
        now: aqua::Instant,
    ) -> Option<bool> {
        let wheel = self
            .scroll
            .zoom_wheel
            .offer(input, |at| content_zooms(ui, at));
        match wheel {
            Gesture::Pass => {}
            Gesture::Hold => return Some(true),
            Gesture::Step(step) => return Some(shell.zoom(step)),
        }
        if let InputEvent::PointerDown(pointer, _) = input
            && self.navigation_views.navigation.dismiss(
                ui,
                pointer.position,
                shell.core.clock().now(),
                Self::reduced(ui),
            )
        {
            self.navigation_views.navigation_invalidated.set(true);
        }
        if let InputEvent::PointerDown(pointer, aqua_core::PointerButton::Secondary) = input
            && self.media_views.image_preview.is_none()
            && ui
                .selection_rects()
                .iter()
                .any(|rect| rect.contains(pointer.position))
            && let Some(text) = ui.selected_text().filter(|text| !text.trim().is_empty())
        {
            self.menus.selection_menu = Some((pointer.position, text));
            return Some(true);
        }
        match self
            .sidebar_views
            .account_popup
            .dismiss(ui, input, now.as_secs_f64())
        {
            Ok(true) => {
                (self.sidebar_views.sidebar.emit())(crate::frame::sidebar::Event::Account(
                    crate::ui::chrome::menu::Event::Dismissed,
                ));
                return Some(true);
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not dismiss the account menu");
            }
        }
        let dismissal = {
            let _tm = crate::shell::application::Tm::new("pre.overlays");
            self.sidebar_views
                .sidebar_overlays
                .request_dismissal(ui, input, now.as_secs_f64())
        };
        match dismissal {
            Ok(true) => return Some(true),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not dismiss sidebar overlay");
            }
        }
        let intercepted = self.menus.color_menu.as_mut().map_or(Ok(false), |menu| {
            menu.intercept(ui, input, now.as_secs_f64())
        });
        match intercepted {
            Ok(true) => return Some(true),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not close color copy menu");
            }
        }
        let cycled = {
            let _tm = crate::shell::application::Tm::new("pre.cycle");
            crate::ui::menu_keys::cycle(ui, input)
        };
        if cycled {
            return Some(true);
        }
        if let InputEvent::KeyDown(event) = input
            && self.dialogs.palette_dialog.is_none()
            && self.dialogs.settings.is_none()
            && self.media_views.image_preview.is_none()
            && !self.sidebar_views.sidebar.menu().open()
            && self.navigation_views.navigation.key(event)
        {
            self.navigation_views.navigation_invalidated.set(true);
            return Some(true);
        }
        if let Some(consumed) = self.offer_thread_turn(shell, ui, input) {
            return Some(consumed);
        }
        self.offer_wheel(shell, ui, input, now)
    }

    fn note_settings_pane(&mut self) {
        let turned = self.dialogs.settings_pane.get() != self.dialogs.settings_pane_shown;
        self.noted.note(Cause::SettingsPane, turned);
    }

    fn offer_wheel(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        input: &InputEvent,
        now: aqua::Instant,
    ) -> Option<bool> {
        let _tm = crate::shell::application::Tm::new("pre.wheel");
        if matches!(
            input,
            InputEvent::PointerDown(..)
                | InputEvent::PointerCancel { .. }
                | InputEvent::Focused(false)
        ) {
            self.transcript.observations.cancel_deferred_scroll();
            self.scroll.wheel.cancel_transcript();
        }
        let observations = &self.transcript.observations;
        if let InputEvent::Scroll { at, delta, .. } = input
            && delta.logical().y != 0.0
            && let Some(workspace) = shell.entry.workspace()
            && self.retained_rows == Some(workspace.conversation.rows_epoch())
            && observations
                .current_viewport(&workspace.conversation)
                .is_none()
            && crate::shell::wheel::targets_transcript(ui, *at, delta.logical().y)
        {
            observations.restore_reader(&workspace.conversation, ui);
        }
        if let Some(distance) = self.scroll.wheel.beyond_transcript(ui, input)
            && observations.defer_if_loading(ui, distance)
        {
            self.scroll.wheel.cancel_transcript();
            return Some(true);
        }
        self.scroll.wheel.offer(ui, input, now).map(|_| true)
    }

    fn offer_thread_turn(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        input: &InputEvent,
    ) -> Option<bool> {
        use crate::sidebar::faces::GestureHandling;
        if self.dialogs.settings.is_some()
            || self.media_views.image_preview.is_some()
            || self.sidebar_views.sidebar.menu().open()
        {
            return None;
        }
        let bounds = ui
            .find_debug_selector("sidebar-threads-hover-surface")
            .and_then(|node| ui.tree().visual_rect(node))?;
        let workspace = shell.entry.workspace_mut()?;
        let handling = workspace
            .sidebar
            .offer_thread_turn(&shell.core, input, bounds);
        match handling {
            GestureHandling::Pass => None,
            GestureHandling::Handled => Some(true),
            GestureHandling::Track(contact) | GestureHandling::PickUp(contact) => {
                ui.tree_mut().take_press(contact);
                self.noted.note(Cause::SidebarAnimation, true);
                matches!(handling, GestureHandling::Track(_)).then_some(true)
            }
            GestureHandling::Finish => {
                self.noted.note(Cause::SidebarAnimation, true);
                None
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one input router trying each overlay and surface in priority order"
    )]
    pub(super) fn route_input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        input: &InputEvent,
        consumed: bool,
    ) {
        if matches!(input, InputEvent::PointerMove(_))
            && let Some(menu) = crate::shell::wheel::keyed_node(ui, editor_ui::select::SCROLLER)
            && editor_ui::kit::live::settle_within(ui, menu)
        {
            ctx.request_frame(window, aqua::prelude::FrameReason::INPUT);
        }
        if self.scroll.picker_pan.offer(ui, input) {
            ctx.request_frame(window, aqua::prelude::FrameReason::INPUT);
        }
        self.sync_context(shell, ui, ctx, window);
        if self.sync_navigation(ui, ctx, window, shell.core.clock().now()) {
            crate::core::diagnostics::rebuild_stats::record_event("inv_nav_input");
            self.navigation_views.navigation_invalidated.set(true);
        }
        if let InputEvent::Scroll { at, delta, .. } = input
            && self.media_views.image_preview.is_none()
            && delta.logical().y != 0.0
        {
            let delta = delta.logical();
            if Self::reduced(ui) || delta.x != 0.0 {
                self.scroll.wheel.refresh_hover(ui);
            }
            self.scroll_transcript(shell, ui, *at, delta.y, ctx.now());
        }
        if self.scroll.wheel.active() || self.transcript.observations.has_deferred_scroll() {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        let palette = {
            let _tm = crate::shell::application::Tm::new("input.views.palette");
            self.dispatch_palette(shell, ui)
        };
        {
            let _tm = crate::shell::application::Tm::new("input.views.conversation");
            self.dispatch_conversation(shell, ui, ctx, window);
        }
        let sidebar = {
            let _tm = crate::shell::application::Tm::new("input.views.sidebar");
            self.sync_sidebar(shell, ui, ctx, window)
        };
        self.noted.note(Cause::PaletteInput, palette);
        self.noted.note(Cause::SidebarActions, sidebar);
        let failures = Self::dispatch_failures(shell, ui, ctx);
        self.noted.note(Cause::ActionFailures, failures);
        if self.dialogs.activity.sync(ui) {
            self.noted.note(Cause::ActivityDialog, true);
            return;
        }
        if self.dialogs.settings_dismissed.replace(false) {
            shell.core.close_settings();
            return;
        }
        self.note_settings_pane();
        if consumed || self.media_views.image_preview.is_some() {
            return;
        }
        let InputEvent::KeyDown(event) = input else {
            return;
        };
        let modifiers = event.modifiers;
        let command = modifiers.contains(aqua_core::Modifiers::CONTROL)
            || modifiers.contains(aqua_core::Modifiers::LOGO);
        if command
            && !modifiers.contains(aqua_core::Modifiers::ALT)
            && !modifiers.contains(aqua_core::Modifiers::SHIFT)
            && matches!(event.key, aqua_core::Key::Char('q' | 'Q'))
        {
            ctx.quit();
            return;
        }
        if command
            && !modifiers.contains(aqua_core::Modifiers::ALT)
            && let Some(step) = zoom_key(event.key, modifiers.contains(aqua_core::Modifiers::SHIFT))
        {
            shell.zoom(step);
            return;
        }
        if shell.entry.workspace().is_none() {
            return;
        }
        if modifiers.is_empty()
            && event.key == aqua_core::Key::Named(aqua_core::NamedKey::Escape)
            && self
                .navigation_views
                .navigation
                .close(shell.core.clock().now(), Self::reduced(ui))
        {
            self.noted.note(Cause::Navigation, true);
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
            return;
        }
        if modifiers == aqua_core::Modifiers::ALT
            && event.key == aqua_core::Key::Named(aqua_core::NamedKey::Left)
        {
            shell.core.go_back();
            return;
        }
        if !command || modifiers.contains(aqua_core::Modifiers::SHIFT) {
            return;
        }
        let alt = modifiers.contains(aqua_core::Modifiers::ALT);
        match event.key {
            aqua_core::Key::Char('b' | 'B') if alt => {
                if let Some(workspace) = shell.entry.workspace_mut() {
                    workspace.side_panel = workspace.side_panel.toggled();
                    self.noted.note(Cause::SidePanel, true);
                }
            }
            aqua_core::Key::Char('b' | 'B') if !alt => {
                (self.sidebar_views.sidebar.emit())(crate::frame::sidebar::Event::Toggle);
                ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
            }
            aqua_core::Key::Char(',') if !alt => {
                crate::shell::workspace::Workspace::open_settings(&mut shell.core);
            }
            aqua_core::Key::Char('n' | 'N') if !alt => {
                crate::shell::workspace::Workspace::new_thread(&mut shell.core);
            }
            aqua_core::Key::Char('k' | 'K') if !alt => {
                shell.open_palette(ctx, window);
                self.noted.note(Cause::PaletteInput, true);
            }
            aqua_core::Key::Char(_) | aqua_core::Key::Named(_) => {}
        }
    }

    fn dispatch_failures(shell: &mut Shell, ui: &mut UiApp, ctx: &mut AppCtx<'_>) -> bool {
        use crate::shell::action_failure::{CopySubject, Effect};
        let shown = shell.failures.failure().is_some();
        match shell.failures.drain(ui) {
            Some(Effect::CopyUrl(url)) => {
                if let Err(error) = ctx.clipboard().set_text(url) {
                    shell.failures.copy(CopySubject::Link, &error);
                }
                true
            }
            Some(Effect::KeepDrafts) => {
                let unkept = shell
                    .entry
                    .workspace_mut()
                    .and_then(crate::shell::workspace::Workspace::keep_unkept_drafts);
                shell.failures.retried_drafts(unkept);
                true
            }
            None => shown && shell.failures.failure().is_none(),
        }
    }

    pub(super) fn wake_views(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        self.sync_context(shell, ui, ctx, window);
        if self.work_clock.is_none() {
            let now = shell.core.clock().now();
            self.tick_work_clock(shell, ctx, window, now);
        }
        let cache_expired = self.tick_cache_expiry(shell, ctx, window);
        self.noted.note(Cause::CacheExpiry, cache_expired);
        if self.sync_navigation(ui, ctx, window, shell.core.clock().now()) {
            crate::core::diagnostics::rebuild_stats::record_event("inv_nav_a");
            self.navigation_views.navigation_invalidated.set(true);
        }
        let palette = self.dispatch_palette(shell, ui);
        self.noted.note(Cause::PaletteInput, palette);
        self.dispatch_conversation(shell, ui, ctx, window);
        let sidebar = self.sync_sidebar(shell, ui, ctx, window);
        self.noted.note(Cause::SidebarActions, sidebar);
        if let Some(workspace) = shell.entry.workspace_mut() {
            let offered = shell.failures.offer_drafts(workspace.unkept_drafts());
            self.noted.note(Cause::ActionFailures, offered);
        }
        let failures = Self::dispatch_failures(shell, ui, ctx);
        self.noted.note(Cause::ActionFailures, failures);
        let closed = self.dialogs.activity.sync(ui);
        self.noted.note(Cause::ActivityDialog, closed);
        if self.dialogs.settings_dismissed.replace(false) {
            shell.core.close_settings();
        } else {
            self.note_settings_pane();
        }
    }
}
