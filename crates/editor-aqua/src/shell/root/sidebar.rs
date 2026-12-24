use super::{RootViews, reveal};
use crate::shell::host::Shell;
use crate::shell::refresh::Cause;
use aqua::prelude::AquaWindowId;
use aqua::{AppCtx, UiApp};
use aqua_ui::element::Element;
use std::rc::Rc;

impl RootViews {
    fn release_sidebar_views(&mut self, ui: &mut UiApp) {
        self.sidebar_views.dispose(ui);
        self.navigation_views.navigation.dispose();
        self.scroll.transcript_viewport = None;
        self.transcript.unbind();
    }

    pub(super) fn release_workspace_views(&mut self, ui: &mut UiApp) {
        self.transcript.dispose(ui);
        self.composer_height = None;
        self.composer_measurement.set(None);
        self.release_sidebar_views(ui);
        self.context_reading = None;
        self.media_views.dispose();
        self.menus.dispose(ui);
        self.dialogs.dispose(ui);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one sidebar sync over model, overlays and the refreshed subtree"
    )]
    pub(super) fn sync_sidebar(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        let _tm = crate::shell::application::Tm::new("v.sidebar");
        let Some(workspace) = shell.entry.workspace_mut() else {
            self.release_sidebar_views(ui);
            return false;
        };
        let now = ctx.now().as_secs_f64();
        let mut changed = false;
        changed |= workspace.dispatch_sidebar_actions(&mut shell.core);
        let Some(owner) = ui.find_debug_selector("workspace-root") else {
            return changed;
        };
        let snapshot = ui.drag_snapshot();
        let instance = snapshot.as_ref().and_then(|snapshot| {
            let payload = snapshot.payload.get::<crate::core::DraggedThread>()?;
            workspace.sidebar.drag_instance(&shell.core, payload)
        });
        let mut preview_changed = false;
        for effect in workspace.sidebar.drain_effects() {
            match effect {
                crate::sidebar::controller::SidebarEffect::ShowDragPreview { payload, offset } => {
                    if let Some(preview) = self.sidebar_views.sidebar_drag.take() {
                        preview.dispose(ui);
                    }
                    if let Some((snapshot, instance)) =
                        snapshot.as_ref().zip(instance).filter(|(snapshot, _)| {
                            snapshot.payload.get::<crate::core::DraggedThread>() == Some(&payload)
                        })
                    {
                        match crate::sidebar::drag_preview::DragPreviewHost::open(
                            ui,
                            owner,
                            instance,
                            snapshot,
                            offset,
                            &shell.preferences.theme(),
                        ) {
                            Ok(preview) => self.sidebar_views.sidebar_drag = preview,
                            Err(error) => tracing::warn!(%error, "could not open drag preview"),
                        }
                    }
                    preview_changed = true;
                }
                crate::sidebar::controller::SidebarEffect::HideDragPreview => {
                    if let Some(preview) = self.sidebar_views.sidebar_drag.take() {
                        preview.dispose(ui);
                        preview_changed = true;
                    }
                }
                crate::sidebar::controller::SidebarEffect::Reveal(hit) => {
                    self.navigation_views.reveal =
                        Some(reveal::Reveal::new(hit, shell.core.clock().now()));
                    ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
                }
            }
        }
        if let Some(preview) = &mut self.sidebar_views.sidebar_drag {
            match preview.sync(ui, instance, snapshot.as_ref()) {
                Ok(true) => {}
                Ok(false) => {
                    self.sidebar_views.sidebar_drag = None;
                    preview_changed = true;
                }
                Err(error) => {
                    tracing::warn!(%error, "could not move drag preview");
                    if let Some(preview) = self.sidebar_views.sidebar_drag.take() {
                        preview.dispose(ui);
                    }
                    preview_changed = true;
                }
            }
        }
        let position = snapshot.as_ref().map(|snapshot| snapshot.pointer.position);
        if preview_changed
            || self.sidebar_views.sidebar_drag.is_some()
                && self.sidebar_views.drag_position != position
        {
            ctx.request_frame(window, aqua::prelude::FrameReason::INPUT);
        }
        self.sidebar_views.drag_position = position;
        if let Err(error) = self.sidebar_views.sidebar_overlays.sync(
            ui,
            owner,
            &workspace.sidebar,
            &shell.core,
            &shell.preferences.theme(),
            now,
            &workspace.sidebar_emit(),
        ) {
            tracing::warn!(error = %diagnostics::chain(&error), "could not synchronize sidebar overlays");
        }
        if self.sidebar_views.sidebar_overlays.is_animating(ui) {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        if let Some(editor) = self.sidebar_views.sidebar_overlays.active_editor()
            && let Some(key) = editor.text_key()
        {
            let key = aqua_ui::tree::hash_key(key);
            let nodes: Vec<_> = ui
                .tree()
                .traverse()
                .into_iter()
                .filter(|node| {
                    ui.tree()
                        .get(*node)
                        .is_some_and(|record| record.key == Some(key))
                })
                .collect();
            if let [node] = nodes.as_slice()
                && editor.sync(ui.tree_mut(), *node)
            {
                ctx.request_frame(window, aqua::prelude::FrameReason::INPUT);
            }
        }
        changed
    }

    pub(super) fn take_sidebar_events(&mut self, now: web_time::Instant, reduced: bool) {
        let layout = |sidebar: &crate::frame::sidebar::Sidebar| {
            (sidebar.open(), sidebar.list_page(), sidebar.searching())
        };
        let before = layout(&self.sidebar_views.sidebar);
        let menu = self.sidebar_views.sidebar.menu().open();
        if !self.sidebar_views.sidebar.take_events(now, reduced) {
            return;
        }
        let sidebar = &self.sidebar_views.sidebar;
        let cause = if before == layout(sidebar) {
            if menu == sidebar.menu().open() {
                Cause::SidebarAnimation
            } else {
                Cause::SidebarActions
            }
        } else if sidebar.duo().is_some() || sidebar.form().phone() {
            Cause::SidebarForm
        } else {
            Cause::SidebarEvents
        };
        self.noted.note(cause, true);
    }

    pub(super) fn schedule_sidebar(
        &self,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        now: web_time::Instant,
    ) {
        if self.sidebar_views.sidebar.animating() {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        if let Some(deadline) = self.sidebar_views.sidebar.deadline() {
            let wait = deadline.saturating_duration_since(now);
            ctx.request_animation_deadline(window, ctx.now() + wait);
        }
    }

    pub(super) fn tree_emit(
        &self,
        workspace: &crate::shell::workspace::Workspace,
    ) -> Rc<dyn Fn(crate::sidebar::view::ViewAction)> {
        use crate::sidebar::view::ViewAction;
        let emit = workspace.sidebar_emit();
        if !self.sidebar_views.sidebar.searching() && !self.sidebar_views.sidebar.form().phone() {
            return emit;
        }
        let close = self.sidebar_views.sidebar.emit();
        Rc::new(move |action| {
            if matches!(
                action,
                ViewAction::OpenThread { .. }
                    | ViewAction::OpenHit { .. }
                    | ViewAction::NewThread(_)
                    | ViewAction::Navigate(_)
            ) {
                close(crate::frame::sidebar::Event::Search(false));
            }
            emit(action);
        })
    }

    pub(super) fn search_parts(
        &self,
        workspace: &crate::shell::workspace::Workspace,
        theme: &crate::ui::theme::ArtisanTheme,
        tree: Option<Element>,
        dest: crate::frame::search::Destinations,
        now: web_time::Instant,
    ) -> (Option<Element>, Option<Element>, Element) {
        let search = tree
            .is_some()
            .then(|| self.search_bar(workspace, theme, dest, now));
        let ((search, tree), (bar, results)) = if self.sidebar_views.sidebar.searching() {
            ((None, None), (search, tree))
        } else {
            ((search, tree), (None, None))
        };
        let overlay = crate::frame::search::overlay(
            theme,
            crate::frame::search::Overlay {
                progress: self.sidebar_views.sidebar.search(now),
                anchor: crate::frame::view::search_anchor(),
                bar,
                results,
                emit: self.sidebar_views.sidebar.emit(),
            },
        );
        (search, tree, overlay)
    }

    fn search_bar(
        &self,
        workspace: &crate::shell::workspace::Workspace,
        theme: &crate::ui::theme::ArtisanTheme,
        dest: crate::frame::search::Destinations,
        now: web_time::Instant,
    ) -> Element {
        let popout = self.sidebar_views.sidebar.searching();
        let mut field = *theme;
        if !popout {
            field.colors.text_faint = theme.colors.text;
        }
        let editor = crate::sidebar::view::search_editor(
            &workspace.sidebar,
            &field,
            now,
            workspace.sidebar_emit(),
        );
        let indicator = self.search_indicator(workspace, theme, now).0;
        if popout {
            crate::frame::search::popout_input(editor, indicator)
        } else {
            crate::frame::search::bar(
                theme,
                editor,
                indicator,
                self.sidebar_views.sidebar.emit(),
                dest,
                self.sidebar_views.sidebar.form(),
                self.sidebar_views.sidebar.has_control_bar(),
            )
        }
    }

    fn search_indicator(
        &self,
        workspace: &crate::shell::workspace::Workspace,
        theme: &crate::ui::theme::ArtisanTheme,
        now: web_time::Instant,
    ) -> (Element, bool) {
        use crate::frame::search::Icon;
        use crate::sidebar::controller::TextSearchStatus;
        let icon = match workspace.sidebar.text_search_status() {
            TextSearchStatus::Searching => Icon::Spinner,
            _ if workspace.sidebar.search.borrow().text().trim().is_empty() => Icon::Search,
            TextSearchStatus::Idle | TextSearchStatus::Failed(_) => Icon::Clear,
        };
        let emit = workspace.sidebar_emit();
        self.sidebar_views.search_motion.borrow_mut().indicator(
            theme,
            icon,
            now,
            theme.interaction.motion == crate::ui::theme::Motion::Reduced,
            Rc::new(move || emit(crate::sidebar::view::ViewAction::ClearSearch)),
        )
    }

    pub(super) fn refresh_search_indicator(&self, shell: &Shell, ui: &mut UiApp) -> bool {
        use crate::frame::search::INDICATOR;
        if ui.find_debug_selector(INDICATOR).is_none() {
            return false;
        }
        let Some(workspace) = shell.entry.workspace() else {
            return false;
        };
        let (indicator, active) = self.search_indicator(
            workspace,
            &shell.preferences.theme(),
            shell.core.clock().now(),
        );
        match ui.refresh_subtree(INDICATOR, indicator) {
            Ok(true) => active,
            Ok(false) => false,
            Err(error) => {
                tracing::warn!(%error, "could not refresh the sidebar search indicator");
                false
            }
        }
    }

    pub(super) fn duo_controls(
        &self,
        shell: &Shell,
        place: crate::frame::control_bar::Place,
    ) -> Option<Element> {
        let sidebar = &self.sidebar_views.sidebar;
        let duo = sidebar.duo()?;
        let bar = duo.bar()?;
        self.workspace_key.is_some().then(|| {
            crate::frame::control_bar::view(
                &shell.preferences.theme(),
                duo,
                bar,
                place,
                shell.core.screen(),
                sidebar.list_page(),
                &sidebar.emit(),
            )
        })
    }

    pub(super) fn settings_companion(
        &self,
        shell: &Shell,
        window_height: f32,
    ) -> Option<crate::ui::dialog::Companion> {
        use aqua_protocol::BarEdge;
        let bar = self.sidebar_views.sidebar.duo()?.bar()?;
        let bottom = crate::shell::application::page_insets(shell.insets).bottom;
        let element = self.duo_controls(
            shell,
            crate::frame::control_bar::Place {
                daemon: shell.core.daemon_enabled(),
                window_height,
                bottom,
            },
        )?;
        let (left, right) = match bar.edge {
            BarEdge::Left => (bar.width, 0.0),
            BarEdge::Right => (0.0, bar.width),
        };
        Some(crate::ui::dialog::Companion {
            element,
            strip: aqua_core::Insets {
                left,
                right,
                top: 0.0,
                bottom: 0.0,
            },
        })
    }

    pub(super) fn sidebar_model(
        &self,
        theme: &crate::ui::theme::ArtisanTheme,
        search: Option<Element>,
        tree: Option<Element>,
        account: Option<&crate::ui::chrome::account::Account>,
        dest: crate::frame::search::Destinations,
        now: web_time::Instant,
    ) -> crate::frame::view::Sidebar {
        crate::frame::view::Sidebar {
            width: self.sidebar_views.sidebar.width(now),
            blend: self.sidebar_views.sidebar.blend(now),
            open: self.sidebar_views.sidebar.open(),
            form: self.sidebar_views.sidebar.form(),
            drawer: self.sidebar_views.sidebar.drawer(now),
            sheet_lead: self
                .sidebar_views
                .sidebar
                .duo()
                .map_or(0.0, crate::shell::duo::Duo::sheet_lead),
            on_duo: self.sidebar_views.sidebar.duo().is_some(),
            dest,
            wordmark: self.sidebar_views.sidebar.wordmark(now),
            emit: self.sidebar_views.sidebar.emit(),
            footer: account.map(|account| {
                let emit = self.sidebar_views.sidebar.emit();
                crate::ui::chrome::account::trigger(
                    theme,
                    &crate::ui::chrome::account::Trigger {
                        account,
                        menu: self.sidebar_views.sidebar.menu(),
                        emit: Rc::new(move |event| {
                            emit(crate::frame::sidebar::Event::Account(event));
                        }),
                    },
                )
            }),
            search,
            tree,
        }
    }
}
