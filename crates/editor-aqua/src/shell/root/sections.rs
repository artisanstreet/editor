use super::{
    RootViews,
    activity::Activity,
    page::{Frame, PAGE, PanelSlot},
    thread_content,
};
use crate::core::Screen;
use crate::shell::application::BuildError;
use crate::shell::host::Shell;
use crate::shell::lost::{self, Standing};
use crate::shell::refresh::{Outcome, Section};
use crate::shell::thread_navigation::Refresh;
use crate::shell::view;
use crate::shell::wheel::keyed_node;
use aqua::UiApp;
use aqua::prelude::ObservedWindowState;
use aqua_ui::element::Element;
use std::rc::Rc;

pub(crate) const HEADER: &str = "artisan-page-header";

fn replace(ui: &mut UiApp, key: &'static str, element: Element, around: Section) -> Outcome {
    match ui.refresh_subtree(key, element) {
        Ok(true) => Outcome::Refreshed,
        Ok(false) => Outcome::Structural(around),
        Err(error) => {
            tracing::warn!(%error, key, "could not refresh a section in place");
            Outcome::Structural(around)
        }
    }
}

fn unbuilt(error: &BuildError, around: Section) -> Outcome {
    tracing::warn!(error = %diagnostics::chain(error), "could not build a section on its own");
    Outcome::Structural(around)
}

impl RootViews {
    pub(super) fn refresh_section(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
        section: Section,
    ) -> Outcome {
        let framed =
            shell.entry.workspace().is_some() && keyed_node(ui, crate::frame::view::PAGE).is_some();
        match section {
            Section::Workspace => {
                unreachable!("invariant: the window is rebuilt as a whole, not as a section")
            }
            Section::Settings if shell.entry.setup.visible() => {
                Outcome::Structural(Section::Workspace)
            }
            Section::Settings => self.refresh_settings(shell, ui, window),
            Section::Header if !framed => Outcome::Structural(Section::Workspace),
            Section::Dialogs => Outcome::Refreshed,
            Section::Cover => self.refresh_cover(shell, ui, window),
            Section::Page
            | Section::SidebarFrame
            | Section::Title
            | Section::Transcript
            | Section::Composer
            | Section::Navigator
            | Section::SidePanel
            | Section::Sidebar
            | Section::Palette
            | Section::Preview
                if !framed =>
            {
                Outcome::NotMounted
            }
            Section::Header => self.refresh_header(shell, ui, window),
            Section::Title => Self::refresh_title(shell, ui),
            Section::Page => self.refresh_page(shell, ui, window),
            Section::SidebarFrame => self.refresh_sidebar_frame(shell, ui, window),
            Section::Transcript => self.refresh_transcript(shell, ui, window),
            Section::Composer => self.refresh_composer(shell, ui, window),
            Section::Navigator => self.refresh_navigator(shell, ui),
            Section::SidePanel => self.refresh_side_panel(shell, ui, window),
            Section::Sidebar => self.refresh_sidebar(shell, ui, window),
            Section::Palette => self.refresh_palette(shell, ui),
            Section::Preview => self.refresh_preview(shell, ui, window),
        }
    }

    fn refresh_cover(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        let Some(built) = self.lost.built() else {
            return Outcome::NotMounted;
        };
        let Frame {
            viewport,
            theme,
            reduced,
            now,
            ..
        } = Frame::of(shell, ui, window);
        let phase = self.lost.advance(&shell.core, now, reduced);
        if phase.standing(now, reduced) != built {
            return Outcome::Structural(Section::Workspace);
        }
        let cover = self.lost.cover(
            &shell.core,
            &lost::Cover {
                theme: &theme,
                scale: crate::measure::narrow(window.scale_factor),
                now,
                reduced,
            },
        );
        let cover = match built {
            Standing::Uncovered => return Outcome::NotMounted,
            Standing::Alone => cover,
            Standing::Leaving | Standing::Returning => {
                if let Some(shown) = phase.workspace(now, reduced)
                    && let Some(body) = keyed_node(ui, lost::BODY)
                    && let Some(record) = ui.tree().get(body)
                {
                    let mut paint = record.paint().clone();
                    paint.opacity = Some(shown.opacity);
                    paint.transform = Some(lost::shrink(shown, viewport));
                    ui.tree_mut().set_paint(body, paint);
                }
                view::veil(cover)
            }
        };
        replace(ui, lost::COVER, cover, Section::Workspace)
    }

    fn refresh_page(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        if self.stale_workspace(shell) {
            return Outcome::Structural(Section::Workspace);
        }
        self.close_stale_menu(shell, ui);
        let frame = Frame::of(shell, ui, window);
        match self.page(shell, ui, &frame) {
            Ok(page) => replace(ui, PAGE, page, Section::Workspace),
            Err(error) => unbuilt(&error, Section::Workspace),
        }
    }

    fn refresh_header(
        &self,
        shell: &Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        let frame = Frame::of(shell, ui, window);
        match (self.header(shell, &frame), keyed_node(ui, HEADER).is_some()) {
            (Some(header), true) => {
                replace(ui, HEADER, header.with_key(HEADER), Section::Workspace)
            }
            (None, false) => Outcome::NotMounted,
            (Some(_), false) | (None, true) => Outcome::Structural(Section::Workspace),
        }
    }

    fn refresh_title(shell: &Shell, ui: &mut UiApp) -> Outcome {
        if shell.core.daemon_enabled() {
            return Outcome::NotMounted;
        }
        let Some(workspace) = shell.entry.workspace() else {
            return Outcome::NotMounted;
        };
        let sidebar = &workspace.sidebar;
        let host = sidebar.host.as_ref().and_then(|id| shell.core.host(id));
        let Some((id, thread)) = host
            .zip(sidebar.open.as_ref())
            .and_then(|(host, id)| Some((id, host.threads.get(id)?)))
        else {
            return Outcome::NotMounted;
        };
        let mut title = crate::frame::projects::title_of(thread.title.as_deref());
        workspace
            .titles
            .reveal(id, &mut title, shell.core.clock().now(), Self::reduced(ui));
        replace(
            ui,
            crate::frame::strip::TITLE,
            crate::frame::strip::title_text(title),
            Section::Header,
        )
    }

    fn refresh_side_panel(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        let frame = Frame::of(shell, ui, window);
        let panel = match self.side_panel(shell, ui, &frame) {
            Ok(panel) => panel,
            Err(error) => return unbuilt(&error, Section::Page),
        };
        match (self.panel_slot, panel) {
            (PanelSlot::Absent, None) => Outcome::NotMounted,
            (PanelSlot::Shown(shown), Some((key, panel))) if shown == key => {
                replace(ui, key, panel, Section::Page)
            }
            (PanelSlot::Absent | PanelSlot::Shown(_) | PanelSlot::UnderWarning, _) => {
                Outcome::Structural(Section::Page)
            }
        }
    }

    fn refresh_composer(
        &self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        let frame = Frame::of(shell, ui, window);
        let Some(workspace) = shell.entry.workspace_mut() else {
            return Outcome::NotMounted;
        };
        let composing = match shell.core.workspace_screen() {
            Screen::Thread { .. } => {
                workspace.conversation.agent.is_none()
                    && workspace.conversation.host_is_current(&shell.core)
            }
            Screen::NewThread { .. } => true,
            Screen::Home
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => false,
        };
        if !composing {
            return Outcome::NotMounted;
        }
        let card = workspace
            .composer_content(ui, &frame.theme, frame.reduced)
            .and_then(|(questionnaires, attachments)| {
                view::composer_card(
                    workspace,
                    &shell.core,
                    &frame.theme,
                    view::ComposerParts {
                        questionnaires,
                        attachments,
                        shift: 0.0,
                        measurement: Rc::clone(&self.composer_measurement),
                        above: None,
                    },
                )
            });
        match card {
            Ok(card) => replace(ui, view::COMPOSER_CARD, card, Section::Page),
            Err(error) => unbuilt(&error, Section::Page),
        }
    }

    fn refresh_navigator(&mut self, shell: &Shell, ui: &mut UiApp) -> Outcome {
        let (Some(workspace), Some(viewport)) =
            (shell.entry.workspace(), self.scroll.transcript_viewport)
        else {
            return Outcome::NotMounted;
        };
        match self.navigation_views.navigation.refresh(
            ui,
            &workspace.conversation,
            &shell.core,
            viewport,
            shell.core.clock().now(),
        ) {
            Ok(Refresh::InPlace) => Outcome::Refreshed,
            Ok(Refresh::Rebuild) => Outcome::Structural(Section::Page),
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not refresh turn navigator");
                Outcome::Structural(Section::Page)
            }
        }
    }

    fn refresh_settings(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        if shell.entry.workspace().is_none() || !matches!(shell.core.screen(), Screen::Settings(_))
        {
            return Outcome::NotMounted;
        }
        let viewport = Frame::of(shell, ui, window).viewport;
        self.prepare_settings(shell, viewport);
        Outcome::Refreshed
    }

    fn refresh_palette(&mut self, shell: &mut Shell, ui: &mut UiApp) -> Outcome {
        self.prepare_palette(shell, ui);
        if self.dialogs.palette_content.is_some() {
            Outcome::Refreshed
        } else {
            Outcome::NotMounted
        }
    }

    fn refresh_preview(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        if self.image_preview_stale(shell) {
            return Outcome::Structural(Section::Workspace);
        }
        let layer = self.image_preview_layer(
            &shell.preferences.theme(),
            window,
            crate::ui::backdrop::window_controls(ui),
            shell.core.clock().now(),
            Self::reduced(ui),
        );
        match (layer, keyed_node(ui, super::image_preview::LAYER).is_some()) {
            (Some(layer), true) => {
                replace(ui, super::image_preview::LAYER, layer, Section::Workspace)
            }
            (None, false) => Outcome::NotMounted,
            (Some(_), false) | (None, true) => Outcome::Structural(Section::Workspace),
        }
    }

    fn refresh_transcript(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        if !matches!(shell.core.workspace_screen(), Screen::Thread { .. }) {
            return Outcome::NotMounted;
        }
        if self.stale_workspace(shell) {
            return Outcome::Structural(Section::Workspace);
        }
        self.close_stale_menu(shell, ui);
        if !self.transcript_stands(shell, ui) {
            return Outcome::Structural(Section::Page);
        }
        let frame = Frame::of(shell, ui, window);
        let swift = shell.preferences.streaming == crate::ui::preferences::StreamingMode::Swift;
        let app_media = Self::app_media(shell, window);
        let width = self.card_width(&frame);
        let Some(workspace) = shell.entry.workspace_mut() else {
            return Outcome::NotMounted;
        };
        let element = match self.thread_content(
            workspace,
            &shell.core,
            ui,
            &frame.theme,
            app_media,
            thread_content::ContentPass {
                width,
                reduced_motion: frame.reduced,
                swift,
                now: frame.now,
                transcript_only: true,
            },
        ) {
            Ok(element) => element,
            Err(error) => return unbuilt(&error, Section::Page),
        };
        let announcer = crate::conversation::announce::announcer(
            &crate::conversation::announce::current(&workspace.conversation),
        );
        if let Err(error) =
            ui.refresh_subtree(crate::conversation::announce::ANNOUNCER_KEY, announcer)
        {
            tracing::warn!(%error, "could not refresh the reply announcement");
        }
        replace(ui, "conversation-transcript", element, Section::Page)
    }

    fn refresh_sidebar_frame(
        &self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        self.publish_sidebar_visibility(shell);
        if self.sidebar_covered(shell) {
            return Outcome::NotMounted;
        }
        let frame = Frame::of(shell, ui, window);
        let theme = &frame.theme;
        let tree = self.sidebar_tree(shell, &frame);
        let Some(workspace) = shell.entry.workspace() else {
            return Outcome::NotMounted;
        };
        let dest = crate::frame::search::Destinations::of(&shell.core);
        let (search, tree, overlay) = self.search_parts(workspace, theme, tree, dest, frame.now);
        let account = self.account_snapshot(shell);
        let model = self.sidebar_model(theme, search, tree, account.as_ref(), dest, frame.now);
        let (key, element) = match model.drawer {
            Some(progress) => (
                crate::frame::view::DRAWER,
                crate::frame::view::drawer_view(theme, model, progress),
            ),
            None => (
                crate::frame::view::SIDEBAR,
                crate::frame::view::sidebar_view(theme, model),
            ),
        };
        match replace(ui, key, element, Section::Workspace) {
            Outcome::Refreshed => replace(
                ui,
                crate::frame::search::OVERLAY,
                overlay,
                Section::Workspace,
            ),
            outcome @ (Outcome::NotMounted | Outcome::Structural(_)) => outcome,
        }
    }

    fn refresh_sidebar(
        &self,
        shell: &Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Outcome {
        if self.sidebar_covered(shell) {
            return Outcome::NotMounted;
        }
        let frame = Frame::of(shell, ui, window);
        let mounted = keyed_node(ui, crate::sidebar::view::ROOT_KEY).is_some();
        match (self.sidebar_tree(shell, &frame), mounted) {
            (Some(tree), true) => replace(
                ui,
                crate::sidebar::view::ROOT_KEY,
                tree,
                Section::SidebarFrame,
            ),
            (None, false) => Outcome::NotMounted,
            (Some(_), false) if !shell.core.sidebar_visible() => Outcome::NotMounted,
            (Some(_), false) | (None, true) => Outcome::Structural(Section::SidebarFrame),
        }
    }

    fn sidebar_covered(&self, shell: &Shell) -> bool {
        !matches!(self.dialogs.activity, Activity::Closed)
            || matches!(shell.core.screen(), Screen::Settings(_))
    }

    fn stale_workspace(&self, shell: &Shell) -> bool {
        self.image_preview_stale(shell)
            || shell
                .entry
                .workspace()
                .is_none_or(|workspace| self.workspace_key != Some(workspace.selections.key))
    }

    pub(super) fn close_stale_menu(&mut self, shell: &Shell, ui: &mut UiApp) {
        if self.menus.color_scope.as_ref().is_some_and(|scope| {
            !shell
                .entry
                .workspace()
                .is_some_and(|workspace| scope.current(&workspace.conversation, &shell.core))
        }) {
            self.menus.dispose(ui);
        }
    }

    fn transcript_stands(&self, shell: &Shell, ui: &UiApp) -> bool {
        let Some(workspace) = shell.entry.workspace() else {
            return false;
        };
        let conversation = &workspace.conversation;
        self.transcript
            .rows
            .as_ref()
            .is_some_and(|rows| rows.scope().current(conversation, &shell.core))
            && !conversation.rows.is_empty()
            && !conversation.is_landing()
            && conversation.host_is_current(&shell.core)
            && crate::shell::thread_navigation::latest_visible(
                conversation,
                &shell.core,
                workspace.composer.is_some(),
            ) == keyed_node(ui, "jump-latest").is_some()
            && self.navigation_views.transcript_landing == Some(conversation.is_landing())
    }
}
