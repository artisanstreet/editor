mod activity;
mod assistant;
mod controls;
mod models;

pub(super) use activity::activity;
pub(super) use assistant::assistant;
pub(super) use models::models;

use super::controller::SettingsController;
use super::view::ViewAction;
use artisan_api::daemon::control::{Manage, Report};
use artisan_api::daemon::workspace;
use artisan_api::daemon::{
    Assignment, Avatar, Choice, Initiative, PROFILE, Profile, ProjectHours, QuietHours, Role,
};
use artisan_api::{ProjectId, ThreadId};
use editor_core::{Core, HostData, HostId, HostInstance, Problem, SettingsPage};
use editor_ui::select::{SelectEntry, SelectMenu, SelectState};
use editor_ui::text::Editor;
use editor_ui::theme::ArtisanTheme;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

type Emit = Rc<dyn Fn(ViewAction)>;
type SharedEditor = Rc<RefCell<Editor>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Pearl,
    Name,
    Personality,
    Project,
    Instructions,
    Limit,
    ProjectLimit,
    Background,
    Metered,
    Budget,
    Reserve,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Avatar(Avatar),
    Appearance(artisan_api::daemon::Appearance),
    Initiative(Initiative),
    Notifications(bool),
    Quiet(Option<QuietHours>),
    SharedHours,
    Concurrency(u8),
    Pause(bool),
    Preferred(Option<Choice>),
    Reasoning(Option<usize>, Option<String>),
    Add(Choice),
    Remove(usize),
    Promote(usize),
    InheritRole,
    InheritProject,
    Save(Field, String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValue {
    Scope(Option<ProjectId>),
    Role(Role),
    Change(Change),
}

#[derive(Clone, Debug)]
pub enum Action {
    Groove(bool),
    PreviewGroove,
    Select(OptionValue),
    Open(&'static str, bool),
    Begin(Field, String),
    Edited,
    Cancel,
    Save,
    Manage(Manage),
    Confirm(Manage),
    Dismiss,
    Inspect(HostId, ThreadId),
    ExpandHistory(bool),
    RemoveWatch {
        host: HostId,
        instance: HostInstance,
        project: ProjectId,
        id: artisan_api::ItemId,
    },
}

struct Picker {
    selected: Option<OptionValue>,
    entries: Vec<SelectEntry<OptionValue>>,
    state: Rc<RefCell<SelectState<OptionValue>>>,
}

struct Editing {
    field: Field,
    input: SharedEditor,
}

#[derive(Default)]
pub(super) struct Form {
    preview: std::cell::Cell<bool>,
    groove_failed: std::cell::Cell<bool>,
    target: Option<(HostId, HostInstance, SettingsPage)>,
    scope: Option<ProjectId>,
    role: Option<Role>,
    editing: Option<Editing>,
    expanded_history: bool,
    error: Option<String>,
    confirmation: Option<Manage>,
    workspace: Option<workspace::Response>,
    pickers: RefCell<HashMap<&'static str, Picker>>,
    open: Option<&'static str>,
    pending: Option<u64>,
    generation: u64,
}

impl SettingsController {
    pub fn report_groove_failure(&self, failed: bool) -> bool {
        self.daemon.groove_failed.replace(failed) != failed
    }

    pub fn take_groove_preview(&self) -> bool {
        self.daemon.preview.take()
    }

    pub fn show_daemon_activity(&mut self, core: &mut Core, chat: &ThreadId) {
        if core.workspace_screen().thread() != Some(chat) {
            return;
        }
        let Some(thread) = core
            .active_host()
            .and_then(|host| host.threads.get(chat))
            .filter(|thread| thread.is_daemon())
        else {
            return;
        };
        let scope = (!thread.project_id.is_scratch()).then(|| thread.project_id.clone());
        core.navigate(editor_core::Screen::Settings(SettingsPage::DaemonActivity));
        self.daemon.sync(core);
        self.daemon.scope = scope;
    }
}

impl Form {
    pub(super) fn sync(&mut self, core: &Core) {
        let target = core.active_host().and_then(|host| match core.screen() {
            editor_core::Screen::Settings(page) => Some((host.id.clone(), host.instance(), *page)),
            editor_core::Screen::Home
            | editor_core::Screen::Thread { .. }
            | editor_core::Screen::NewThread { .. }
            | editor_core::Screen::Marketplace
            | editor_core::Screen::Computers
            | editor_core::Screen::RemoteDesktop { .. }
            | editor_core::Screen::Usage => None,
        });
        if self.target != target {
            if self.target.as_ref().map(|(id, instance, _)| (id, instance))
                != target.as_ref().map(|(id, instance, _)| (id, instance))
            {
                self.scope = None;
                self.role = None;
            }
            self.target = target;
            self.reset();
        }
        if let Some(id) = &self.scope
            && core
                .active_host()
                .is_none_or(|host| host.projects.get(id).is_none_or(|project| project.removed))
        {
            self.scope = None;
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.open = None;
        self.pickers.get_mut().clear();
        self.expanded_history = false;
        self.editing = None;
        self.error = None;
        self.workspace = None;
        self.pending = None;
        self.confirmation = None;
    }

    fn role(&self) -> Role {
        let selected = self.role.unwrap_or(Role::Personal);
        if self.scope.is_some() && matches!(selected, Role::Personal | Role::Summary) {
            Role::Project
        } else {
            selected
        }
    }

    fn project(&self) -> ProjectId {
        self.scope.clone().unwrap_or_else(ProjectId::scratch)
    }

    pub(super) fn editor(&self) -> Option<(String, SharedEditor)> {
        self.editing.as_ref().map(|editing| {
            (
                "settings-daemon-field".to_owned(),
                Rc::clone(&editing.input),
            )
        })
    }

    pub(super) fn begin(&mut self) -> u64 {
        self.generation += 1;
        self.pending = Some(self.generation);
        self.error = None;
        self.generation
    }

    pub(super) fn complete(&mut self, generation: u64, result: Result<Report, Problem>) {
        if self.pending != Some(generation) {
            return;
        }
        self.pending = None;
        match result {
            Ok(Report::Workspace { response }) => self.workspace = Some(response),
            Ok(Report::Saved | Report::Watches { .. }) => {}
            Ok(Report::Refused { reason }) => self.error = Some(reason.to_string()),
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

pub(super) fn set(
    controller: &mut SettingsController,
    core: &mut Core,
    key: &'static str,
    value: &serde_json::Value,
) {
    let targets = core
        .hosts()
        .filter(|(_, host)| {
            host.is_live()
                || host.has_cached_workspace()
                || core
                    .active_host()
                    .is_some_and(|active| active.id == host.id)
        })
        .map(|(_, host)| (host.id.clone(), host.instance()))
        .collect::<Vec<_>>();
    for (host, instance) in targets {
        controller.set_host_setting_for(core, host, instance, key, value.clone());
    }
}

fn assignment<'a>(
    profile: &'a mut Profile,
    scope: Option<&ProjectId>,
    role: Role,
) -> &'a mut Assignment {
    match scope {
        Some(id) => {
            let inherited = Assignment {
                daily_limit: None,
                ..profile.assignment(id, role)
            };
            profile
                .projects
                .entry(id.clone())
                .or_default()
                .roles
                .entry(role)
                .or_insert(inherited)
        }
        None => profile.roles.entry(role).or_default(),
    }
}

fn set_text(
    profile: &mut Profile,
    scope: Option<&ProjectId>,
    role: Role,
    field: Field,
    value: String,
) -> Result<(), String> {
    let amount = || {
        value
            .trim()
            .parse::<u16>()
            .map_err(|source| format!("Choose a whole number between 0 and 65,535. ({source})"))
    };
    let optional = || {
        if value.trim().is_empty() {
            Ok(None)
        } else {
            amount().map(Some)
        }
    };
    match field {
        Field::Pearl => {
            profile.appearance.pearl = value
                .parse::<artisan_api::daemon::Pearl>()
                .map_err(|error| error.to_string())?
        }
        Field::Name => profile.name = value.trim().to_owned(),
        Field::Personality => profile.personality = value,
        Field::Instructions => assignment(profile, scope, role).instructions = value,
        Field::Project => {
            if let Some(id) = scope {
                profile.projects.entry(id.clone()).or_default().instructions = value;
            }
        }
        Field::Limit => assignment(profile, scope, role).daily_limit = optional()?,
        Field::ProjectLimit => {
            if let Some(id) = scope {
                profile.projects.entry(id.clone()).or_default().daily_limit = optional()?;
            }
        }
        Field::Background => profile.background_limit = amount()?,
        Field::Metered => profile.metered_limit = amount()?,
        Field::Budget => profile
            .set_metered_budget(&value)
            .map_err(|error| error.to_string())?,
        Field::Reserve => {
            profile.reserve = u8::try_from(amount()?)
                .map_err(|source| format!("Choose a percentage between 0 and 100. ({source})"))?;
        }
    }
    Ok(())
}

fn change_profile(
    mut profile: Profile,
    scope: Option<&ProjectId>,
    role: Role,
    change: Change,
) -> Result<Profile, String> {
    match change {
        Change::Appearance(value) => profile.appearance = value,
        Change::Avatar(avatar) => profile.avatar = avatar,
        Change::Pause(value) => profile.paused = value,
        Change::Initiative(value) => match scope {
            None => profile.initiative = value,
            Some(id) => profile.projects.entry(id.clone()).or_default().initiative = Some(value),
        },
        Change::Notifications(on) => match scope {
            None => profile.notifications = on,
            Some(id) => {
                profile
                    .projects
                    .entry(id.clone())
                    .or_default()
                    .notifications = Some(on);
            }
        },
        Change::Quiet(hours) => match scope {
            None => profile.quiet = hours,
            Some(id) => {
                profile.projects.entry(id.clone()).or_default().quiet =
                    Some(hours.map_or(ProjectHours::Off, ProjectHours::Window));
            }
        },
        Change::SharedHours => {
            if let Some(options) = scope.and_then(|id| profile.projects.get_mut(id)) {
                options.quiet = None;
            }
        }
        Change::Concurrency(value) => match scope {
            None => profile.concurrency = value,
            Some(id) => profile.projects.entry(id.clone()).or_default().concurrency = Some(value),
        },
        Change::Preferred(value) => {
            let assignment = assignment(&mut profile, scope, role);
            if let Some(preferred) = &value {
                assignment
                    .fallbacks
                    .retain(|choice| !choice.same_model(preferred));
            }
            assignment.preferred = value;
        }
        Change::Reasoning(index, reasoning) => {
            let assignment = assignment(&mut profile, scope, role);
            let choice = match index {
                Some(index) => assignment.fallbacks.get_mut(index),
                None => assignment.preferred.as_mut(),
            };
            if let Some(choice) = choice {
                choice.reasoning = reasoning;
            }
        }
        Change::Add(choice) => assignment(&mut profile, scope, role).fallbacks.push(choice),
        Change::Remove(index) => {
            let chain = &mut assignment(&mut profile, scope, role).fallbacks;
            if index < chain.len() {
                chain.remove(index);
            }
        }
        Change::Promote(index) => {
            let chain = &mut assignment(&mut profile, scope, role).fallbacks;
            if index > 0 && index < chain.len() {
                chain.swap(index, index - 1);
            }
        }
        Change::InheritRole => match scope {
            Some(id) => {
                profile
                    .projects
                    .entry(id.clone())
                    .or_default()
                    .roles
                    .remove(&role);
            }
            None => {
                profile.roles.remove(&role);
            }
        },
        Change::InheritProject => {
            if let Some(id) = scope {
                profile.projects.remove(id);
            }
        }
        Change::Save(field, value) => set_text(&mut profile, scope, role, field, value)?,
    }
    profile.validate().map_err(|error| error.to_string())?;
    Ok(profile)
}

fn apply(controller: &mut SettingsController, core: &mut Core, change: Change) {
    let Some(host) = core.active_host() else {
        return;
    };
    let profile = host.settings.daemon_profile().clone();
    let form = &mut controller.daemon;
    match change_profile(profile, form.scope.as_ref(), form.role(), change) {
        Ok(next) => {
            form.editing = None;
            form.error = None;
            set(controller, core, PROFILE, &serde_json::json!(next));
        }
        Err(reason) => form.error = Some(reason),
    }
}

pub(super) fn dispatch(controller: &mut SettingsController, core: &mut Core, action: Action) {
    let form = &mut controller.daemon;
    match action {
        Action::PreviewGroove => form.preview.set(true),
        Action::Groove(on) => controller.set_editor_setting(core, "daemon_groove", on.into()),
        Action::Open(key, open) => {
            if open {
                form.open = Some(key);
            } else if form.open == Some(key) {
                form.open = None;
            }
        }
        Action::Select(value) => {
            form.open = None;
            match value {
                OptionValue::Scope(scope) => {
                    form.reset();
                    form.scope = scope;
                }
                OptionValue::Role(role) => {
                    form.reset();
                    form.role = Some(role);
                }
                OptionValue::Change(change) => apply(controller, core, change),
            }
        }
        Action::Begin(field, value) => {
            form.error = None;
            form.editing = Some(Editing {
                field,
                input: Rc::new(RefCell::new(Editor::new(&value, field.mode()))),
            });
        }
        Action::Edited => form.error = None,
        Action::ExpandHistory(expanded) => form.expanded_history = expanded,
        Action::Cancel => {
            form.editing = None;
            form.error = None;
        }
        Action::Save => {
            if let Some(editing) = &form.editing {
                let change = Change::Save(editing.field, editing.input.borrow().text().to_owned());
                apply(controller, core, change);
            }
        }
        Action::Confirm(command) => form.confirmation = Some(command),
        Action::Dismiss => form.confirmation = None,
        Action::Manage(command) => {
            form.confirmation = None;
            if let Some(host) = core.active_host() {
                controller.manage_daemon(host, command);
            }
        }
        Action::RemoveWatch {
            host,
            instance,
            project,
            id,
        } => {
            if let Some(target) = core
                .host_if_instance(&host, instance)
                .filter(|host| host.is_live())
            {
                controller.manage_daemon(
                    target,
                    Manage::Watch {
                        project,
                        request: artisan_api::daemon::control::WatchRequest::Remove { id },
                    },
                );
            } else {
                form.error =
                    Some("Reconnect to the computer with this watch and try again.".to_owned());
            }
        }
        Action::Inspect(host, thread) => {
            core.navigate(editor_core::Screen::Thread { host, thread });
        }
    }
}

pub fn menu(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    emit: Emit,
) -> Option<(&'static str, SelectMenu<OptionValue>)> {
    let key = controller.daemon.open?;
    let pickers = controller.daemon.pickers.borrow();
    let picker = pickers.get(key)?;
    if !picker.state.borrow().is_open() {
        return None;
    }
    let change = Rc::clone(&emit);
    Some((
        key,
        SelectMenu::new(
            *theme,
            picker.selected.clone(),
            picker.entries.clone(),
            Rc::clone(&picker.state),
            super::ui::CONTROL_WIDTH,
        )
        .on_change(move |option| change(ViewAction::Daemon(Action::Select(option))))
        .on_open_change(move |open| emit(ViewAction::Daemon(Action::Open(key, open)))),
    ))
}

fn project_name(host: &HostData, id: &ProjectId) -> String {
    if id.is_scratch() {
        host.settings.daemon_profile().name.clone()
    } else {
        host.projects
            .get(id)
            .map_or_else(|| "Project".to_owned(), |project| project.name.clone())
    }
}

pub(super) fn experiment(host: &HostData, theme: &ArtisanTheme, emit: &Emit) -> controls::Setting {
    use editor_ui::switch::Switch;
    let send = Rc::clone(emit);
    let id = host.id.clone();
    let instance = host.instance();
    let control = Switch::new(
        "settings-daemon",
        *theme,
        host.switch(editor_core::HostSwitch::Daemon),
        "Daemon",
    )
    .on_change(move |value| {
        send(ViewAction::SetHostSetting(
            id.clone(),
            instance,
            artisan_api::daemon::ENABLED,
            value,
        ));
    })
    .build();
    controls::row(
        "Daemon",
        "Get a briefing on Home and one conversation per project. Switch back any time. Your threads and running tasks stay available.",
        Some(control),
    )
}
