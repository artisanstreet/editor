use super::{ResizeKey, RootViews, overview_shown};
use crate::conversation::presentation::PresentationScope;
use crate::core::Screen;
use crate::shell::{application::BuildError, composer_glide::Route, host::Shell, layout, view};
use crate::ui::theme::ArtisanTheme;
use aqua::UiApp;
use aqua::prelude::ObservedWindowState;
use aqua_ui::element::{Container, Element};
use std::rc::Rc;

pub(super) const PAGE: &str = "artisan-page-content";

pub(super) struct Frame<'a> {
    pub(super) window: &'a ObservedWindowState,
    pub(super) viewport: layout::Size,
    pub(super) theme: ArtisanTheme,
    pub(super) reduced: bool,
    pub(super) now: web_time::Instant,
}

impl<'a> Frame<'a> {
    pub(super) fn of(shell: &Shell, ui: &UiApp, window: &'a ObservedWindowState) -> Self {
        Self {
            window,
            viewport: layout::Size {
                width: crate::measure::narrow(window.inner_size.width),
                height: crate::measure::narrow(window.inner_size.height),
            },
            theme: shell.preferences.theme(),
            reduced: RootViews::reduced(ui),
            now: shell.core.clock().now(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PanelSlot {
    #[default]
    Absent,
    Shown(&'static str),
    UnderWarning,
}

fn thread_scope(
    workspace: &crate::shell::workspace::Workspace,
    core: &crate::core::Core,
) -> Option<PresentationScope> {
    (!core.daemon_enabled() && matches!(core.screen(), Screen::Thread { .. }))
        .then(|| PresentationScope::capture(&workspace.conversation, core))
        .flatten()
}

fn project_location(host: &crate::core::HostData, project: &artisan_api::Project) -> String {
    host.repository(&project.id)
        .and_then(|repository| repository.web_url.as_deref())
        .map_or_else(
            || project.name.clone(),
            crate::sidebar::list::qualified_label,
        )
}

impl RootViews {
    pub(super) fn card_width(&self, frame: &Frame<'_>) -> f32 {
        self.sidebar_views
            .sidebar
            .sheet_width(frame.viewport.width, frame.now)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one page build that assembles its center, warning and side panel from the same state"
    )]
    pub(super) fn page(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        frame: &Frame<'_>,
    ) -> Result<Element, BuildError> {
        let Frame {
            window,
            viewport,
            ref theme,
            reduced,
            now,
        } = *frame;
        let duo = shell.duo();
        let app_media = Self::app_media(shell, window);
        let workspace = shell.entry.workspace_mut().ok_or(BuildError::NoWorkspace)?;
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
        let card_width = self.card_width(frame);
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
            Screen::Home => workspace.home_view(&shell.core, theme, clearance),
            Screen::Marketplace => workspace.marketplace_view(&shell.core, theme),
            Screen::Computers | Screen::RemoteDesktop { .. } => {
                let mut computers = || {
                    self.computers
                        .build(&shell.core, theme, &app_media.image_assets, card_width)
                };
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.desktop
                        .page(&shell.core, theme, card_width)
                        .unwrap_or_else(&mut computers)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    computers()
                }
            }
            Screen::Usage => workspace.usage_view(&shell.core, theme, card_width),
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
                        theme,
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
                        theme,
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
                    workspace.composer_content(ui, theme, reduced)?;
                view::new_conversation(
                    workspace,
                    &shell.core,
                    theme,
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
        let warning = thread_scope(workspace, &shell.core).and_then(|scope| {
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
                    theme,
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
            self.restart.view(theme, warned, due, cache, ui, now)
        });
        let panel = self.side_panel(shell, ui, frame)?;
        aqua_core::checkpoint::reach();
        self.panel_slot = match (&panel, &warning) {
            (None, _) => PanelSlot::Absent,
            (Some((key, _)), None) => PanelSlot::Shown(key),
            (Some(_), Some(_)) => PanelSlot::UnderWarning,
        };
        let overview = panel.map(|(_, panel)| panel);
        let (center, overview) = match warning {
            Some(card) => crate::frame::overview::with_warning(center, overview, card),
            None => (center, overview),
        };
        Ok(Container::row()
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
            .build()
            .with_key(PAGE))
    }

    pub(super) fn side_panel(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        frame: &Frame<'_>,
    ) -> Result<Option<(&'static str, Element)>, BuildError> {
        let theme = &frame.theme;
        let reduced = frame.reduced;
        let panel_height =
            crate::frame::overview::panel_height(frame.viewport.height, frame.window.zoom);
        let workspace = shell.entry.workspace_mut().ok_or(BuildError::NoWorkspace)?;
        self.context_reading = thread_scope(workspace, &shell.core).and_then(|scope| {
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
        let daemon = shell.core.daemon_enabled();
        Ok(
            match (
                overview_shown(
                    shell.core.workspace_screen(),
                    self.card_width(frame),
                    daemon,
                ),
                workspace.side_panel,
            ) {
                (false, _) => None,
                (true, crate::shell::workspace::SidePanel::Overview) if daemon => {
                    crate::frame::overview::assistant(
                        theme,
                        &shell.core,
                        (workspace.inspector.inspector(), &workspace.conversation),
                        &workspace.sidebar_emit(),
                        &self.sidebar_views.sidebar.emit(),
                        panel_height,
                        shell.grooving,
                    )
                    .map(|card| (crate::frame::overview::ASSISTANT, card))
                }
                (true, crate::shell::workspace::SidePanel::Overview) => {
                    crate::frame::overview::card(
                        theme,
                        &crate::frame::overview::Overview::of(
                            &shell.core,
                            workspace.inspector.inspector(),
                            self.context_reading.clone(),
                        ),
                        reduced,
                        &workspace.inspector_emit(),
                        &crate::frame::overview::OverviewPanel::in_window(
                            frame.viewport.height,
                            frame.window.zoom,
                            &self.scroll.overview_edges,
                        ),
                    )
                    .map(|card| (crate::frame::overview::OVERVIEW, card))
                }
                (true, crate::shell::workspace::SidePanel::Inspector) => {
                    let panel = workspace
                        .inspector_panel(&shell.core, ui, theme, panel_height, reduced)
                        .map_err(BuildError::Inspector)?;
                    Some((
                        crate::frame::overview::INSPECTOR,
                        crate::frame::overview::panel(theme, panel),
                    ))
                }
            },
        )
    }

    pub(super) fn header(&self, shell: &Shell, frame: &Frame<'_>) -> Option<Element> {
        let Frame {
            window,
            ref theme,
            reduced,
            now,
            ..
        } = *frame;
        let workspace = shell.entry.workspace()?;
        let daemon = shell.core.daemon_enabled();
        let outline = self
            .navigation_views
            .navigation
            .chevron(shell.core.clock().now());
        let tabs = workspace
            .sidebar
            .host
            .as_ref()
            .and_then(|id| shell.core.host(id))
            .map_or_default(|host| {
                let open = workspace.sidebar.open.clone();
                open.as_ref()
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
                            location: (!project.id.is_scratch())
                                .then(|| project_location(host, project)),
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
                    .collect::<Vec<_>>()
            });
        let form = self.sidebar_views.sidebar.form();
        let untitled = tabs.is_empty() && self.sidebar_views.sidebar.has_control_bar();
        let strip = (form.phone() && !self.sidebar_views.sidebar.has_control_bar())
            .then(|| crate::frame::view::menu_button(theme, self.sidebar_views.sidebar.emit()))
            .into_iter()
            .chain(crate::frame::strip::strip(
                theme,
                &tabs,
                reduced,
                &self.sidebar_views.sidebar.emit(),
            ))
            .collect();
        let compact = if daemon {
            (self.panel_slot == PanelSlot::Absent)
                .then(|| {
                    crate::frame::overview::compact_activity(
                        theme,
                        &shell.core,
                        self.sidebar_views.sidebar.emit(),
                    )
                })
                .flatten()
        } else {
            overview_shown(
                shell.core.workspace_screen(),
                self.card_width(frame),
                daemon,
            )
            .then(|| {
                crate::frame::overview::toggle(
                    theme,
                    workspace.side_panel,
                    Rc::clone(&self.side_panel_toggled),
                )
            })
        };
        (!untitled || compact.is_some()).then(|| {
            shell
                .titlebar
                .workspace(theme, window, strip, compact, daemon)
        })
    }

    pub(super) fn sidebar_tree(&self, shell: &Shell, frame: &Frame<'_>) -> Option<Element> {
        let workspace = shell.entry.workspace()?;
        shell.core.host(workspace.sidebar.host.as_ref()?)?;
        Some(crate::frame::inbox::view(
            &workspace.sidebar,
            &workspace.titles,
            &shell.core,
            frame.theme,
            self.sidebar_views.sidebar.inbox(&shell.core, frame.now),
            frame.reduced,
            &self.tree_emit(workspace),
        ))
    }
}
