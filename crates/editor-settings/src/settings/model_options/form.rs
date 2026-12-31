use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};

use artisan_api::{EngineId, MODEL_CUSTOMIZATIONS_KEY, Model};
use editor_core::{Core, HostData, HostInstance, Screen, SettingsPage, SettingsSection};
use editor_ui::{
    select::SelectState,
    text::editor::{Editor, Mode},
};

use super::super::controller::{Menu, SettingsController};
use super::{Catalog, Choice, Direction, Edit, EditError, Field, Id};

#[derive(Clone, Debug)]
pub enum Action {
    Open(HostInstance, Box<Edit>),
    Menu(bool),
    Choose(Choice),
    Redraw,
    Reorder(Direction),
    Cancel,
    Save,
    AskDelete,
    Keep,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Input {
    Name,
    Model,
    Option,
    Label,
}

impl Input {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Name => "model-option-name",
            Self::Model => "model-option-model-id",
            Self::Option => "model-option-id",
            Self::Label => "model-option-label",
        }
    }
}

pub(super) enum State {
    Editing,
    Confirming,
    Problem(EditError),
}

pub(crate) struct Form {
    instance: HostInstance,
    pub(super) edit: Edit,
    pub(super) catalog: Catalog,
    sources: BTreeMap<EngineId, Arc<[Model]>>,
    pub(super) inputs: BTreeMap<Input, Rc<RefCell<Editor>>>,
    pub(super) selects: BTreeMap<Field, Rc<RefCell<SelectState<Choice>>>>,
    pub(super) state: State,
}

impl Form {
    fn new(host: &mut HostData, edit: Edit) -> Self {
        let rule = edit.previous();
        let inputs = [
            (Input::Name, rule.map(|item| item.name.as_str())),
            (Input::Label, rule.and_then(|item| item.label.as_deref())),
            (
                Input::Model,
                rule.and_then(|item| item.scope.model.as_deref()),
            ),
            (Input::Option, rule.map(|item| item.native_id.as_str())),
        ]
        .into_iter()
        .map(|(key, value)| {
            (
                key,
                Rc::new(RefCell::new(Editor::new(
                    value.unwrap_or(""),
                    Mode::SingleLine,
                ))),
            )
        })
        .collect();
        let now = web_time::Instant::now();
        let selects = Field::ALL
            .into_iter()
            .map(|field| (field, Rc::new(RefCell::new(SelectState::new(now)))))
            .collect();
        let mut form = Self {
            instance: host.instance(),
            edit,
            catalog: Catalog::default(),
            sources: BTreeMap::new(),
            inputs,
            selects,
            state: State::Editing,
        };
        form.sync_catalog(host);
        form
    }

    pub(crate) fn sync_catalog(&mut self, host: &mut HostData) {
        if self.sources.len() == host.engines.len()
            && self.sources.iter().all(|(engine, models)| {
                host.engines
                    .get(engine)
                    .is_some_and(|status| Arc::ptr_eq(&status.models, models))
            })
        {
            return;
        }
        host.load_engine_models();
        self.sources = host
            .engines
            .iter()
            .map(|(&engine, status)| (engine, Arc::clone(&status.models)))
            .collect();
        self.refresh_choices();
    }

    fn refresh_choices(&mut self) {
        self.catalog = Catalog::collect(
            &self.edit,
            self.sources
                .iter()
                .flat_map(|(&engine, models)| models.iter().map(move |model| (engine, model))),
        );
    }

    pub(crate) const fn edits_existing(&self) -> bool {
        matches!(self.edit.slot, super::Slot::Existing { .. })
    }

    pub(crate) fn editors(&self) -> impl Iterator<Item = (String, Rc<RefCell<Editor>>)> + '_ {
        self.inputs
            .iter()
            .map(|(field, shared)| (field.key().to_owned(), Rc::clone(shared)))
    }

    pub(crate) fn active_select(&self) -> Option<(Field, &RefCell<SelectState<Choice>>)> {
        self.selects
            .iter()
            .find(|(_, select)| select.borrow().is_open())
            .map(|(field, select)| (*field, select.as_ref()))
    }

    fn choose(&mut self, choice: Choice) {
        match &choice {
            Choice::Engine(engine) if *engine != self.edit.engine => {
                self.inputs[&Input::Model].borrow_mut().set_text("");
                self.inputs[&Input::Option].borrow_mut().set_text("");
            }
            Choice::Axis(axis) if *axis != self.edit.axis => {
                self.inputs[&Input::Option].borrow_mut().set_text("");
            }
            Choice::Model(model) if *model != self.edit.model => {
                self.inputs[&Input::Option].borrow_mut().set_text("");
                if let Some(Id::Known(id)) = model {
                    self.inputs[&Input::Model].borrow_mut().set_text(id);
                }
            }
            Choice::Option(Id::Known(id)) => self.inputs[&Input::Option].borrow_mut().set_text(id),
            Choice::Option(Id::Other)
            | Choice::Visibility(_)
            | Choice::Meaning(_)
            | Choice::Model(_)
            | Choice::Axis(_)
            | Choice::Engine(_) => {}
        }
        let refresh = matches!(
            choice,
            Choice::Engine(_) | Choice::Model(_) | Choice::Axis(_)
        );
        self.edit.choose(choice);
        if refresh {
            self.refresh_choices();
        }
        self.state = State::Editing;
    }
}

pub(crate) fn dispatch(
    controller: &mut SettingsController,
    core: &mut Core,
    action: Action,
) -> bool {
    if !matches!(
        core.screen(),
        Screen::Settings(SettingsPage::Section(SettingsSection::ModelOptions))
    ) {
        return false;
    }
    let Some(host) = core.active_host() else {
        return false;
    };
    let instance = host.instance();
    if let Action::Open(expected, edit) = action {
        if expected != instance {
            return false;
        }
        let id = host.id.clone();
        let host = core
            .host_mut(&id)
            .expect("invariant: the active computer exists while opening its model settings");
        controller.model_options = Some(Form::new(host, *edit));
        return true;
    }
    let Some(form) = controller
        .model_options
        .as_mut()
        .filter(|form| form.instance == instance)
    else {
        return false;
    };
    let rules = host.settings.model_customizations();
    let result = match action {
        Action::Open(..) => unreachable!("invariant: a new rule editor was opened before dispatch"),
        Action::Menu(open) => {
            controller.reported_menus.report(Menu::ModelOptions, open);
            return true;
        }
        Action::Choose(choice) => {
            form.choose(choice);
            return true;
        }
        Action::Redraw => return true,
        Action::Cancel => {
            controller.model_options = None;
            return true;
        }
        Action::Reorder(direction) => {
            form.state = match form.edit.reorder(direction) {
                Ok(()) => State::Editing,
                Err(error) => State::Problem(error),
            };
            return true;
        }
        Action::AskDelete => {
            form.state = State::Confirming;
            return true;
        }
        Action::Keep => {
            form.state = State::Editing;
            return true;
        }
        Action::Delete if matches!(form.state, State::Confirming) => form.edit.delete(rules),
        Action::Delete => return false,
        Action::Save => form.edit.save(
            rules,
            form.inputs[&Input::Name].borrow().text(),
            form.inputs[&Input::Model].borrow().text(),
            form.inputs[&Input::Option].borrow().text(),
            form.inputs[&Input::Label].borrow().text(),
        ),
    };
    match result {
        Ok(value) => {
            let id = host.id.clone();
            controller.model_options = None;
            controller.set_host_setting_for(core, id, instance, MODEL_CUSTOMIZATIONS_KEY, value);
        }
        Err(error) => form.state = State::Problem(error),
    }
    true
}
