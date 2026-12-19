use super::{Entry, Page, save::Progress};
use crate::core::{Core, HostId, LocalForge, Problem, Screen};
use crate::shell::entry::setup::Wake;
use aqua::Instant;
use artisan_api::{EngineId, InstallState};
use std::{collections::BTreeSet, time::Duration};

const QUIET: Duration = Duration::from_millis(700);
const STUCK: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Enrollment {
    #[default]
    Waiting,
    Claiming,
    Confirming,
}

impl Enrollment {
    pub(super) fn automatic(self, forge: &LocalForge) -> bool {
        matches!(
            (self, forge),
            (Self::Waiting, LocalForge::Unenrolled) | (Self::Claiming, LocalForge::Claimed { .. })
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Patience {
    Fresh,
    Since { start: Instant, stage: Stage },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Quiet,
    Waiting,
    Stuck,
}

impl Patience {
    pub(super) fn wait(self, now: Instant) -> Self {
        let start = match self {
            Self::Fresh => now,
            Self::Since { start, .. } => start,
        };
        let elapsed = now.saturating_duration_since(start);
        let stage = if elapsed >= STUCK {
            Stage::Stuck
        } else if elapsed >= QUIET {
            Stage::Waiting
        } else {
            Stage::Quiet
        };
        Self::Since { start, stage }
    }

    pub(super) const fn stage(self) -> Stage {
        match self {
            Self::Fresh => Stage::Quiet,
            Self::Since { stage, .. } => stage,
        }
    }

    pub(super) fn wake(self, now: Instant) -> Option<Wake> {
        let Self::Since { start, stage } = self else {
            return None;
        };
        let until = match stage {
            Stage::Quiet => QUIET,
            Stage::Waiting => STUCK,
            Stage::Stuck => return None,
        };
        Some(Wake::After(
            until.saturating_sub(now.saturating_duration_since(start)),
        ))
    }
}

pub(super) enum Standing<'a> {
    Quiet,
    Waiting,
    Stuck,
    Problem(&'a Problem),
    Unconfirmed,
    Removed,
    Elsewhere,
    Claimed,
}

impl Entry {
    pub(super) fn standing<'a>(&'a self, core: &'a Core) -> Standing<'a> {
        let account = core.account();
        let failed = match &self.setup.save {
            Progress::Failed(problem) => Some(problem),
            Progress::Idle | Progress::Applying { .. } => None,
        };
        if let Some(problem) = failed
            .or_else(|| account.last_error())
            .or(self.setup.loading_problem.as_ref())
            .or_else(|| {
                account
                    .fleet_error()
                    .filter(|_| !account.is_local() && account.fleet().is_none())
            })
        {
            return Standing::Problem(problem);
        }
        if !account.is_local() && !account.pairing() && self.setup.enrollment == Enrollment::Waiting
        {
            match account.local_forge() {
                LocalForge::Claimed { .. } => return Standing::Unconfirmed,
                LocalForge::Revoked { .. } => return Standing::Removed,
                LocalForge::OtherAccount => return Standing::Claimed,
                LocalForge::Pending => return Standing::Elsewhere,
                LocalForge::Unknown | LocalForge::Unenrolled | LocalForge::Enrolled { .. } => {}
            }
        }
        match self.setup.patience.stage() {
            Stage::Quiet => Standing::Quiet,
            Stage::Waiting => Standing::Waiting,
            Stage::Stuck => Standing::Stuck,
        }
    }

    pub(super) fn pair(&mut self, core: &mut Core) {
        self.setup.patience = Patience::Fresh;
        if matches!(self.setup.save, Progress::Failed(_)) {
            self.setup.save = Progress::Idle;
            self.prepare_computer(core);
            return;
        }
        if self.setup.loading_problem.take().is_some() {
            let local = if core.account().is_local() {
                Some(HostId::local())
            } else if let LocalForge::Enrolled { machine_id } = core.account().local_forge() {
                Some(HostId(machine_id))
            } else {
                None
            };
            if let Some(host) = local.and_then(|id| core.host_mut(&id)) {
                if host.prompt_load().error.is_some() {
                    host.load_prompt(true);
                }
                if host.catalog_load().error.is_some() {
                    host.load_skill_catalog(true);
                }
            }
        }
        if core.account().is_local() {
            core.connect_machine(&HostId::local().0);
            return;
        }
        if core.account().fleet().is_none() && core.account().fleet_error().is_some() {
            core.account_mut().refresh_fleet();
        }
        match core.account().local_forge() {
            LocalForge::Unenrolled | LocalForge::Revoked { .. } => {
                self.setup.enrollment = Enrollment::Claiming;
                let name = core.device_name().to_owned();
                core.account_mut().enroll_named(Some(name));
            }
            LocalForge::Claimed { .. } => {
                self.setup.enrollment = Enrollment::Confirming;
                core.account_mut().confirm_forge();
            }
            LocalForge::Unknown | LocalForge::Pending => core.account_mut().refresh_local_forge(),
            LocalForge::Enrolled { machine_id } => core.connect_machine(&machine_id),
            LocalForge::OtherAccount => core.account_mut().sign_out(),
        }
    }

    pub(in crate::shell::entry) fn local_setup(&mut self, core: &mut Core) -> bool {
        if self.setup.previewing {
            return false;
        }
        match (&self.setup.save, self.setup.page) {
            (Progress::Applying { .. }, _) => self.poll_save(core),
            (Progress::Idle, Page::Connecting) => self.prepare_computer(core),
            (Progress::Idle, Page::Accounts) if !self.setup.awaits_sign_in(core) => {
                self.finish_setup(core);
                true
            }
            (Progress::Idle | Progress::Failed(_), _) => false,
        }
    }

    fn prepare_computer(&mut self, core: &mut Core) -> bool {
        if core.account().is_local() {
            if core.account().setup_complete() {
                if core
                    .active_host()
                    .is_some_and(crate::core::HostData::is_live)
                {
                    self.show_setup(core, Page::Workspace);
                    return true;
                }
                return false;
            }
            return self.read_workspace(core, HostId::local(), false);
        }
        if core.account().pairing() {
            return false;
        }
        let forge = core.account().local_forge();
        if self.setup.enrollment.automatic(&forge)
            && core.account().last_error().is_none()
            && matches!(
                core.account().phase(),
                crate::core::AccountPhase::Authenticated { verified: true, .. }
            )
        {
            self.pair(core);
            return true;
        }
        match forge {
            LocalForge::Enrolled { machine_id } => {
                let Some(fleet) = core.account().fleet() else {
                    return false;
                };
                self.read_workspace(core, HostId(machine_id), fleet.preferences.setup_complete())
            }
            LocalForge::Unknown
            | LocalForge::Claimed { .. }
            | LocalForge::Unenrolled
            | LocalForge::Pending
            | LocalForge::Revoked { .. }
            | LocalForge::OtherAccount => false,
        }
    }

    fn read_workspace(&mut self, core: &mut Core, id: HostId, restore: bool) -> bool {
        let Some(host) = core.host(&id).filter(|host| host.is_live()) else {
            return false;
        };
        let need_skills = !restore && !core.account().is_local() && host.skill_catalog().is_none();
        let need_prompt = !restore && host.global_prompt.is_none();
        if let Some(error) = host
            .prompt_load()
            .error
            .as_ref()
            .filter(|_| need_prompt)
            .or_else(|| host.catalog_load().error.as_ref().filter(|_| need_skills))
        {
            let first = self.setup.loading_problem.is_none();
            self.setup.loading_problem = Some(error.clone());
            return first;
        }
        if need_skills || need_prompt {
            let host = core
                .host_mut(&id)
                .expect("invariant: the local Forge is live");
            if need_skills {
                host.load_skill_catalog(false);
            }
            if need_prompt {
                host.load_prompt(false);
            }
            return false;
        }
        let installed: BTreeSet<_> = EngineId::ALL
            .into_iter()
            .filter(|engine| {
                host.engines.get(engine).is_some_and(|s| {
                    matches!(
                        s.install,
                        InstallState::Installed { .. }
                            | InstallState::Downloading { .. }
                            | InstallState::Verifying { .. }
                    )
                })
            })
            .collect();
        self.setup.selected = installed
            .iter()
            .copied()
            .filter(|engine| {
                artisan_api::switch_decl(engine.enabled_setting())
                    .switch(host.setting(engine.enabled_setting()))
                    .on()
            })
            .collect();
        let prior = host.settings.default_engine_config();
        self.setup.preferred = prior
            .map(|config| config.engine)
            .filter(|engine| self.setup.selected.contains(engine))
            .or_else(|| self.setup.selected.first().copied());
        if let Some(config) = prior {
            self.setup.permissions = config.permissions;
        }
        if let Some(prompt) = &host.global_prompt {
            self.setup.instructions.borrow_mut().set_text(&prompt.text);
        }
        if core.active_host().is_none_or(|host| host.id != id) {
            core.navigate(Screen::NewThread {
                host: id,
                project: None,
            });
        }
        self.controller.sync(core);
        if restore {
            let preferences = &core
                .account()
                .fleet()
                .expect("invariant: restoring a saved fleet")
                .preferences;
            self.setup.selected = EngineId::ALL
                .into_iter()
                .filter(|&engine| preferences.selected(engine))
                .collect();
            for &engine in self.setup.selected.clone().difference(&installed) {
                self.install_selected(core, engine);
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.controller.restore_speech(core);
            if self.setup.awaits_sign_in(core) {
                self.show_setup(core, Page::Accounts);
                self.refresh_accounts(core);
            } else {
                self.finish_setup(core);
            }
        } else if core.account().upgrading() {
            self.save_setup(core);
        } else {
            self.show_setup(core, Page::Engines);
            self.refresh_accounts(core);
        }
        true
    }
}
