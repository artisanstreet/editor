use super::RootViews;
use crate::core::Screen;
use crate::shell::host::Shell;
use aqua::prelude::AquaWindowId;
use aqua::{AppCtx, UiApp};

impl RootViews {
    pub(super) fn sync_context(
        &mut self,
        shell: &Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        let _tm = crate::shell::application::Tm::new("v.context");
        self.ui_now = ctx.now();
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let pause_thread_motion = reduced || matches!(shell.core.screen(), Screen::Settings(_));
        let now = shell.core.clock().now();
        if let Some(deadline) = [
            self.lost.deadline(reduced),
            self.departures.deadline(now),
            self.thread_loading.deadline(now, pause_thread_motion),
        ]
        .into_iter()
        .flatten()
        .min()
        {
            ctx.request_animation_deadline(
                window,
                ctx.now() + deadline.saturating_duration_since(now),
            );
        }
        Self::request_landing_deadline(shell, ctx, window, now);
        if self.lost.animating(reduced)
            || self
                .thread_loading
                .animated_key(now, pause_thread_motion)
                .is_some()
        {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
    }

    pub(super) fn sync_scroll(
        &mut self,
        conversation: &mut crate::conversation::controller::Conversation,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        let _tm = crate::shell::application::Tm::new("v.scroll");
        self.take_scroll_request(conversation);
        let Some(node) = crate::shell::wheel::keyed_node(ui, "conversation-transcript") else {
            return;
        };
        let mut changed = false;
        if let Some(action) = &self.scroll.scroll_request {
            use crate::conversation::adapter::ScrollResolution;
            match crate::conversation::adapter::resolve_scroll(
                conversation,
                action,
                Self::reduced(ui),
            ) {
                ScrollResolution::Cancelled => self.scroll.scroll_request = None,
                ScrollResolution::AwaitingRows => {}
                ScrollResolution::Ready(directive) => {
                    let x = ui.tree().scroll_offset(node).map_or(0.0, |offset| offset.x);
                    if let Some(moved) = crate::conversation::scroll::apply_directive(
                        ui,
                        &mut self.scroll.smooth_scroll,
                        &directive,
                        self.scroll.frame_time,
                        x,
                    ) {
                        changed |= moved;
                        self.scroll.scroll_request = None;
                    }
                }
            }
        }
        if !self.scroll.smooth_scroll.active() || self.scroll.smooth_scroll.reflowing() {
            changed |= self.advance_scroll(conversation, ui, node);
        }
        if self.scroll.smooth_scroll.active() {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        } else if changed {
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
    }

    pub(super) fn hold_transcript_end(
        &mut self,
        conversation: &crate::conversation::controller::Conversation,
        ui: &mut UiApp,
        card_width: f32,
    ) {
        let previous = self.scroll.card_width.replace(card_width);
        let reflowed = previous.is_some_and(|previous| (previous - card_width).abs() >= 0.5);
        let following = conversation
            .view
            .as_ref()
            .is_some_and(|view| view.viewport.state().is_following());
        if reflowed && following && self.scroll.smooth_scroll.reflow() {
            crate::conversation::scroll::enter_tail(ui);
        }
    }

    pub(super) fn advance_scroll(
        &mut self,
        conversation: &crate::conversation::controller::Conversation,
        ui: &mut UiApp,
        node: aqua_core::NodeId,
    ) -> bool {
        let (Some(rect), Some(content), Some(current)) = (
            ui.tree().rect(node).filter(|rect| rect.h > 0.0),
            ui.tree().content_size(node),
            ui.tree().scroll_offset(node),
        ) else {
            self.scroll.smooth_scroll.cancel();
            return false;
        };
        let maximum = (content.h - rect.h).max(0.0);
        let following = conversation
            .view
            .as_ref()
            .is_some_and(|view| view.viewport.state().is_following());
        let step = self.scroll.smooth_scroll.step(
            following,
            Self::reduced(ui),
            conversation.is_landing(),
            conversation.disclosures.active(),
            crate::conversation::scroll::following_tail(ui),
            -current.y,
            maximum,
            self.scroll.frame_time,
        );
        crate::conversation::scroll::apply_step(ui, step, current.x)
    }

    pub(super) fn sync_edges(
        &self,
        shell: &Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        use crate::ui::scroll_edge::EdgeSurface;
        let _tm = crate::shell::application::Tm::new("v.edges");
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let now = shell.core.clock().now();
        let theme = shell.preferences.theme();
        let page = |ui: &mut UiApp, edges: &crate::ui::scroll_edge::ScrollEdges, color| {
            EdgeSurface {
                edges,
                scroller: "settings-main-scroll",
                top: "settings-edge-top",
                bottom: "settings-edge-bottom",
                top_color: color,
                bottom_color: color,
                paint: crate::ui::scroll_edge::EdgePaint::Gradient,
            }
            .advance(ui, reduced, now)
        };
        if shell.entry.setup.visible() {
            if page(ui, &shell.entry.controller.scroll_edges, theme.colors.frame) {
                ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
            }
            return;
        }
        let Some(workspace) = shell.entry.workspace() else {
            return;
        };
        let mut moving = EdgeSurface {
            edges: &self.scroll.transcript_edges,
            scroller: "conversation-transcript",
            top: "conversation-edge-top",
            bottom: "conversation-edge-bottom",
            top_color: theme.colors.background,
            bottom_color: theme.colors.background,
            paint: crate::ui::scroll_edge::EdgePaint::ContouredTop,
        }
        .advance(ui, reduced, now);
        moving |= EdgeSurface {
            edges: &workspace.sidebar.threads_edges,
            scroller: crate::shell::wheel::THREADS,
            top: "sidebar-threads-edge-top",
            bottom: "sidebar-threads-edge-bottom",
            top_color: theme.colors.frame,
            bottom_color: theme.colors.frame,
            paint: crate::ui::scroll_edge::EdgePaint::Gradient,
        }
        .advance(ui, reduced, now);
        moving |= EdgeSurface {
            edges: &self.scroll.overview_edges,
            scroller: crate::frame::overview::AGENTS_KEY,
            top: crate::frame::overview::AGENTS_EDGE_TOP,
            bottom: crate::frame::overview::AGENTS_EDGE_BOTTOM,
            top_color: crate::frame::overview::agents_edge_color(&theme),
            bottom_color: crate::frame::overview::agents_edge_color(&theme),
            paint: crate::ui::scroll_edge::EdgePaint::Gradient,
        }
        .advance(ui, reduced, now);
        if matches!(shell.core.screen(), Screen::Settings(_)) {
            moving |= workspace
                .settings
                .advance_select_edges(ui, &theme, reduced, now);
            moving |= page(
                ui,
                &workspace.settings.scroll_edges,
                theme.colors.background,
            );
            let carve = crate::ui::carved::Carve::of(&theme);
            moving |= EdgeSurface {
                edges: &workspace.settings.navigation_edges,
                scroller: "settings-dialog-nav",
                top: "settings-nav-top",
                bottom: "settings-nav-bottom",
                top_color: carve.frame,
                bottom_color: carve.frame,
                paint: crate::ui::scroll_edge::EdgePaint::Gradient,
            }
            .advance(ui, reduced, now);
            moving |= EdgeSurface {
                edges: &workspace.settings.prompt_edges,
                scroller: "global-prompt-scroll",
                top: crate::settings::ui::PROMPT_EDGE_TOP,
                bottom: crate::settings::ui::PROMPT_EDGE_BOTTOM,
                top_color: carve.well,
                bottom_color: carve.well,
                paint: crate::ui::scroll_edge::EdgePaint::Gradient,
            }
            .advance(ui, reduced, now);
            let list = crate::settings::ui::list_edge_color(&theme);
            moving |= EdgeSurface {
                edges: &workspace.settings.list_edges,
                scroller: crate::settings::ui::LIST,
                top: crate::settings::ui::LIST_EDGE_TOP,
                bottom: crate::settings::ui::LIST_EDGE_BOTTOM,
                top_color: list,
                bottom_color: list,
                paint: crate::ui::scroll_edge::EdgePaint::Gradient,
            }
            .advance(ui, reduced, now);
        }
        if let Some(palette) = &self.dialogs.palette {
            moving |= palette.results(&theme).advance(ui, reduced, now);
        }
        if let Some(composer) = &workspace.composer {
            moving |= composer.advance_edges(ui, &theme, reduced, now);
        }
        if moving {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
    }

    pub(super) fn sync_transcript_reveal(shell: &mut Shell, ui: &mut UiApp) -> bool {
        let Some(workspace) = shell.entry.workspace_mut() else {
            return false;
        };
        if Self::reduced(ui) {
            workspace.conversation.skip_reveal();
        }
        let reveal = workspace
            .conversation
            .reveal(workspace.conversation.clock().now());
        let Some(node) =
            crate::shell::wheel::keyed_node(ui, crate::conversation::view::TRANSCRIPT_FRAME)
        else {
            return false;
        };
        let Some(mut paint) = ui.tree().get(node).map(|record| record.paint().clone()) else {
            return false;
        };
        if paint.opacity != Some(reveal) {
            paint.opacity = Some(reveal);
            ui.tree_mut().set_paint(node, paint);
        }
        !workspace.conversation.is_landing() && reveal < 1.0
    }
}
