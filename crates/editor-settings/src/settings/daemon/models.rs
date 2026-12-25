use super::{
    Action, Emit, SettingsController, ViewAction,
    controls::{Group, Panel, row},
};
use aqua_core::Size;
use aqua_ui::popup::{PopupFocus, PopupOptions};
use artisan_api::{
    EngineConfig, Timestamp,
    daemon::{Assignment, Choice, PROFILE, Profile, Role},
};
use editor_composer::{
    model_hover::ModelTarget,
    view::{
        ComposerAction as Pick, Dispatch,
        selection::{self, MenuView, Popup, Selection},
    },
};
use editor_core::{Core, HostData, Screen, SettingsPage};
use editor_ui::{
    carved::{
        glyph::Icon,
        menu::{ActionMenu, Entry, MenuItem},
    },
    theme::ArtisanTheme,
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Assistant,
    Drone,
    Stimuli,
}

impl Agent {
    fn key(self) -> &'static str {
        match self {
            Self::Assistant => "daemon-assistant-model",
            Self::Drone => "daemon-drone-model",
            Self::Stimuli => "daemon-stimuli-model",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Assistant => "Assistant",
            Self::Drone => "Drone",
            Self::Stimuli => "Stimuli",
        }
    }
    fn role(self) -> Role {
        match self {
            Self::Assistant => Role::Personal,
            Self::Drone => Role::Drone,
            Self::Stimuli => Role::Stimuli,
        }
    }
    fn assignment(self, host: &HostData, now: Timestamp) -> Assignment {
        let role = self.role();
        let mut assignment = host
            .settings
            .daemon_profile()
            .assignment(&artisan_api::ProjectId::scratch(), role);
        assignment.preferred = host
            .daemon_catalog(role, now)
            .primary(&assignment, host.settings.default_engine_config());
        assignment
    }

    pub fn update(self, profile: &mut Profile, mut assignment: Assignment, edit: Edit) {
        match edit {
            Edit::Primary(choice) => {
                assignment
                    .fallbacks
                    .retain(|other| !other.same_model(&choice));
                assignment.preferred = Some(choice);
            }
            Edit::Fallback(choice) => {
                if assignment
                    .preferred
                    .as_ref()
                    .is_some_and(|other| other.same_model(&choice))
                {
                    return;
                }
                if let Some(index) = assignment
                    .fallbacks
                    .iter()
                    .position(|other| other.same_model(&choice))
                {
                    assignment.fallbacks.remove(index);
                } else {
                    assignment.fallbacks.push(choice);
                }
            }
            Edit::Tune(choice) => {
                if let Some(existing) = assignment
                    .fallbacks
                    .iter_mut()
                    .find(|other| other.same_model(&choice))
                {
                    *existing = choice;
                } else {
                    assignment.preferred = Some(choice);
                }
            }
        }
        profile.roles.insert(self.role(), assignment);
    }
}

#[derive(Debug)]
pub enum Edit {
    Primary(Choice),
    Fallback(Choice),
    Tune(Choice),
}

#[derive(Clone, Debug)]
pub enum Event {
    Picker(Pick),
    Context(ModelTarget),
    Fallback(ModelTarget),
    Dismiss(ModelTarget),
}

pub(super) struct Session {
    agent: Agent,
    selection: Selection,
    context: Option<ModelTarget>,
}

fn config(host: &HostData, choice: &Choice) -> EngineConfig {
    if let Some(model) = host
        .engines
        .get(&choice.engine)
        .and_then(|status| status.models.iter().find(|m| m.id == choice.model))
    {
        return choice.config(model);
    }
    let mut config = EngineConfig::new(choice.engine);
    config.model = Some(choice.model.clone());
    config
}

fn sender(emit: &Emit, agent: Agent) -> Dispatch {
    let emit = Rc::clone(emit);
    Rc::new(move |action| {
        emit(ViewAction::Daemon(Action::Model(
            agent,
            Event::Picker(action),
        )));
    })
}

pub(in crate::settings) fn models(
    controller: &SettingsController,
    host: &HostData,
    now: Timestamp,
    theme: &ArtisanTheme,
    emit: &Emit,
) -> Vec<Group> {
    let panel = Panel {
        form: &controller.daemon,
        host,
        theme,
        emit,
    };
    let mut groups = panel.errors();
    let rows = [Agent::Assistant, Agent::Drone, Agent::Stimuli]
        .into_iter()
        .map(|agent| {
            let current = agent
                .assignment(host, now)
                .preferred
                .as_ref()
                .map(|choice| config(host, choice));
            let trigger = selection::trigger(
                agent.key(),
                theme,
                host,
                current.as_ref(),
                sender(emit, agent),
            );
            row(agent.name(), "", Some(trigger))
        })
        .collect();
    groups.push(Group::rows("Models", rows));
    groups
}

fn matches_target(choice: &Choice, target: &ModelTarget) -> bool {
    let ModelTarget { engine, id } = target;
    choice.engine == *engine && choice.model == *id
}

fn shown(
    host: &HostData,
    assignment: &Assignment,
    target: Option<&ModelTarget>,
) -> Option<EngineConfig> {
    target
        .and_then(|target| {
            assignment
                .fallbacks
                .iter()
                .find(|choice| matches_target(choice, target))
        })
        .or(assignment.preferred.as_ref())
        .map(|choice| config(host, choice))
}

pub fn context(
    controller: &SettingsController,
    app: &aqua::UiApp,
    host: &HostData,
    now: Timestamp,
    position: aqua_core::Point,
    emit: &Emit,
) -> bool {
    let Some(session) = controller.daemon.session.as_ref() else {
        return false;
    };
    let Some(target) = selection::row_at(app, host, position) else {
        return false;
    };
    if session
        .agent
        .assignment(host, now)
        .preferred
        .as_ref()
        .is_some_and(|choice| matches_target(choice, &target))
    {
        return true;
    }
    emit(ViewAction::Daemon(Action::Model(
        session.agent,
        Event::Context(target),
    )));
    true
}

pub fn popups(
    controller: &SettingsController,
    host: &HostData,
    now: Timestamp,
    theme: &ArtisanTheme,
    emit: Emit,
    viewport: Size,
    kept: f32,
) -> [Option<Popup>; 3] {
    let Some(session) = controller.daemon.session.as_ref() else {
        return [None, None, None];
    };
    let agent = session.agent;
    let selection = &session.selection;
    let assignment = agent.assignment(host, now);
    let dispatch = sender(&emit, agent);
    let mut view = MenuView {
        theme,
        host,
        current: shown(host, &assignment, None),
        viewport,
        dispatch: Rc::clone(&dispatch),
    };
    let alternate = assignment
        .fallbacks
        .iter()
        .map(|choice| ModelTarget {
            engine: choice.engine,
            id: choice.model.clone(),
        })
        .collect();
    let list = view.list(selection, Some(kept), alternate);
    let mut options = PopupOptions::menu();
    options.focus = PopupFocus::Preserve;
    options.placement.align = aqua_ui::overlay::Align::End;
    options.placement.gap = 6.;
    options.on_close = Some(Rc::new(move |_| dispatch(Pick::ClosePicker)));
    let main = Some((agent.key().to_owned(), list, options));
    if let Some(target) = session.context.clone() {
        let remove = assignment
            .fallbacks
            .iter()
            .any(|choice| matches_target(choice, &target));
        let (title, icon) = if remove {
            (
                format!("Remove fallback model for {}", agent.name()),
                Icon::Close,
            )
        } else {
            (
                format!("Set as fallback model for {}", agent.name()),
                Icon::Check,
            )
        };
        let pick = Rc::clone(&emit);
        let dismiss = target.clone();
        let (element, _) = ActionMenu::new(
            *theme,
            vec![Entry::Item(MenuItem::new(target.clone(), title, icon))],
            move |choice| {
                pick(ViewAction::Daemon(Action::Model(
                    agent,
                    Event::Fallback(choice),
                )));
            },
            || {},
        )
        .into_parts();
        let (key, element, mut options) = MenuView::beside(&target, element);
        options.on_close = Some(Rc::new(move |_| {
            emit(ViewAction::Daemon(Action::Model(
                agent,
                Event::Dismiss(dismiss.clone()),
            )));
        }));
        return [main, None, Some((key, element, options))];
    }
    view.current = shown(host, &assignment, selection.target.as_ref());
    match view.options(selection) {
        Some((pane, choices)) => [main, Some(pane), choices],
        None => [main, None, None],
    }
}

#[expect(clippy::too_many_lines, reason = "one arm for each picker event")]
pub(super) fn dispatch(
    controller: &mut SettingsController,
    core: &mut Core,
    agent: Agent,
    event: Event,
) {
    let Some(host) = core.active_host() else {
        return;
    };
    let form = &mut controller.daemon;
    if matches!(event, Event::Picker(Pick::ToggleModel)) {
        form.error = None;
        form.session = if form
            .session
            .as_ref()
            .is_some_and(|session| session.agent == agent)
        {
            None
        } else {
            Some(Session {
                agent,
                selection: Selection::new(core, host),
                context: None,
            })
        };
        return;
    }
    let Some(session) = form
        .session
        .as_mut()
        .filter(|session| session.agent == agent)
    else {
        return;
    };
    let selection = &mut session.selection;
    let (target, axis, fallback) = match event {
        Event::Picker(Pick::ClosePicker) => {
            form.session = None;
            return;
        }
        Event::Picker(Pick::OpenEngineSettings(engine)) => {
            form.session = None;
            core.navigate(Screen::Settings(SettingsPage::Engine(engine)));
            return;
        }
        Event::Picker(Pick::JumpEngine(engine)) => {
            selection.jump(engine);
            return;
        }
        Event::Picker(Pick::ToggleModelGroup { engine, name, open }) => {
            selection.toggle(engine, name, open);
            return;
        }
        Event::Picker(
            Pick::HoverModel {
                target,
                hovered: true,
            }
            | Pick::ShowModelOptions(target),
        ) => {
            if session.context.is_none() {
                selection.show(Some(target));
            }
            return;
        }
        Event::Picker(Pick::SelectPane(axis)) => {
            selection.pane(axis);
            return;
        }
        Event::Context(target) => {
            selection.show(Some(target.clone()));
            session.context = Some(target);
            return;
        }
        Event::Dismiss(target) => {
            if session.context.as_ref() == Some(&target) {
                session.context = None;
            }
            return;
        }
        Event::Fallback(target) => (target, None, true),
        Event::Picker(Pick::ChooseModel { engine, id }) => {
            (ModelTarget { engine, id }, None, false)
        }
        Event::Picker(Pick::ChooseAxis {
            target,
            axis,
            index,
        }) => (target, Some((axis, index)), false),
        Event::Picker(_) => return,
    };
    let assignment = agent.assignment(host, core.clock().timestamp());
    let current = shown(host, &assignment, Some(&target));
    let choice = selection
        .config(host, current, &target, axis)
        .as_ref()
        .and_then(Choice::from_config);
    let Some(choice) = choice else {
        form.error = Some("This model is no longer available.".into());
        form.session = None;
        return;
    };
    let mut profile = host.settings.daemon_profile().clone();
    let edit = if fallback {
        Edit::Fallback(choice)
    } else if axis.is_some() {
        Edit::Tune(choice)
    } else {
        Edit::Primary(choice)
    };
    agent.update(&mut profile, assignment, edit);
    form.session = None;
    match profile.validate() {
        Ok(()) => super::set(controller, core, PROFILE, &serde_json::json!(profile)),
        Err(error) => form.error = Some(error.to_string()),
    }
}
