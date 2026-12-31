use super::RootViews;
use crate::shell::host::Shell;
use crate::shell::refresh::Cause;
use aqua::prelude::AquaWindowId;
use aqua::{AppCtx, UiApp};

impl RootViews {
    pub(super) fn sync_navigation(
        &mut self,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        now: web_time::Instant,
    ) -> bool {
        let _tm = crate::shell::application::Tm::new("v.navigation");
        let lip = self.sidebar_views.seam.borrow().destination_in_sheet();
        let resized = self.navigation_views.navigation.fit(ui, lip);
        let frame = self.navigation_views.navigation.sync(ui, now);
        if resized || frame.changed || frame.animating {
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
        resized || frame.animating
    }

    pub(super) fn apply_navigation(&mut self, shell: &mut Shell, reduced: bool) -> bool {
        use crate::frame::sidebar::Command;
        let now = shell.core.clock().now();
        let mut outlined = false;
        let Some(workspace) = shell.entry.workspace_mut() else {
            return outlined;
        };
        let core = &mut shell.core;
        for command in self.sidebar_views.sidebar.take_commands() {
            match command {
                Command::Open(thread) if core.daemon_enabled() && thread.is_daemon() => {
                    if thread == artisan_api::ProjectId::scratch().conversation() {
                        if let Some(host) = core.active_host() {
                            self.dialogs.activity = super::activity::Activity::Requested(
                                host.id.clone(),
                                host.instance(),
                            );
                            self.noted.note(Cause::ActivityDialog, true);
                        }
                    } else {
                        workspace.settings.show_daemon_activity(core, &thread);
                    }
                }
                Command::Open(thread) => workspace.sidebar.open_thread(core, thread),
                Command::Marketplace => core.navigate(crate::core::Screen::Marketplace),
                Command::Computers => core.navigate(crate::core::Screen::Computers),
                Command::Usage => core.navigate(crate::core::Screen::Usage),
                Command::Settings => {
                    if !matches!(core.screen(), crate::core::Screen::Settings(_)) {
                        core.navigate(crate::core::Screen::Settings(
                            crate::core::SettingsPage::General,
                        ));
                    }
                }
                Command::Threads => {
                    core.close_settings();
                    self.sidebar_views.sidebar.show_list(now, reduced);
                    self.noted.note(Cause::SidebarForm, true);
                }
                Command::New if core.daemon_enabled() => core.navigate(crate::core::Screen::Home),
                Command::New => workspace.sidebar.new_thread(core, None),
                Command::Project(project) => workspace.sidebar.new_thread(core, Some(project)),
                Command::Agent(agent) => {
                    workspace.conversation.open_agent(core, agent);
                    self.noted.note(Cause::ConversationInvalidated, true);
                }
                Command::Outline => {
                    self.navigation_views.navigation.toggle(now, reduced);
                    outlined = true;
                }
                Command::OpenUrl(url) => {
                    if let Err(error) = crate::shell::open_url(&url) {
                        shell.failures.link(url, &error);
                        self.noted.note(Cause::ActionFailures, true);
                    }
                }
                Command::Settle {
                    host,
                    instance,
                    thread,
                    observed_seq,
                } => {
                    let unchanged = workspace.sidebar.host.as_ref() == Some(&host)
                        && core
                            .host_if_instance(&host, instance)
                            .and_then(|host| host.threads.get(&thread))
                            .is_some_and(|thread| thread.activity_seq == observed_seq);
                    if unchanged
                        && workspace
                            .sidebar
                            .lists
                            .inbox
                            .iter()
                            .any(|row| row.id == thread && row.settleable)
                    {
                        workspace.sidebar.settle(core, &thread, observed_seq);
                    }
                }
            }
        }
        if !self.sidebar_views.sidebar.refresh_due(now) {
            return outlined;
        }
        let open_project = workspace.sidebar.open.as_ref().and_then(|thread| {
            let host = core.host(workspace.sidebar.host.as_ref()?)?;
            Some(host.threads.get(thread)?.project_id.clone())
        });
        let Some(host) = workspace
            .sidebar
            .host
            .as_ref()
            .and_then(|id| core.host_mut(id))
        else {
            return outlined;
        };
        if let Some(project) = open_project {
            host.load_project_icon(&project);
            host.load_repository(&project, false);
        }
        outlined
    }
}
