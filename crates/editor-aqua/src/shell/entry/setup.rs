use super::{Core, Entry, Screen};
use crate::core::{HostId, account::LocalForge};
use crate::ui::text::{Editor, Mode};
use artisan_account::network::fleet::{DEFAULT_ENGINE, EXTRA, PROMPT, Preferences};
use artisan_api::{EngineCommand, EngineConfig, EngineId, InstallState, Permissions, SettingOwner};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
};

mod sweep;
mod view;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Workspace,
    Computer,
    Engines,
    Defaults,
    Provision,
    Account(EngineId),
    Project,
    Reveal,
}

#[derive(Clone, Copy)]
enum Action {
    Pair,
    Refresh,
    Toggle(EngineId),
    Prefer(EngineId),
    Permissions(Permissions),
    Show(Page),
    Install(EngineId),
    Publish,
    Open(bool),
}

pub(crate) struct Setup {
    pub(super) page: Page,
    preview_returning: Option<bool>,
    action: Rc<Cell<Option<Action>>>,
    name: Rc<RefCell<Editor>>,
    instructions: Rc<RefCell<Editor>>,
    selected: BTreeSet<EngineId>,
    preferred: Option<EngineId>,
    permissions: Permissions,
    start: Option<f64>,
    progress: f32,
    #[cfg(feature = "capture")]
    pub(crate) film_time: Option<f64>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            page: Page::Workspace,
            preview_returning: None,
            action: Rc::default(),
            name: Rc::new(RefCell::new(Editor::new("", Mode::SingleLine))),
            instructions: Rc::new(RefCell::new(Editor::new("", Mode::Prompt))),
            selected: BTreeSet::new(),
            preferred: None,
            permissions: Permissions::Auto,
            start: None,
            progress: 0.0,
            #[cfg(feature = "capture")]
            film_time: None,
        }
    }
}

impl Setup {
    pub(super) fn begin(core: &Core) -> Self {
        let mut setup = Self::default();
        if !cfg!(any(target_arch = "wasm32", feature = "qualification"))
            && !core.account().setup_complete()
        {
            setup.name.borrow_mut().set_text(core.device_name());
            setup.page = Page::Computer;
        }
        setup
    }

    pub(super) fn visible(&self) -> bool {
        !matches!(self.page, Page::Workspace | Page::Reveal)
    }

    fn preferences(&self, core: &Core) -> Preferences {
        let mut values = Preferences::default();
        for decl in artisan_api::SETTINGS {
            let value = match decl.owner {
                SettingOwner::Editor => core.settings().get(decl.key),
                SettingOwner::Forge => core.active_host().and_then(|host| host.setting(decl.key)),
            };
            if decl.key != "dark_mode" {
                values.record(
                    decl.key,
                    &value.cloned().unwrap_or_else(|| decl.default_value()),
                );
            }
        }
        values.record(
            "theme",
            &core.settings().preferences().theme.as_str().into(),
        );
        if let Some(host) = core.active_host() {
            if let Some(catalog) = host.skill_catalog() {
                values.remember_skills(catalog);
            }
            if let Ok(servers) = host.mcp_servers() {
                values.remember_servers(servers);
            }
        }
        for key in EXTRA {
            if let Some(value) = core.active_host().and_then(|host| host.setting(key)) {
                values.record(key, value);
            }
        }
        for engine in EngineId::ALL {
            values.record(
                engine.enabled_setting(),
                &self.selected.contains(&engine).into(),
            );
        }
        if let Some(engine) = self.preferred {
            let mut config = core
                .active_host()
                .and_then(|h| h.settings.default_engine_config())
                .filter(|c| c.engine == engine)
                .cloned()
                .unwrap_or_else(|| EngineConfig::new(engine));
            config.permissions = self.permissions;
            values.record(
                DEFAULT_ENGINE,
                &serde_json::to_value(config).expect("invariant: engine configuration serializes"),
            );
        }
        let instructions = self.instructions.borrow().text().to_owned();
        if !instructions.trim().is_empty() {
            values.record(PROMPT, &instructions.into());
        }
        values
    }

    pub(crate) fn tick(&mut self, now: f64, reduced: bool) -> bool {
        if self.page != Page::Reveal {
            return false;
        }
        #[cfg(feature = "capture")]
        let now = self.film_time.unwrap_or(now);
        let start = *self.start.get_or_insert(now);
        self.progress = (crate::measure::narrow((now - start).max(0.0)) / 1.18).min(1.0);
        if self.progress >= 1.0 || reduced {
            self.page = Page::Workspace;
        }
        true
    }

    pub(crate) fn revealing(&self) -> bool {
        self.page == Page::Reveal
    }

    #[cfg(feature = "capture")]
    pub(crate) fn preview(&mut self, page: Page, returning: bool) {
        self.preview_returning = Some(returning);
        self.page = page;
        self.name.borrow_mut().set_text("Studio");
        self.selected = BTreeSet::from([EngineId::Claude, EngineId::Codex, EngineId::OpenCode]);
        self.preferred = Some(EngineId::Codex);
    }
}

impl Entry {
    fn install_selected(&mut self, core: &mut Core, engine: EngineId) {
        use crate::settings::view::{ViewAction, dispatch};
        dispatch(
            &mut self.controller,
            core,
            ViewAction::EngineAction(engine, EngineCommand::Install {}),
        );
    }

    pub(super) fn local_setup(&mut self, core: &mut Core) -> bool {
        if self.setup.page != Page::Computer || self.setup.preview_returning.is_some() {
            return false;
        }
        let LocalForge::Enrolled { machine_id } = core.account().local_forge() else {
            return false;
        };
        let Some(fleet) = core.account().fleet() else {
            return false;
        };
        let id = HostId(machine_id);
        let Some(host) = core.host(&id).filter(|h| h.is_live()) else {
            return false;
        };
        let existing = fleet.revision > 0;
        if !existing && host.skill_catalog().is_none() && host.catalog_load().error.is_none() {
            core.host_mut(&id)
                .expect("invariant: enrolled host is live")
                .load_skill_catalog(false);
            return false;
        }
        if !existing && host.global_prompt.is_none() && host.prompt_load().error.is_none() {
            core.host_mut(&id)
                .expect("invariant: enrolled host is live")
                .load_prompt(false);
            return false;
        }
        let installed: BTreeSet<_> = EngineId::ALL
            .into_iter()
            .filter(|e| {
                host.engines
                    .get(e)
                    .is_some_and(|status| matches!(status.install, InstallState::Installed { .. }))
            })
            .collect();
        let selected: BTreeSet<_> = if existing {
            EngineId::ALL
                .into_iter()
                .filter(|&e| fleet.preferences.selected(e))
                .collect()
        } else {
            installed.clone()
        };
        let prior = host.settings.default_engine_config().cloned();
        let previous = host
            .global_prompt
            .as_ref()
            .map(|prompt| prompt.text.clone());
        if core.active_host().is_none_or(|h| h.id != id) {
            core.navigate(Screen::NewThread {
                host: id,
                project: None,
            });
        }
        self.setup.selected = selected;
        self.setup.preferred = prior
            .as_ref()
            .map(|c| c.engine)
            .filter(|e| self.setup.selected.contains(e))
            .or_else(|| self.setup.selected.first().copied());
        if let Some(config) = prior {
            self.setup.permissions = config.permissions;
        }
        if let Some(text) = previous {
            self.setup.instructions.borrow_mut().set_text(&text);
        }
        self.controller.sync(core);
        if existing {
            self.setup.page = Page::Provision;
            let selected = self.setup.selected.clone();
            for &engine in selected.difference(&installed) {
                if core
                    .active_host()
                    .and_then(|h| h.engines.get(&engine))
                    .is_some_and(|s| matches!(s.install, InstallState::Absent))
                {
                    self.install_selected(core, engine);
                }
            }
        } else if !installed.is_empty() && core.account().machines().len() > 1 {
            let prefs = self.setup.preferences(core);
            core.account_mut().publish_fleet(prefs, true);
            self.setup.page = Page::Provision;
        } else {
            self.setup.page = Page::Engines;
        }
        true
    }

    pub(super) fn setup_actions(&mut self, core: &mut Core) -> bool {
        if !self.setup.visible() {
            return false;
        }
        let Some(action) = self.setup.action.take() else {
            return false;
        };
        match action {
            Action::Pair => match core.account().local_forge() {
                LocalForge::Unenrolled | LocalForge::Revoked { .. } => {
                    let name = self.setup.name.borrow().text().to_owned();
                    core.account_mut().enroll_named(Some(name));
                }
                LocalForge::Claimed { .. } => core.account_mut().confirm_forge(),
                LocalForge::Unknown | LocalForge::Pending => {
                    core.account_mut().refresh_local_forge();
                }
                LocalForge::Enrolled { .. } => core.reconnect_now(),
                LocalForge::OtherAccount => core.account_mut().sign_out(),
            },
            Action::Refresh => core.account_mut().refresh_fleet(),
            Action::Toggle(engine) => {
                if !self.setup.selected.remove(&engine) {
                    self.setup.selected.insert(engine);
                }
                self.setup.preferred = self
                    .setup
                    .preferred
                    .filter(|e| self.setup.selected.contains(e))
                    .or_else(|| self.setup.selected.first().copied());
            }
            Action::Prefer(engine) => self.setup.preferred = Some(engine),
            Action::Permissions(value) => self.setup.permissions = value,
            Action::Show(page) => {
                self.controller.sync(core);
                if let Page::Account(engine) = page {
                    self.controller.engines.prepare(engine);
                }
                self.setup.page = page;
            }
            Action::Install(engine) => self.install_selected(core, engine),
            Action::Publish => {
                let preferences = self.setup.preferences(core);
                core.account_mut().publish_fleet(preferences, true);
                self.setup.page = Page::Provision;
                self.controller.sync(core);
                for engine in self.setup.selected.clone() {
                    if core
                        .active_host()
                        .and_then(|h| h.engines.get(&engine))
                        .is_none_or(|s| {
                            matches!(
                                s.install,
                                InstallState::Absent | InstallState::Failed { .. }
                            )
                        })
                    {
                        self.install_selected(core, engine);
                    }
                }
            }
            Action::Open(folder) => {
                if self.setup.page == Page::Project
                    && core
                        .account()
                        .fleet()
                        .is_some_and(|fleet| fleet.revision == 0)
                    && !core.account().publishing_fleet()
                {
                    self.setup.selected.clear();
                    self.setup.preferred = None;
                    let preferences = self.setup.preferences(core);
                    core.account_mut().publish_fleet(preferences, true);
                }
                core.account_mut().finish_setup();
                self.setup.page = Page::Reveal;
                if folder && let Some(workspace) = self.workspace_mut() {
                    workspace.sidebar.add_project(core);
                }
            }
        }
        true
    }
}
