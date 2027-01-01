use super::{
    ComposerOwner, MODEL_EDGE_BOTTOM, MODEL_EDGE_TOP, PROJECT_EDGE_BOTTOM, PROJECT_EDGE_TOP,
    PROJECT_SCROLL, PROMPT_EDGE_BOTTOM, PROMPT_EDGE_TOP, PROMPT_SCROLL,
};
use editor_ui::theme::ArtisanTheme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelUpdate {
    Unchanged,
    Repaint,
    Rebuild,
}

impl ComposerOwner {
    pub fn needs_card_refresh(&self) -> bool {
        self.strip_moving.get()
            || self.queue_landed.take()
            || self
                .primary_swap
                .get()
                .feedback_elapsed(web_time::Instant::now())
    }

    pub fn placeholder(
        &self,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        question: Option<&artisan_api::Question>,
        now: web_time::Instant,
    ) -> &'static str {
        let controller = self.controller.borrow();
        let hint = self
            .steer_hint
            .get()
            .observe(controller.live_steer(host), now);
        self.steer_hint.set(hint);
        controller.placeholder(host, question, super::by_touch(theme), hint.shown())
    }

    pub fn settle_placeholder(&self, now: web_time::Instant) -> bool {
        let hint = self.steer_hint.get();
        let settled = hint.settle(now);
        self.steer_hint.set(settled);
        settled != hint
    }

    pub fn placeholder_deadline(&self) -> Option<web_time::Instant> {
        self.steer_hint.get().deadline()
    }

    pub fn advance_model_menu(&self, app: &mut aqua::UiApp, now: web_time::Instant) -> ModelUpdate {
        use super::super::model_list::ListUpdate;
        let mut controller = self.controller.borrow_mut();
        if controller.picker.menu != Some(super::super::picker::Menu::Model) {
            return ModelUpdate::Unchanged;
        }
        let opened = self
            .model_popup
            .as_ref()
            .is_none_or(|popup| !popup.is_animating(app));
        let mut hover = self.model_hover.borrow_mut();
        let mut rebuild = opened
            && controller.picker.axis.is_none()
            && (hover.advance(now) || self.options_deferred.take());
        let mut changed = false;
        let layout = self.model_layout.borrow();
        if let Some((layout, height)) = layout.as_ref()
            && let Some(node) = editor_ui::scroll_edge::keyed(app, editor_ui::scroll::MODEL_MENU)
            && let Some(kept) = app.tree().scroll_offset(node)
        {
            match self.model_scroll.borrow_mut().advance(
                layout,
                &controller.picker.models,
                *height,
                kept.y,
                now,
                self.reduced_motion,
            ) {
                ListUpdate::EngineChanged => rebuild = true,
                ListUpdate::ScrollTo(y) => {
                    changed |= app
                        .tree_mut()
                        .scroll_to(node, aqua_core::Point::new(kept.x, y));
                }
                ListUpdate::Unchanged => {}
            }
            if opened
                && hover
                    .shown()
                    .is_some_and(|target| !super::model_menu::row_visible(app, node, target))
            {
                hover.hide();
                self.passing.set(false);
                controller.picker.axis = None;
                controller.picker.axis_cursor = None;
                rebuild = true;
            }
        }
        if rebuild {
            ModelUpdate::Rebuild
        } else if changed {
            ModelUpdate::Repaint
        } else {
            ModelUpdate::Unchanged
        }
    }

    pub fn needs_animation(&self, app: &aqua::UiApp) -> bool {
        self.strip_moving.get()
            || self.queue_landed.get()
            || self.controller.borrow().queue.reorder.borrow().moving()
            || self
                .primary_swap
                .get()
                .needs_frame(web_time::Instant::now())
            || self.note_ticker.borrow().is_animating()
            || (self.controller.borrow().picker.menu == Some(super::super::picker::Menu::Model)
                && ((self.model_hover.borrow().waiting()
                    && self.controller.borrow().picker.axis.is_none())
                    || self.options_deferred.get()
                    || self.model_scroll.borrow().jumping()))
            || self
                .choices_popup
                .as_ref()
                .is_some_and(|choices| choices.popup.is_animating(app))
            || self
                .options_popup
                .as_ref()
                .is_some_and(|options| options.popup.is_animating(app))
            || self
                .model_popup
                .as_ref()
                .is_some_and(|popup| popup.is_animating(app))
            || self
                .mention_popup
                .as_ref()
                .is_some_and(|popup| popup.is_animating(app))
            || self
                .host_popup
                .as_ref()
                .is_some_and(|popup| popup.is_animating(app))
            || self
                .project_popup
                .as_ref()
                .is_some_and(|popup| popup.is_animating(app))
    }

    pub fn advance_edges(
        &self,
        app: &mut aqua::UiApp,
        theme: &ArtisanTheme,
        reduced: bool,
        now: web_time::Instant,
    ) -> bool {
        let prompt = self.prompt_edges(theme).advance(app, reduced, now);
        prompt | self.advance_picker_edges(app, theme, reduced, now)
    }

    pub(super) fn prompt_edges(&self, theme: &ArtisanTheme) -> editor_ui::scroll_edge::InsetBands {
        editor_ui::scroll_edge::InsetBands {
            scroll: PROMPT_SCROLL,
            top: PROMPT_EDGE_TOP,
            bottom: PROMPT_EDGE_BOTTOM,
            color: editor_ui::scroll_edge::inset_shadow_color(theme),
            edges: self.prompt_edges.clone(),
        }
    }

    fn advance_picker_edges(
        &self,
        app: &mut aqua::UiApp,
        theme: &ArtisanTheme,
        reduced: bool,
        now: web_time::Instant,
    ) -> bool {
        let controller = self.controller.borrow();
        let picker = &controller.picker;
        let shadow = editor_ui::scroll_edge::inset_shadow_color(theme);
        match picker.menu {
            Some(super::super::picker::Menu::Project) => editor_ui::scroll_edge::EdgeSurface {
                edges: &picker.project_edges,
                scroller: PROJECT_SCROLL,
                top: PROJECT_EDGE_TOP,
                bottom: PROJECT_EDGE_BOTTOM,
                top_color: shadow,
                bottom_color: shadow,
                paint: editor_ui::scroll_edge::EdgePaint::InsetShadow,
            }
            .advance(app, reduced, now),
            Some(super::super::picker::Menu::Model) if picker.axis.is_none() => {
                editor_ui::scroll_edge::EdgeSurface {
                    edges: &picker.model_edges,
                    scroller: editor_ui::scroll::MODEL_MENU,
                    top: MODEL_EDGE_TOP,
                    bottom: MODEL_EDGE_BOTTOM,
                    top_color: shadow,
                    bottom_color: shadow,
                    paint: editor_ui::scroll_edge::EdgePaint::InsetShadow,
                }
                .advance(app, reduced, now)
            }
            _ => false,
        }
    }

    pub fn advance_primary(&self, app: &mut aqua::UiApp, now: web_time::Instant) {
        let mut swap = self.primary_swap.get();
        let settled = swap.settle(now);
        if settled || swap.needs_frame(now) {
            super::super::swap::advance(app, swap, now);
        }
        self.primary_swap.set(swap);
    }

    pub fn advance_queue(&self, app: &mut aqua::UiApp, now: web_time::Instant) {
        let controller = self.controller.borrow();
        let mut reorder = controller.queue.reorder.borrow_mut();
        if !reorder.moving() {
            return;
        }
        if let Some(rows) = editor_ui::scroll_edge::keyed(app, super::queue::ROWS)
            && let (Some(viewport), Some(offset)) =
                (app.tree().visual_rect(rows), app.tree().scroll_offset(rows))
        {
            let distance = reorder.scroll(viewport, now);
            if distance != 0.0 {
                app.tree_mut()
                    .scroll_to(rows, aqua_core::Point::new(offset.x, offset.y + distance));
            }
        }
        if let Some(slot) = reorder
            .lifted()
            .and_then(|item| editor_ui::scroll_edge::keyed(app, &super::queue::slot_key(item)))
            .and_then(|slot| app.tree().visual_rect(slot))
        {
            reorder.follow_slot(slot);
        }
        let shifted = reorder.shifted();
        let motion = reorder.advance(now, self.reduced_motion);
        for item in shifted.into_iter().chain(reorder.shifted()) {
            let Some(node) = editor_ui::scroll_edge::keyed(app, &super::queue::row_key(&item))
            else {
                continue;
            };
            let Some(mut paint) = app.tree().get(node).map(|record| record.paint().clone()) else {
                continue;
            };
            paint.transform = Some(aqua_core::Transform2D::translate(0.0, reorder.shift(&item)));
            app.tree_mut().set_paint(node, paint);
        }
        if motion == super::super::queue::Motion::Landed {
            self.queue_landed.set(true);
        }
    }

    #[must_use]
    pub fn queue_grip_at(
        &self,
        app: &aqua::UiApp,
        host: &editor_core::HostData,
        at: aqua_core::Point,
    ) -> bool {
        let rect = |key: &str| {
            editor_ui::scroll_edge::keyed(app, key).and_then(|node| app.tree().visual_rect(node))
        };
        if !rect(super::queue::ROWS).is_some_and(|rows| rows.contains(at)) {
            return false;
        }
        let controller = self.controller.borrow();
        let queued = controller.shown_queue(host);
        queued
            .iter()
            .filter(|message| !controller.queue.edits(&message.id))
            .filter_map(|message| rect(&super::queue::slot_key(&message.id)))
            .any(|slot| super::queue::grips(queued.len(), slot, at))
    }

    pub fn advance_note_ticker(&self, app: &mut aqua::UiApp, now: f64) {
        let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("composer-note-ticker"));
        let node = app.tree().nodes_with_key(key).into_iter().next();
        if let Some(node) = node {
            self.note_ticker
                .borrow_mut()
                .advance(app, node, now, self.reduced_motion);
        } else {
            *self.note_ticker.borrow_mut() =
                editor_ui::marquee::Marquee::new("composer-note-ticker", "");
        }
    }
}
