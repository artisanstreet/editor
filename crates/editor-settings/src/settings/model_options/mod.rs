mod catalog;
mod form;
mod view;

use std::rc::Rc;

use artisan_api::{
    ChoiceSemantic, CustomizationScope, EngineId, ModelAxis, ModelCustomization,
    ModelCustomizationsError,
};

pub use catalog::{Catalog, Field};
pub use form::Action;
pub(crate) use form::{Form, dispatch};
pub use view::menu;
pub(crate) use view::{form, sections};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Id {
    Known(String),
    Other,
}

impl Id {
    fn resolve(&self, entered: &str) -> String {
        match self {
            Self::Known(id) => id.clone(),
            Self::Other => entered.trim().to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Engine(Option<EngineId>),
    Model(Option<Id>),
    Axis(ModelAxis),
    Option(Id),
    Meaning(Option<ChoiceSemantic>),
    Visibility(Option<bool>),
}

#[derive(Clone, Debug)]
pub struct Edit {
    slot: Slot,
    engine: Option<EngineId>,
    model: Option<Id>,
    axis: ModelAxis,
    option: Id,
    meaning: Option<ChoiceSemantic>,
    hidden: Option<bool>,
    original: Rc<[ModelCustomization]>,
}

#[derive(Clone, Copy, Debug)]
enum Slot {
    New,
    Existing { index: usize, destination: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Earlier,
    Later,
}

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error(
        "The rules changed on this computer. Cancel and reopen the rule to use the latest version."
    )]
    Changed,
    #[error("Enter a name for the rule.")]
    Name,
    #[error("Enter a model ID or choose All models.")]
    Model,
    #[error("Choose an option or enter its ID.")]
    Option,
    #[error("Enter the number of tokens in the compaction window.")]
    Compaction,
    #[error("Set a label, visibility or meaning for this option.")]
    Unchanged,
    #[error("Save the rule before moving or deleting it.")]
    NotSaved,
    #[error("This rule cannot move any further.")]
    AtEdge,
    #[error("Check the model rule.")]
    Invalid(#[source] ModelCustomizationsError),
}

impl Edit {
    #[must_use]
    pub fn add(original: Rc<[ModelCustomization]>) -> Self {
        Self {
            slot: Slot::New,
            engine: None,
            model: None,
            axis: ModelAxis::Thinking,
            option: Id::Other,
            meaning: None,
            hidden: None,
            original,
        }
    }

    #[must_use]
    pub fn open(original: Rc<[ModelCustomization]>, index: usize) -> Option<Self> {
        let rule = original.get(index)?;
        Some(Self {
            slot: Slot::Existing {
                index,
                destination: index,
            },
            engine: rule.scope.harness,
            model: rule.scope.model.clone().map(Id::Known),
            axis: rule.axis,
            option: Id::Known(rule.native_id.clone()),
            meaning: rule.semantic.clone(),
            hidden: rule.hidden,
            original,
        })
    }

    fn previous(&self) -> Option<&ModelCustomization> {
        match self.slot {
            Slot::New => None,
            Slot::Existing { index, .. } => Some(&self.original[index]),
        }
    }

    pub fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Engine(engine) => {
                if self.engine != engine {
                    self.engine = engine;
                    self.model = None;
                    self.option = Id::Other;
                }
            }
            Choice::Model(model) => {
                if self.model != model {
                    self.model = model;
                    self.option = Id::Other;
                }
            }
            Choice::Axis(axis) => {
                if self.axis != axis {
                    self.axis = axis;
                    self.option = Id::Other;
                    self.meaning = None;
                }
            }
            Choice::Option(id) => self.option = id,
            Choice::Meaning(meaning) => self.meaning = meaning,
            Choice::Visibility(hidden) => self.hidden = hidden,
        }
    }

    fn checked(
        &self,
        current: &[ModelCustomization],
    ) -> Result<Vec<ModelCustomization>, EditError> {
        if current != self.original.as_ref() {
            return Err(EditError::Changed);
        }
        Ok(current.to_vec())
    }

    pub fn save(
        &self,
        current: &[ModelCustomization],
        name: &str,
        model_id: &str,
        option_id: &str,
        label: &str,
    ) -> Result<serde_json::Value, EditError> {
        let mut rules = self.checked(current)?;
        let model = self.model.as_ref().map(|id| id.resolve(model_id));
        let native_id = self.option.resolve(option_id);
        let label = (!label.trim().is_empty()).then(|| label.trim().to_owned());
        if name.trim().is_empty() {
            return Err(EditError::Name);
        }
        if model.as_ref().is_some_and(|id| id.trim().is_empty()) {
            return Err(EditError::Model);
        }
        if native_id.trim().is_empty() {
            return Err(EditError::Option);
        }
        if self.axis == ModelAxis::Compaction {
            if native_id != "default" && !matches!(native_id.parse::<u64>(), Ok(1..)) {
                return Err(EditError::Compaction);
            }
        } else if label.is_none() && self.meaning.is_none() && self.hidden.is_none() {
            return Err(EditError::Unchanged);
        }
        let rule = ModelCustomization {
            name: name.trim().to_owned(),
            scope: CustomizationScope {
                harness: self.engine,
                model,
            },
            axis: self.axis,
            native_id,
            label,
            semantic: self.meaning.clone(),
            hidden: self.hidden,
        };
        match self.slot {
            Slot::New => rules.push(rule),
            Slot::Existing { index, destination } => {
                rules.remove(index);
                rules.insert(destination, rule);
            }
        }
        artisan_api::model_customizations_value(rules).map_err(EditError::Invalid)
    }

    pub fn delete(&self, current: &[ModelCustomization]) -> Result<serde_json::Value, EditError> {
        let mut rules = self.checked(current)?;
        let Slot::Existing { index, .. } = self.slot else {
            return Err(EditError::NotSaved);
        };
        rules.remove(index);
        artisan_api::model_customizations_value(rules).map_err(EditError::Invalid)
    }

    pub fn reorder(&mut self, direction: Direction) -> Result<(), EditError> {
        let Slot::Existing { destination, .. } = &mut self.slot else {
            return Err(EditError::NotSaved);
        };
        *destination = match direction {
            Direction::Earlier => destination.checked_sub(1),
            Direction::Later => {
                (*destination + 1 < self.original.len()).then_some(*destination + 1)
            }
        }
        .ok_or(EditError::AtEdge)?;
        Ok(())
    }
}
