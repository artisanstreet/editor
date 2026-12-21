use std::collections::BTreeMap;

use artisan_api::{ChoiceSemantic, EngineId, Model, ModelAxis, SpeedLevel, ThinkingLevel};

use super::{Choice, Edit, Id};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Engine,
    Model,
    Axis,
    Option,
    Meaning,
    Visibility,
}

impl Field {
    pub(super) const ALL: [Self; 6] = [
        Self::Engine,
        Self::Model,
        Self::Axis,
        Self::Option,
        Self::Meaning,
        Self::Visibility,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Engine => "model-option-engine",
            Self::Model => "model-option-model",
            Self::Axis => "model-option-axis",
            Self::Option => "model-option-choice",
            Self::Meaning => "model-option-meaning",
            Self::Visibility => "model-option-visibility",
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Engine => "Agent",
            Self::Model => "Model",
            Self::Axis => "Setting",
            Self::Option => "Option",
            Self::Meaning => "Treat as",
            Self::Visibility => "Visibility",
        }
    }
}

pub(super) fn axis_title(axis: ModelAxis) -> &'static str {
    match axis {
        ModelAxis::Special => "Special reasoning",
        ModelAxis::Thinking => "Reasoning level",
        ModelAxis::Activation => "Thinking switch",
        ModelAxis::Variant
        | ModelAxis::Speed
        | ModelAxis::Context
        | ModelAxis::Compaction
        | ModelAxis::Permission => axis.title(),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    models: BTreeMap<String, String>,
    options: BTreeMap<String, String>,
}

impl Catalog {
    pub fn collect<'a>(edit: &Edit, models: impl Iterator<Item = (EngineId, &'a Model)>) -> Self {
        let mut catalog = Self::default();
        for (engine, model) in models {
            if edit.engine.is_some_and(|selected| selected != engine) {
                continue;
            }
            catalog
                .models
                .entry(model.id.clone())
                .or_insert_with(|| model.name.clone());
            if edit.model.is_some()
                && !matches!(&edit.model, Some(Id::Known(id)) if *id == model.id)
            {
                continue;
            }
            let spec = model.specification(engine, &[]);
            if let Some(control) = spec
                .controls
                .into_iter()
                .find(|control| control.axis == edit.axis)
            {
                for choice in control.choices {
                    if choice.semantic != ChoiceSemantic::Default {
                        catalog.options.entry(choice.id).or_insert(choice.label);
                    }
                }
            }
        }
        catalog
    }

    pub fn models(&self) -> &BTreeMap<String, String> {
        &self.models
    }

    pub fn options(&self) -> &BTreeMap<String, String> {
        &self.options
    }

    pub(super) fn entries(&self, edit: &Edit, field: Field) -> (Choice, Vec<(Choice, String)>) {
        match field {
            Field::Engine => (
                Choice::Engine(edit.engine),
                std::iter::once((Choice::Engine(None), "All agents".to_owned()))
                    .chain(
                        EngineId::ALL
                            .map(|id| (Choice::Engine(Some(id)), id.display_name().to_owned())),
                    )
                    .collect(),
            ),
            Field::Model => {
                let mut list = vec![(Choice::Model(None), "All models".to_owned())];
                add_ids(&mut list, &self.models, edit.model.as_ref(), |id| {
                    Choice::Model(Some(id))
                });
                (Choice::Model(edit.model.clone()), list)
            }
            Field::Axis => (
                Choice::Axis(edit.axis),
                [
                    ModelAxis::Thinking,
                    ModelAxis::Activation,
                    ModelAxis::Special,
                    ModelAxis::Variant,
                    ModelAxis::Speed,
                    ModelAxis::Context,
                    ModelAxis::Compaction,
                    ModelAxis::Permission,
                ]
                .into_iter()
                .map(|axis| (Choice::Axis(axis), axis_title(axis).to_owned()))
                .collect(),
            ),
            Field::Option => {
                let mut list = Vec::new();
                add_ids(&mut list, &self.options, Some(&edit.option), Choice::Option);
                (Choice::Option(edit.option.clone()), list)
            }
            Field::Meaning => (Choice::Meaning(edit.meaning.clone()), meanings(edit.axis)),
            Field::Visibility => (
                Choice::Visibility(edit.hidden),
                vec![
                    (Choice::Visibility(None), "Unchanged".to_owned()),
                    (Choice::Visibility(Some(false)), "Show".to_owned()),
                    (Choice::Visibility(Some(true)), "Hide".to_owned()),
                ],
            ),
        }
    }
}

fn add_ids(
    list: &mut Vec<(Choice, String)>,
    known: &BTreeMap<String, String>,
    selected: Option<&Id>,
    pick: impl Fn(Id) -> Choice,
) {
    for (id, name) in known {
        let title = if name.is_empty() || name == id {
            id.clone()
        } else {
            format!("{name} ({id})")
        };
        list.push((pick(Id::Known(id.clone())), title));
    }
    if let Some(Id::Known(id)) = selected
        && !known.contains_key(id)
    {
        list.push((pick(Id::Known(id.clone())), id.clone()));
    }
    list.push((pick(Id::Other), "Enter ID…".to_owned()));
}

pub(super) fn meaning_label(meaning: &ChoiceSemantic) -> &'static str {
    match meaning {
        ChoiceSemantic::Default => "Default",
        ChoiceSemantic::Intensity(level) => level.label(),
        ChoiceSemantic::Activation(true) => "Thinking on",
        ChoiceSemantic::Activation(false) => "Thinking off",
        ChoiceSemantic::Special => "Special reasoning",
        ChoiceSemantic::Speed(level) => level.label(),
        ChoiceSemantic::Native => "Native option",
    }
}

fn meanings(axis: ModelAxis) -> Vec<(Choice, String)> {
    let mut choices = vec![(Choice::Meaning(None), "Unchanged".to_owned())];
    let mut add = |meaning| {
        let label = meaning_label(&meaning);
        choices.push((Choice::Meaning(Some(meaning)), label.to_owned()));
    };
    match axis {
        ModelAxis::Thinking | ModelAxis::Activation | ModelAxis::Special | ModelAxis::Variant => {
            for level in [
                ThinkingLevel::Light,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
                ThinkingLevel::ExtraHigh,
                ThinkingLevel::Max,
            ] {
                add(ChoiceSemantic::Intensity(level));
            }
            add(ChoiceSemantic::Activation(true));
            add(ChoiceSemantic::Activation(false));
            add(ChoiceSemantic::Special);
        }
        ModelAxis::Speed => {
            for level in [SpeedLevel::Normal, SpeedLevel::Fast, SpeedLevel::Superfast] {
                add(ChoiceSemantic::Speed(level));
            }
        }
        ModelAxis::Context | ModelAxis::Compaction | ModelAxis::Permission => return choices,
    }
    add(ChoiceSemantic::Native);
    choices
}
