use super::{ResizeKey, RootViews, overview_shown};
use crate::core::Screen;
use crate::shell::{
    application::BuildError, composer_glide::Route, host::Shell, layout, settings_frame, view,
};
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
        let settings_space = layout::SettingsSpace {
            window: layout::Size {
                height: viewport.height - duo.map_or(0.0, crate::shell::duo::Duo::sheet_lead),
                ..viewport
            },
            rail: duo
                .and_then(crate::shell::duo::Duo::list_width)
                .unwrap_or(layout::SETTINGS_RAIL_WIDTH),
        };
        shell.preferences.form = viewport.form();
        let window_theme = shell.preferences.theme();
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let now = shell.core.clock().now();
        self.sidebar_views.sidebar.fit(viewport, duo, now, reduced);
        let sidebar = &self.sidebar_views.sidebar;
        let visible = match sidebar.list_page() {
            crate::frame::control_bar::ListPage::Docked => sidebar.open() || sidebar.searching(),
            crate::frame::control_bar::ListPage::Shown => true,
            crate::frame::control_bar::ListPage::Hidden => false,
        };
        shell.core.set_sidebar_visible(visible);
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
        if self.menus.color_scope.as_ref().is_some_and(|scope| {
            !shell
                .entry
                .workspace()
                .is_some_and(|workspace| scope.current(&workspace.conversation, &shell.core))
        }) {
            self.menus.dispose(ui);
        }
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
        let app_media = Self::app_media(shell, window);
        let phase = self.lost.advance(&shell.core, now, reduced);
        let cover = crate::shell::lost::Cover {
            theme: &theme,
            scale: crate::measure::narrow(window.scale_factor),
            now,
            reduced,
        };
        let workspace = shell.entry.workspace_mut().ok_or(BuildError::NoWorkspace)?;
        if matches!(shell.core.screen(), Screen::Settings(_)) {
            workspace
                .settings
                .prepare_account_image(&shell.core, &app_media.image_assets);
            workspace
                .settings
                .prepare_browser_icons(&shell.core, &app_media.image_assets);
        }
        workspace.load_artwork(&app_media.image_assets, shell.preferences.artwork);
        let artwork = match shell.preferences.artwork {
            editor_core::DisplayedArtwork::None => None,
            editor_core::DisplayedArtwork::Shown(key) => workspace
                .settings
                .artwork_thumbnails
                .get(&key)
                .cloned()
                .map(|image| crate::frame::imprint::layer(key, image)),
        };
        if self.workspace_key != Some(workspace.selections.key) {
            self.release_workspace_views(ui);
            self.workspace_key = Some(workspace.selections.key);
        }
        self.dialogs.settings_pane_shown = self.dialogs.settings_pane.get();
        let Some(shown) = phase.workspace(now, reduced) else {
            self.dialogs.close_palette(ui);
            self.dialogs.settings_panel = Self::settings_panel(
                workspace,
                &shell.core,
                &shell.build,
                &window_theme,
                account.as_ref(),
                &self.dialogs,
                settings_space,
            );
            let key = workspace.selections.key;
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
        let screen = match shell.core.workspace_screen() {
            Screen::Settings(_) => Screen::Home,
            screen @ (Screen::Home
            | Screen::Thread { .. }
            | Screen::NewThread { .. }
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage) => screen.clone(),
        };
        aqua_core::checkpoint::reach();
        let card_width = self.sidebar_views.sidebar.sheet_width(viewport.width, now);
        self.resize_key = Some(ResizeKey::of(
            &screen,
            card_width,
            viewport,
            shell.core.daemon_enabled(),
        ));
        let lift = crate::conversation::view::composer_lift(card_width);
        let sent = workspace.take_sent_new_thread();
        let route = match &screen {
            Screen::NewThread { .. } => Route::NewThread(workspace.new_thread_posting()),
            Screen::Thread { thread, .. } => Route::Thread { thread, sent },
            Screen::Home
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => Route::Elsewhere,
        };
        self.navigation_views
            .composer_glide
            .follow(route, lift, now, reduced);
        let clearance = duo.map_or_else(crate::shell::duo::Clearance::default, |duo| {
            duo.stage_clearance(viewport.height)
        });
        let center = match &screen {
            Screen::Home => workspace.home_view(&shell.core, &theme, clearance),
            Screen::Marketplace => workspace.marketplace_view(&shell.core, &theme),
            Screen::Computers | Screen::RemoteDesktop { .. } => {
                let mut computers = || {
                    self.computers
                        .build(&shell.core, &theme, &app_media.image_assets, card_width)
                };
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.desktop
                        .page(&shell.core, &theme, card_width)
                        .unwrap_or_else(&mut computers)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    computers()
                }
            }
            Screen::Usage => workspace.usage_view(&shell.core, &theme, card_width),
            Screen::Thread { .. } => {
                workspace.conversation.sync_screen(&mut shell.core);
                if reduced {
                    workspace.conversation.skip_reveal();
                }
                if duo.is_some() {
                    self.hold_transcript_end(&workspace.conversation, ui, card_width);
                }
                if workspace.conversation.host_is_current(&shell.core) {
                    self.thread_content(
                        workspace,
                        &shell.core,
                        ui,
                        &theme,
                        app_media,
                        super::thread_content::ContentPass {
                            width: card_width,
                            reduced_motion: reduced,
                            swift: shell.preferences.streaming
                                == crate::ui::preferences::StreamingMode::Swift,
                            now,
                            transcript_only: false,
                        },
                    )?
                } else {
                    self.transcript.replace_rows(None);
                    view::centered_body(self.thread_loading.build(
                        &theme,
                        shell.core.clock(),
                        reduced,
                        "thread-waiting",
                    ))
                }
            }
            Screen::NewThread { host, .. } => {
                if shell.core.host(host).is_none() {
                    return Err(BuildError::HostGone { host: host.clone() });
                }
                let (questionnaires, attachments) =
                    workspace.composer_content(ui, &theme, reduced)?;
                view::new_conversation(
                    workspace,
                    &shell.core,
                    &theme,
                    view::ComposerParts {
                        questionnaires,
                        attachments,
                        mention_overlay: None,
                        thread_error: None,
                        shift: self.navigation_views.composer_glide.shift(now),
                        measurement: Rc::clone(&self.composer_measurement),
                        above: None,
                    },
                    (shell.core.daemon_enabled()
                        || self.navigation_views.composer_glide.launched())
                    .then_some(card_width),
                    clearance,
                )?
            }
            Screen::Settings(_) => {
                unreachable!("invariant: the Settings screen is drawn as Home behind its sheet")
            }
        };
        let center = match &screen {
            Screen::Thread { .. } => view::thread_workspace(center),
            Screen::Home
            | Screen::NewThread { .. }
            | Screen::Settings(_)
            | Screen::Marketplace
            | Screen::Computers
            | Screen::RemoteDesktop { .. }
            | Screen::Usage => center,
        };
        aqua_core::checkpoint::reach();
        if !matches!(screen, Screen::Thread { .. }) {
            self.transcript.replace_rows(None);
            self.transcript.stored.borrow_mut().drain_cleanup(ui);
            self.transcript.observations.clear();
            self.navigation_views.navigation.dispose();
            self.scroll.transcript_viewport = None;
            self.transcript.mounted_reveals.borrow_mut().rebind(None);
            self.transcript.row_cache.borrow_mut().rebind(None);
            workspace.markdown.borrow_mut().rebind(ui, None);
            workspace.conversation_selection.rebind(ui, None);
            drop(self.media_views.media.take());
            self.thread_loading.reset();
            self.scroll.smooth_scroll.cancel();
            self.scroll.scroll_request = None;
        }
        if let Some(palette) = &workspace.palette {
            if self.dialogs.palette.is_none() {
                self.dialogs.palette = Some(crate::shell::palette::view::PaletteView::new(
                    self.palette_emit(),
                ));
            }
            self.dialogs.palette_content = self
                .dialogs
                .palette
                .as_ref()
                .map(|view| view.content(palette, &theme, self.palette_emit()));
        } else {
            self.dialogs.close_palette(ui);
        }
        self.dialogs.settings_panel = Self::settings_panel(
            workspace,
            &shell.core,
            &shell.build,
            &window_theme,
            account.as_ref(),
            &self.dialogs,
            settings_space,
        );
        aqua_core::checkpoint::reach();
        let titlebar_scope = (!shell.core.daemon_enabled()
            && matches!(shell.core.screen(), Screen::Thread { .. }))
        .then(|| {
            crate::conversation::presentation::PresentationScope::capture(
                &workspace.conversation,
                &shell.core,
            )
        })
        .flatten();
        let warning = titlebar_scope.as_ref().and_then(|scope| {
            let host = shell.core.host_if_instance(&scope.host, scope.instance)?;
            if scope.agent.is_some() || host.thread_unavailable(&scope.thread).is_some() {
                return None;
            }
            let run = host.runs.get(&scope.thread)?;
            let warned = crate::shell::cache_banner::Warned {
                host: scope.host.clone(),
                thread: scope.thread.clone(),
                run: run.id.clone(),
            };
            let cache = if shell.core.settings().preferences().cache_warnings.on()
                && !self.cache_dismissals.hides(&warned)
            {
                crate::shell::cache_banner::warning(
                    &theme,
                    run,
                    shell.core.clock().timestamp(),
                    warned.clone(),
                    &self.cache_dismiss_requests,
                )
            } else {
                None
            };
            let due = host
                .threads
                .get(&scope.thread)
                .and_then(|thread| thread.parked_until);
            self.restart.view(&theme, warned, due, cache, ui, now)
        });
        self.context_reading = titlebar_scope.and_then(|scope| {
            let host = shell.core.host_if_instance(&scope.host, scope.instance)?;
            let subject =
                scope
                    .agent
                    .as_ref()
                    .map_or(crate::shell::context_meter::Subject::Thread, |id| {
                        crate::shell::context_meter::Subject::Agent(
                            workspace
                                .conversation
                                .view
                                .as_ref()
                                .and_then(|view| view.item(id))
                                .and_then(|item| {
                                    if let artisan_api::ItemKind::Agent {
                                        context_used: Some(context_used),
                                        model,
                                        ..
                                    } = &item.kind
                                    {
                                        Some((*context_used, model.clone()))
                                    } else {
                                        None
                                    }
                                }),
                        )
                    });
            crate::shell::context_meter::reading(host, &scope.thread, subject)
        });
        workspace
            .inspector
            .follow(&shell.core, &workspace.conversation, ui);
        let outline = self
            .navigation_views
            .navigation
            .chevron(shell.core.clock().now());
        let navigation = workspace
            .sidebar
            .host
            .as_ref()
            .and_then(|id| shell.core.host(id))
            .map(|host| {
                let open = workspace.sidebar.open.clone();
                let tabs = open
                    .as_ref()
                    .filter(|_| !shell.core.daemon_enabled())
                    .and_then(|id| {
                        let thread = host.threads.get(id)?;
                        let project = host.projects.get(&thread.project_id)?;
                        let mut title = crate::frame::projects::title_of(thread.title.as_deref());
                        workspace.titles.reveal(id, &mut title, now, reduced);
                        Some(crate::frame::strip::Tab {
                            id: id.clone(),
                            project: project.id.clone(),
                            trail: workspace
                                .conversation
                                .open
                                .as_ref()
                                .filter(|(shown, thread)| shown == &host.id && thread == id)
                                .map_or_default(|_| workspace.conversation.agent_trail()),
                            title,
                            location: (!project.id.is_scratch()).then(|| {
                                host.repository(&project.id)
                                    .and_then(|repository| repository.web_url.as_deref())
                                    .map_or_else(
                                        || project.name.clone(),
                                        crate::sidebar::list::qualified_label,
                                    )
                            }),
                            url: host
                                .repository(&project.id)
                                .and_then(|repository| repository.web_url.clone()),
                            mark: crate::ui::project_mark::Mark::of(
                                host,
                                &project.id,
                                theme.colors.mode,
                            ),
                            state: crate::sidebar::list::row_state(host, thread),
                            active: true,
                            outline,
                        })
                    })
                    .into_iter()
                    .collect::<Vec<_>>();
                let height =
                    crate::shell::wheel::viewport_height(ui, crate::sidebar::view::ROOT_KEY)
                        .unwrap_or_else(|| (viewport.height - 260.0).max(0.0));
                let tree = crate::frame::inbox::view(
                    &workspace.sidebar,
                    &workspace.titles,
                    &shell.core,
                    theme,
                    self.sidebar_views.sidebar.inbox(&shell.core, height, now),
                    reduced,
                    &self.tree_emit(workspace),
                );
                let strip = crate::frame::strip::strip(
                    &theme,
                    &tabs,
                    reduced,
                    &self.sidebar_views.sidebar.emit(),
                );
                (tree, strip)
            });
        let (tree, tabs) = match navigation {
            Some((tree, strip)) => (Some(tree), strip),
            None => (None, Vec::new()),
        };
        let form = self.sidebar_views.sidebar.form();
        let untitled = tabs.is_empty() && self.sidebar_views.sidebar.has_control_bar();
        let strip = (form.phone() && !self.sidebar_views.sidebar.has_control_bar())
            .then(|| crate::frame::view::menu_button(&theme, self.sidebar_views.sidebar.emit()))
            .into_iter()
            .chain(tabs)
            .collect();
        let dest = crate::frame::search::Destinations::of(&shell.core);
        let (search, tree, overlay) = self.search_parts(workspace, &theme, tree, dest, now);
        let panel_height = crate::frame::overview::panel_height(viewport.height, window.zoom);
        let overview = match (
            overview_shown(&screen, card_width, dest.daemon),
            workspace.side_panel,
        ) {
            (false, _) => None,
            (true, crate::shell::workspace::SidePanel::Overview) if dest.daemon => {
                crate::frame::overview::assistant(
                    &theme,
                    &shell.core,
                    (workspace.inspector.inspector(), &workspace.conversation),
                    &workspace.sidebar_emit(false),
                    &self.sidebar_views.sidebar.emit(),
                    panel_height,
                    shell.grooving,
                )
            }
            (true, crate::shell::workspace::SidePanel::Overview) => crate::frame::overview::card(
                &theme,
                &crate::frame::overview::Overview::of(
                    &shell.core,
                    workspace.inspector.inspector(),
                    self.context_reading.clone(),
                ),
                reduced,
                &workspace.inspector_emit(),
                &crate::frame::overview::OverviewPanel::in_window(
                    viewport.height,
                    window.zoom,
                    &self.scroll.overview_edges,
                ),
            ),
            (true, crate::shell::workspace::SidePanel::Inspector) => {
                let panel = workspace
                    .inspector_panel(&shell.core, ui, &theme, panel_height, reduced)
                    .map_err(BuildError::Inspector)?;
                Some(crate::frame::overview::panel(&theme, panel))
            }
        };
        aqua_core::checkpoint::reach();
        let (center, overview) = match warning {
            Some(card) => crate::frame::overview::with_warning(center, overview, card),
            None => (center, overview),
        };
        let image_preview = self.image_preview_layer(
            &theme,
            window,
            crate::ui::backdrop::window_controls(ui),
            now,
            reduced,
        );
        let body = {
            {
                let compact = if !dest.daemon && overview_shown(&screen, card_width, dest.daemon) {
                    Some(crate::frame::overview::toggle(
                        &theme,
                        workspace.side_panel,
                        Rc::clone(&self.side_panel_toggled),
                    ))
                } else if dest.daemon && overview.is_none() {
                    crate::frame::overview::compact_activity(
                        &theme,
                        &shell.core,
                        self.sidebar_views.sidebar.emit(),
                    )
                } else {
                    None
                };
                let titlebar = (!untitled || compact.is_some()).then(|| {
                    shell
                        .titlebar
                        .workspace(&theme, window, strip, compact, dest.daemon)
                });
                crate::frame::view::body(
                    &theme,
                    titlebar,
                    self.sidebar_model(&theme, search, tree, account.as_ref(), dest, now),
                    overlay,
                    vec![
                        Container::row()
                            .styles([aqua::style::Style::new()
                                .flex_grow(1.0)
                                .min_width(aqua::pct(0.0))
                                .min_height(aqua::pct(0.0))])
                            .child(
                                Container::column()
                                    .styles([aqua::style::Style::new()
                                        .flex_grow(1.0)
                                        .min_width(aqua::pct(0.0))])
                                    .child(center)
                                    .build(),
                            )
                            .children(overview)
                            .build(),
                    ],
                    crate::frame::seam::Seam {
                        motion: Rc::clone(&self.sidebar_views.seam),
                        clock: shell.core.clock().clone(),
                    },
                    artwork,
                    reduced,
                )
            }
        };
        let body = view::under_cover(
            body,
            crate::shell::lost::shrink(shown, viewport),
            shown.opacity,
            phase.covers().then(|| self.lost.cover(&shell.core, &cover)),
            !matches!(phase, crate::shell::lost::Phase::Away { .. }),
        );
        let root = view::workspace(
            workspace.selections.key,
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
            &workspace.sidebar_emit(false),
        ))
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

    fn mount_browser_pairing(&mut self, shell: &Shell, ui: &mut UiApp) {
        if let Some(workspace) = shell.entry.workspace()
            && matches!(shell.core.screen(), Screen::Settings(_))
        {
            self.dialogs.browser_pairing.mount(
                ui,
                &workspace.settings,
                &shell.core,
                &shell.preferences.theme(),
                &workspace.settings_emit(),
            );
        } else {
            self.dialogs.browser_pairing.dispose(ui);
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
            let Some(owner) = ui.find_debug_selector("workspace-root") else {
                self.dialogs.settings_panel = Some(panel);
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
        self.mount_browser_pairing(shell, ui);
        self.mount_palette(shell, ui);
        shell.failures.mount(ui, &shell.preferences.theme());
        if self.sync_image_preview(shell, ui, ctx, window) {
            crate::core::diagnostics::rebuild_stats::record_event("inv_preview");
            self.transcript.conversation_invalidated.set(true);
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
            self.transcript.conversation_invalidated.set(true);
            ctx.request_frame(window, aqua::prelude::FrameReason::EXPLICIT);
        }
    }
}
