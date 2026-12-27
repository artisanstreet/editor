use super::{RootViews, page::Frame};
use crate::core::Screen;
use crate::shell::refresh::Cause;
use crate::shell::{application::BuildError, host::Shell, layout, settings_frame, view};
use aqua::prelude::{AquaWindowId, ObservedWindowState};
use aqua::{AppCtx, UiApp};
use aqua_ui::element::{Container, Element};
use std::rc::Rc;

impl RootViews {
    #[expect(
        clippy::too_many_lines,
        reason = "one root build that assembles every screen region from the same frame state"
    )]
    pub(super) fn build_root(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Result<Element, BuildError> {
        let viewport = layout::Size {
            width: crate::measure::narrow(window.inner_size.width),
            height: crate::measure::narrow(window.inner_size.height),
        };
        let duo = shell.duo();
        shell.preferences.form = viewport.form();
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let now = shell.core.clock().now();
        self.sidebar_views.sidebar.fit(viewport, duo, now, reduced);
        self.publish_sidebar_visibility(shell);
        if let Some(duo) = duo {
            shell.preferences.form = if shell.entry.workspace().is_some() {
                duo.page_form(
                    viewport,
                    self.sidebar_views
                        .sidebar
                        .resting_sheet_width(viewport.width),
                )
            } else {
                duo.entry_form(viewport)
            };
        }
        let theme = shell.preferences.theme();
        let account = self.account(shell);
        if self.image_preview_stale(shell) {
            self.close_image_preview(ui, false);
        }
        self.close_stale_menu(shell, ui);
        if let Some(entry) = shell
            .entry
            .view(&shell.core, &theme, &shell.titlebar, window)
        {
            self.release_workspace_views(ui);
            self.thread_loading.reset();
            self.lost.reset();
            shell.failures.tear_down(ui);
            self.workspace_key = None;
            self.dialogs.settings_panel = None;
            return Ok(entry);
        }
        let phase = self.lost.advance(&shell.core, now, reduced);
        let standing = phase.standing(now, reduced);
        self.lost.build(standing);
        let cover = crate::shell::lost::Cover {
            theme: &theme,
            scale: crate::measure::narrow(window.scale_factor),
            now,
            reduced,
        };
        let images = shell.images().clone();
        let workspace = shell.entry.workspace_mut().ok_or(BuildError::NoWorkspace)?;
        workspace.load_artwork(&images, shell.preferences.artwork);
        let artwork = match shell.preferences.artwork {
            editor_core::DisplayedArtwork::None => None,
            editor_core::DisplayedArtwork::Shown(key) => workspace
                .settings
                .artwork_thumbnails
                .get(&key)
                .cloned()
                .map(|image| crate::frame::imprint::layer(key, image)),
        };
        let key = workspace.selections.key;
        if self.workspace_key != Some(key) {
            self.release_workspace_views(ui);
            self.workspace_key = Some(key);
        }
        self.prepare_settings(shell, viewport);
        let Some(shown) = phase.workspace(now, reduced) else {
            self.dialogs.close_palette(ui);
            let body = view::lost_screen(
                &theme,
                shell.titlebar.entry(&theme, window),
                self.lost.cover(&shell.core, &cover),
            );
            return Ok(view::workspace(
                key,
                &theme,
                view::WorkspaceElements {
                    body,
                    settings_dialog: None,
                    palette: None,
                    copy_menu: None,
                    image_preview: None,
                },
            ));
        };
        aqua_core::checkpoint::reach();
        let frame = Frame::of(shell, ui, window);
        let page = self.page(shell, ui, &frame)?;
        aqua_core::checkpoint::reach();
        self.prepare_palette(shell, ui);
        let titlebar = self
            .header(shell, &frame)
            .map(|header| header.with_key(super::sections::HEADER));
        let tree = self.sidebar_tree(shell, &frame);
        let workspace = shell.entry.workspace().ok_or(BuildError::NoWorkspace)?;
        let dest = crate::frame::search::Destinations::of(&shell.core);
        let (search, tree, overlay) = self.search_parts(workspace, &theme, tree, dest, now);
        let sidebar = self.sidebar_model(&theme, search, tree, account.as_ref(), dest, now);
        let image_preview = self.image_preview_layer(
            &theme,
            window,
            crate::ui::backdrop::window_controls(ui),
            now,
            reduced,
        );
        let body = crate::frame::view::body(
            &theme,
            titlebar,
            sidebar,
            overlay,
            vec![page],
            crate::frame::seam::Seam {
                motion: Rc::clone(&self.sidebar_views.seam),
                clock: shell.core.clock().clone(),
            },
            artwork,
            reduced,
        );
        let body = view::under_cover(
            body,
            crate::shell::lost::shrink(shown, viewport),
            shown.opacity,
            standing,
            || self.lost.cover(&shell.core, &cover),
        );
        let root = view::workspace(
            key,
            &theme,
            view::WorkspaceElements {
                body,
                settings_dialog: None,
                palette: None,
                copy_menu: None,
                image_preview,
            },
        );
        Ok(crate::sidebar::view::thread_drag(
            &workspace.sidebar,
            root,
            &workspace.sidebar_emit(),
        ))
    }

    pub(super) fn publish_sidebar_visibility(&self, shell: &mut Shell) {
        let sidebar = &self.sidebar_views.sidebar;
        let visible = match sidebar.list_page() {
            crate::frame::control_bar::ListPage::Docked => sidebar.open() || sidebar.searching(),
            crate::frame::control_bar::ListPage::Shown => true,
            crate::frame::control_bar::ListPage::Hidden => false,
        };
        shell.core.set_sidebar_visible(visible);
    }

    pub(super) fn prepare_palette(&mut self, shell: &Shell, ui: &mut UiApp) {
        let Some(palette) = shell
            .entry
            .workspace()
            .and_then(|workspace| workspace.palette.as_ref())
        else {
            self.dialogs.close_palette(ui);
            return;
        };
        if self.dialogs.palette.is_none() {
            self.dialogs.palette = Some(crate::shell::palette::view::PaletteView::new(
                self.palette_emit(),
            ));
        }
        self.dialogs.palette_content = self
            .dialogs
            .palette
            .as_ref()
            .map(|view| view.content(palette, &shell.preferences.theme(), self.palette_emit()));
    }

    pub(super) fn prepare_settings(&mut self, shell: &mut Shell, viewport: layout::Size) {
        self.dialogs.settings_pane_shown = self.dialogs.settings_pane.get();
        if !matches!(shell.core.screen(), Screen::Settings(_)) {
            self.dialogs.settings_panel = None;
            return;
        }
        let account = self.account(shell);
        let images = shell.images().clone();
        let duo = shell.duo();
        let theme = crate::ui::preferences::Preferences {
            form: viewport.form(),
            ..shell.preferences
        }
        .theme();
        let Some(workspace) = shell.entry.workspace_mut() else {
            self.dialogs.settings_panel = None;
            return;
        };
        workspace
            .settings
            .prepare_account_image(&shell.core, &images);
        workspace
            .settings
            .prepare_browser_icons(&shell.core, &images);
        workspace.load_artwork(&images, shell.preferences.artwork);
        self.dialogs.settings_panel = Self::settings_panel(
            workspace,
            &shell.core,
            &shell.build,
            &theme,
            account.as_ref(),
            &self.dialogs,
            layout::SettingsSpace {
                window: layout::Size {
                    height: viewport.height - duo.map_or(0.0, crate::shell::duo::Duo::sheet_lead),
                    ..viewport
                },
                rail: duo
                    .and_then(crate::shell::duo::Duo::list_width)
                    .unwrap_or(layout::SETTINGS_RAIL_WIDTH),
            },
        );
    }

    fn settings_panel(
        workspace: &crate::shell::workspace::Workspace,
        core: &crate::core::Core,
        build: &crate::settings::about::BuildInfo,
        theme: &crate::ui::theme::ArtisanTheme,
        account: Option<&crate::ui::chrome::account::Account>,
        dialogs: &super::owners::DialogHosts,
        space: layout::SettingsSpace,
    ) -> Option<Element> {
        let settings_open = matches!(core.screen(), Screen::Settings(_));
        let facing = &dialogs.settings_pane;
        settings_open.then(|| {
            let page = workspace.settings_view(core, theme, build, account);
            let narrow = theme.form == crate::ui::form::Form::Narrow;
            let (results, page) = if narrow && facing.get() == settings_frame::Pane::List {
                (
                    workspace.settings.searching().then_some(page),
                    Container::new().build(),
                )
            } else {
                (None, page)
            };
            let chosen = Rc::clone(facing);
            let Screen::Settings(current) = core.screen() else {
                unreachable!("invariant: settings panel requires a Settings screen");
            };
            let nav = workspace.settings_sidebar_view(
                core,
                theme,
                *current,
                crate::shell::workspace::SettingsList {
                    results,
                    chosen: Rc::new(move || chosen.set(settings_frame::Pane::Page)),
                },
            );
            let account_name = core.account().profile().and_then(|profile| {
                let name = profile.display_name.trim();
                (!name.is_empty()).then(|| name.to_owned())
            });
            let browse = Rc::clone(facing);
            let heading = if workspace.settings.searching() {
                "Search"
            } else {
                current.label()
            };
            let title = if narrow {
                settings_frame::browse_title(theme, heading, move || {
                    browse.set(settings_frame::Pane::List);
                })
            } else {
                settings_frame::settings_title(theme, heading, account_name.as_deref(), account)
            };
            let dismissed = Rc::clone(&dialogs.settings_dismissed);
            let dismiss: Rc<dyn Fn()> = Rc::new(move || dismissed.set(true));
            settings_frame::settings_panel_with_title(
                theme,
                space,
                facing.get(),
                nav,
                page,
                title,
                &dismiss,
            )
        })
    }

    fn mount_settings_dialogs(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        if let Some(workspace) = shell.entry.workspace()
            && matches!(shell.core.screen(), Screen::Settings(_))
        {
            let theme = shell.preferences.theme();
            let emit = workspace.settings_emit();
            self.dialogs
                .browser_pairing
                .mount(ui, &workspace.settings, &shell.core, &theme, &emit);
            let form = self.dialogs.settings_form.mount(
                ui,
                &workspace.settings,
                &shell.core,
                &theme,
                &emit,
            );
            if form == crate::settings::form_dialog::Mounting::AwaitingSettings {
                self.noted.note(Cause::SettingsState, true);
                ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
            }
        } else {
            self.dialogs.browser_pairing.dispose(ui);
            self.dialogs.settings_form.dispose(ui);
        }
    }

    pub(super) fn after_mount(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        if shell.entry.workspace().is_some_and(|workspace| {
            workspace.conversation.is_landing()
                && workspace
                    .conversation
                    .view
                    .as_ref()
                    .is_some_and(|view| view.viewport.state().is_following())
        }) {
            crate::conversation::scroll::enter_tail(ui);
        }
        self.sync_account_menu(shell, ui, ctx, window);
        self.sync_sign_in(shell, ui, ctx, window);
        if self.sidebar_views.sidebar.take_search_focus() {
            ui.focus_key(crate::frame::search::QUERY);
        }
        self.dialogs
            .source_dialogs
            .retain(|export| Self::source_export_is_current(shell, export));
        self.bind_row_sources(ui, ctx, window);
        self.dialogs.activity.mount(shell, ui);
        (|| {
            if !matches!(shell.core.screen(), Screen::Settings(_))
                || shell.entry.workspace().is_none()
            {
                self.dialogs.settings_panel = None;
                self.dialogs.settings_dismissed.set(false);
                self.dialogs.settings_pane.set(settings_frame::Pane::Page);
                if let Some(dialog) = self.dialogs.settings.take() {
                    dialog.dispose(ui);
                }
                return;
            }
            let Some(panel) = self.dialogs.settings_panel.take() else {
                return;
            };
            let controls = self.settings_companion(shell, ui.viewport().h);
            if let Some(dialog) = &self.dialogs.settings {
                if dialog.is_open(ui) {
                    dialog.set_theme(shell.preferences.theme());
                    if let Err(error) = dialog.refresh_beside(ui, panel, controls) {
                        tracing::warn!(error = %diagnostics::chain(&error), "could not refresh settings dialog");
                    }
                    return;
                }
                self.dialogs.settings = None;
            }
            let Some(owner) = ui
                .find_debug_selector("workspace-root")
                .filter(|owner| ui.tree().rect(*owner).is_some())
            else {
                self.dialogs.settings_panel = Some(panel);
                self.noted.note(Cause::SettingsState, true);
                ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
                return;
            };
            let dismissed = Rc::clone(&self.dialogs.settings_dismissed);
            let dialog = settings_frame::panel_dialog(
                &shell.preferences.theme(),
                panel,
                Rc::new(move || dismissed.set(true)),
            )
            .companion(controls);
            match crate::ui::dialog::DialogHost::open(ui, owner, dialog) {
                Ok(dialog) => self.dialogs.settings = Some(dialog),
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not open settings dialog");
                }
            }
        })();
        self.mount_settings_dialogs(shell, ui, ctx, window);
        self.mount_palette(shell, ui);
        shell.failures.mount(ui, &shell.preferences.theme());
        if self.sync_image_preview(shell, ui, ctx, window) {
            crate::core::diagnostics::rebuild_stats::record_event("inv_preview");
            self.noted.note(Cause::ImagePreview, true);
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
        {
            let _tm = crate::shell::application::Tm::new("input.views.context");
            self.sync_context(shell, ui, ctx, window);
        }
        let navigation_changed = {
            let _tm = crate::shell::application::Tm::new("input.views.navigation");
            self.sync_navigation(ui, ctx, window, shell.core.clock().now())
        };
        if navigation_changed {
            crate::core::diagnostics::rebuild_stats::record_event("inv_nav_fc");
            self.navigation_views.navigation_invalidated.set(true);
        }
        if self.sync_sidebar(shell, ui, ctx, window) {
            crate::core::diagnostics::rebuild_stats::record_event("inv_sidebar_a");
            self.noted.note(Cause::SidebarActions, true);
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
    }
}
