use super::{RootViews, rail_refresh, read_watch};
use crate::core::Screen;
use crate::shell::host::Shell;
use crate::shell::refresh::Cause;
use aqua::prelude::AquaWindowId;
use aqua::{AppCtx, UiApp};

impl RootViews {
    pub(super) fn confirm_landing(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        if let Some(workspace) = shell.entry.workspace_mut()
            && workspace.conversation.is_landing()
            && let Some(rows) = &self.transcript.rows
            && let Some(viewport) = self.scroll.transcript_viewport
            && let Some(clip) = crate::shell::wheel::keyed_node(ui, "conversation-transcript")
                .and_then(|node| ui.tree().visual_rect(node))
        {
            match self.transcript.observations.confirm_layout(
                &mut workspace.conversation,
                &shell.core,
                ui,
                rows.scope(),
                viewport,
                clip,
            ) {
                Ok(true) => ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION),
                Ok(false) => {
                    return self
                        .noted
                        .note(Cause::Landed, !workspace.conversation.is_landing());
                }
                Err(error) => tracing::warn!(%error, "could not confirm transcript layout"),
            }
        }
        false
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one frame-completion pass whose steps share the painted rows and timing"
    )]
    pub(super) fn complete_frame(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        #[cfg_attr(
            not(feature = "qualification"),
            expect(
                unused_variables,
                reason = "the frame number only feeds the qualification paint collector"
            )
        )]
        frame: u64,
    ) -> bool {
        let lap_start = crate::shell::stopwatch::Stopwatch::start();
        let early_reveals = {
            let _tm = crate::shell::application::Tm::new("fc.reveals");
            match (&self.transcript.rows, shell.entry.workspace_mut()) {
                (Some(rows), Some(workspace)) => {
                    Some(rows.sync_reveals(ui, &mut workspace.conversation, &shell.core))
                }
                _ => None,
            }
        };
        aqua_core::checkpoint::reach();
        self.dialogs
            .source_dialogs
            .retain(|export| Self::source_export_is_current(shell, export));
        self.bind_row_sources(ui, ctx, window);
        self.sync_resource_jump(ui, ctx, window);
        self.sync_context(shell, ui, ctx, window);
        if let Some(owner) = shell
            .entry
            .workspace()
            .and_then(|workspace| workspace.composer.as_ref())
            && owner.mention_pointer(ui.tree().pointer_position())
        {
            self.transcript.conversation_invalidated.set(true);
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
        if let Some(workspace) = shell.entry.workspace()
            && matches!(shell.core.workspace_screen(), Screen::NewThread { .. })
            && self
                .navigation_views
                .composer_glide
                .awaits(&workspace.new_thread_posting())
        {
            self.transcript.conversation_invalidated.set(true);
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
        self.navigation_views.composer_glide.measure(ui);
        aqua_core::checkpoint::reach();
        self.sync_edges(shell, ui, ctx, window);
        let dispatched = self.dispatch_conversation(shell, ui, ctx, window);
        let sidebar = self.sync_sidebar(shell, ui, ctx, window);
        let previous_end = crate::conversation::adapter::transcript_end(self.composer_height);
        let composer_resized = if let Some(height) = self.composer_measurement.take()
            && self
                .composer_height
                .is_none_or(|previous| (previous - height).abs() >= 0.5)
        {
            self.composer_height = Some(height);
            true
        } else {
            false
        };
        let action_changed = self.noted.note(Cause::Dispatch, dispatched)
            | self.noted.note(Cause::Sidebar, sidebar)
            | self.noted.note(Cause::ComposerHeight, composer_resized);
        let Some(rows) = &self.transcript.rows else {
            return action_changed;
        };
        let Some(workspace) = shell.entry.workspace_mut() else {
            return action_changed;
        };
        let Some(reveals) = early_reveals else {
            return action_changed;
        };
        let mut changed = self.noted.note(Cause::Reveals, reveals.frontier_changed);
        let reveal_active = reveals.changed || reveals.animating;
        let retry = self.pending_stall.observe(
            reveals.pending && !reveals.changed && !reveals.animating,
            ui.tree().invalidation_epoch(),
        );
        if changed || reveal_active || retry {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        aqua_core::checkpoint::reach();
        let events = self.transcript.observations.drain();
        let painted_count = events.painted.len();
        let landing_before = workspace.conversation.is_landing();
        let projected =
            landing_before && rows.publish_projections(&mut workspace.conversation, &shell.core);
        let next_end = crate::conversation::adapter::transcript_end(self.composer_height);
        let relayout = landing_before && (projected || (previous_end - next_end).abs() >= 0.5);
        if relayout {
            self.transcript.observations.invalidate_layout();
        }
        #[cfg(feature = "qualification")]
        self.qualification_paint.begin_frame(rows.scope(), frame);
        if let Some(clip) = crate::shell::wheel::keyed_node(ui, "conversation-transcript")
            .and_then(|node| ui.tree().visual_rect(node))
        {
            let active = ctx
                .window_state(window)
                .is_some_and(|window| window.focused)
                && !workspace.conversation.is_landing();
            let markdown = workspace.markdown.borrow();
            let visible_count = events
                .painted
                .iter()
                .filter(|painted| {
                    painted.snapshot.active.get()
                        && painted.bounds.h > 0.0
                        && !painted.bounds.intersect(clip).is_empty()
                })
                .count();
            let candidates: Vec<_> = events
                .painted
                .into_iter()
                .filter_map(|painted| {
                    #[cfg(feature = "qualification")]
                    let observation = std::rc::Rc::clone(&painted);
                    let candidate = painted.capture(
                        &workspace.conversation,
                        &shell.core,
                        &markdown,
                        rows.scope(),
                        clip,
                        active,
                    );
                    #[cfg(feature = "qualification")]
                    {
                        let painted = observation;
                        if painted.snapshot.active.get()
                            && painted.bounds.w > 0.0
                            && painted.bounds.h > 0.0
                            && !painted.bounds.intersect(clip).is_empty()
                        {
                            let item = if let crate::conversation::fold::Row::Text { id, .. } =
                                painted.snapshot.row.semantic()
                            {
                                Some(id.to_string())
                            } else {
                                None
                            };
                            self.qualification_paint.record(
                                painted.serial,
                                crate::qualification::observation::PaintedRow {
                                    key: format!("{:?}", painted.snapshot.row.key()),
                                    item,
                                    item_seq: painted.snapshot.item_seq,
                                    observed_seq: candidate
                                        .as_ref()
                                        .map(editor_conversation::view::transcript::ObservedRead::observed_seq),
                                    bounds_bits: crate::qualification::observation::rect_bits(
                                        painted.bounds,
                                    ),
                                    clip_bits: crate::qualification::observation::rect_bits(clip),
                                    revealed: painted.snapshot.revealed,
                                },
                            );
                        }
                    }
                    candidate
                })
                .collect();
            crate::core::diagnostics::open_timing::gate(
                &crate::core::diagnostics::open_timing::Gate {
                    reason: reveals.reason,
                    reveal: crate::core::diagnostics::open_timing::Reveal {
                        pending: reveals.pending,
                        changed: reveals.changed,
                        animating: reveals.animating,
                    },
                    active,
                    painted: painted_count,
                    visible: visible_count,
                    candidates: candidates.len(),
                    elapsed: lap_start.measured(),
                },
            );
            for candidate in candidates {
                candidate.acknowledge(&workspace.conversation, &mut shell.core, &markdown);
            }
            let _tm_viewports = crate::shell::application::Tm::new("fc.viewports");
            let latest = events
                .viewports
                .into_iter()
                .rfind(|event| event.active.get());
            if let Some(event) = &latest {
                let rebuild = rail_refresh::Rail {
                    navigation: &mut self.navigation_views.navigation,
                    marker: &mut self.navigation_views.navigation_marker,
                    transcript_viewport: self.scroll.transcript_viewport,
                }
                .refresh(
                    ui,
                    ctx,
                    window,
                    &workspace.conversation,
                    &shell.core,
                    event.viewport,
                );
                changed |= self.noted.note(Cause::Viewport, rebuild);
                self.scroll.transcript_viewport = Some(event.viewport);
            }
            if !relayout
                && let Some(viewport) = self.scroll.transcript_viewport
                && (latest.is_some()
                    || self
                        .transcript
                        .observations
                        .needs_viewport(&workspace.conversation))
            {
                let was_following = workspace
                    .conversation
                    .view
                    .as_ref()
                    .is_some_and(|view| view.viewport.state().is_following());
                let previous = workspace.conversation.rows_epoch();
                match self.transcript.observations.observe_viewport(
                    &mut workspace.conversation,
                    &shell.core,
                    ui,
                    rows.scope(),
                    viewport,
                    clip,
                ) {
                    Ok(confirm) => {
                        if confirm {
                            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
                        }
                        changed |= self
                            .noted
                            .note(Cause::Rows, previous != workspace.conversation.rows_epoch());
                        changed |= was_following
                            != workspace
                                .conversation
                                .view
                                .as_ref()
                                .is_some_and(|view| view.viewport.state().is_following());
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not observe transcript viewport");
                    }
                }
            }
            if landing_before && workspace.conversation.landing.is_none() {
                changed |= self.noted.note(Cause::Landed, true);
            }
            let reveal_settled = !reveals.pending && !reveals.animating;
            let watch = read_watch::ReadWatch::of(
                &workspace.conversation,
                &shell.core,
                active,
                reveal_settled,
            );
            if watch.wants_recheck(self.read_watch.as_ref()) {
                for painted in self
                    .transcript
                    .observations
                    .on_screen(ui, &workspace.conversation)
                {
                    if let Some(candidate) = painted.capture(
                        &workspace.conversation,
                        &shell.core,
                        &markdown,
                        rows.scope(),
                        clip,
                        active,
                    ) {
                        candidate.acknowledge(&workspace.conversation, &mut shell.core, &markdown);
                    }
                }
            }
            self.read_watch = Some(watch);
        }
        aqua_core::checkpoint::reach();
        let _tm_after = crate::shell::application::Tm::new("fc.after");
        crate::conversation::view::transcript::apply_heights(
            &mut workspace.conversation,
            events.heights,
        );
        changed |= self.noted.note(
            Cause::Projections,
            projected
                || (!landing_before
                    && rows.publish_projections(&mut workspace.conversation, &shell.core)),
        );
        let after_layout = rows.after_layout(ui);
        changed |= self.noted.note(Cause::AfterLayout, after_layout.rebuild);
        if after_layout.rebuild
            || rows.motion_active(ui)
            || workspace.conversation.disclosures.active()
        {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        self.sync_scroll(&mut workspace.conversation, ui, ctx, window);
        changed | action_changed
    }
}
