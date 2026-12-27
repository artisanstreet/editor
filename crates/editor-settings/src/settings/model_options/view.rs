use std::rc::Rc;

use super::super::{
    controller::SettingsController,
    search::{Row, Section},
    ui,
    view::ViewAction,
};
use super::{
    Action, Catalog, Choice, Direction, Edit, EditError, Field, Form, Id, Slot,
    catalog::{axis_title, meaning_label},
    form::{Input, State},
};
use aqua_ui::{element::Element, style::Length};
use artisan_api::{EngineId, ModelAxis, ModelCustomization, ModelCustomizationsError};
use editor_core::{Core, HostData, Screen, SettingsPage, SettingsSection};
use editor_ui::{
    carved::button::{Content, Tone as CarvedTone},
    kit::{ButtonTone, Tone},
    select::{Select, SelectEntry, SelectMenu},
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};

fn entries(catalog: &Catalog, form: &Form, field: Field) -> (Choice, Vec<SelectEntry<Choice>>) {
    let (selected, list) = catalog.entries(&form.edit, field);
    (
        selected,
        list.into_iter()
            .map(|(choice, label)| SelectEntry::item(choice, label))
            .collect(),
    )
}

pub fn menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<(String, SelectMenu<Choice>)> {
    if !matches!(
        core.screen(),
        Screen::Settings(SettingsPage::Section(SettingsSection::ModelOptions))
    ) || controller.searching()
    {
        return None;
    }
    let form = controller.model_options.as_ref()?;
    let (field, _) = form.active_select()?;
    let (selected, options) = entries(&form.catalog, form, field);
    let change = Rc::clone(&emit);
    Some((
        field.key().to_owned(),
        SelectMenu::new(
            *theme,
            Some(selected),
            options,
            Rc::clone(&form.selects[&field]),
            ui::CONTROL_WIDTH,
        )
        .on_change(move |choice| change(ViewAction::ModelOptions(Action::Choose(choice))))
        .on_open_change(move |open| emit(ViewAction::ModelOptions(Action::Menu(open)))),
    ))
}

struct View<'a> {
    theme: &'a ArtisanTheme,
    emit: &'a Rc<dyn Fn(ViewAction)>,
}

impl View<'_> {
    fn button(
        &self,
        key: impl Into<String>,
        label: &str,
        tone: ButtonTone,
        disabled: bool,
        action: Action,
    ) -> Element {
        let emit = Rc::clone(self.emit);
        ui::button(self.theme, key, label, tone, disabled, move || {
            emit(ViewAction::ModelOptions(action.clone()));
        })
    }

    fn list(&self, host: &HostData) -> Section<Element> {
        let rules: Rc<[ModelCustomization]> = host.settings.model_customizations().into();
        let mut rows = Vec::new();
        for (index, rule) in rules.iter().enumerate() {
            let edit = Edit::open(Rc::clone(&rules), index)
                .expect("invariant: this model rule is in the displayed list");
            let button = self.button(
                format!("model-option-edit-{index}"),
                "Edit",
                ButtonTone::Neutral,
                false,
                Action::Open(host.instance(), Box::new(edit)),
            );
            let agent = rule
                .scope
                .harness
                .map_or("All agents", EngineId::display_name);
            let model = rule.scope.model.as_deref().unwrap_or("All models");
            let axis = axis_title(rule.axis);
            let mut summary = format!("{agent} / {model} / {axis} ({})", rule.native_id);
            if let Some(label) = &rule.label {
                summary.push_str(" → ");
                summary.push_str(label);
            }
            if let Some(meaning) = &rule.semantic {
                summary.push_str(" / Treat as ");
                summary.push_str(meaning_label(meaning));
            }
            if let Some(hidden) = rule.hidden {
                summary.push_str(if hidden { " / Hidden" } else { " / Shown" });
            }
            rows.push(Row::Accompanying(ui::row(
                self.theme,
                &rule.name,
                summary,
                Some(button),
            )));
        }
        if rows.is_empty() {
            rows.push(Row::Accompanying(ui::row(
                self.theme,
                "No custom rules",
                "Rename options, change what they mean or hide them in the model picker.",
                None,
            )));
        }
        let add = self.button(
            "model-option-add",
            "Add rule",
            ButtonTone::Primary,
            false,
            Action::Open(host.instance(), Box::new(Edit::add(rules))),
        );
        Section::rows("Model options", rows).action(Some(add))
    }

    fn selector(&self, form: &Form, catalog: &Catalog, field: Field) -> Element {
        let (value, options) = entries(catalog, form, field);
        let change = Rc::clone(self.emit);
        let emit = Rc::clone(self.emit);
        let button = Select::new(
            field.key(),
            *self.theme,
            Some(value),
            options,
            Rc::clone(&form.selects[&field]),
        )
        .label(field.title())
        .on_change(move |choice| change(ViewAction::ModelOptions(Action::Choose(choice))))
        .on_open_change(move |open| emit(ViewAction::ModelOptions(Action::Menu(open))))
        .build();
        ui::field(self.theme, field.title(), button)
    }

    fn input(&self, form: &Form, input: Input, label: &str, placeholder: &str) -> Element {
        let emit = Rc::clone(self.emit);
        let field =
            EditorController::from_shared(
                Rc::clone(&form.inputs[&input]),
                move |event| match event {
                    EditorEvent::PresentationChanged => {
                        emit(ViewAction::ModelOptions(Action::Redraw));
                    }
                    EditorEvent::Changed
                    | EditorEvent::SelectionChanged { .. }
                    | EditorEvent::List(_)
                    | EditorEvent::Submitted
                    | EditorEvent::ShiftSubmitted
                    | EditorEvent::PastedFiles { .. } => {}
                },
            )
            .element_with_notice_keyed(
                input.key(),
                Mode::SingleLine,
                self.theme,
                placeholder,
                true,
                false,
            );
        ui::field(self.theme, label, ui::input(self.theme, field))
    }

    fn fields(&self, form: &Form, catalog: &Catalog) -> Vec<Element> {
        let select = |field| self.selector(form, catalog, field);
        let mut cells = vec![select(Field::Engine), select(Field::Model)];
        if form.edit.model == Some(Id::Other) {
            cells.push(self.input(form, Input::Model, "Model ID", "Exact model ID"));
        }
        cells.push(select(Field::Axis));
        if !catalog.options().is_empty() || matches!(form.edit.option, Id::Known(_)) {
            cells.push(select(Field::Option));
        }
        if form.edit.option == Id::Other {
            cells.push(if form.edit.axis == ModelAxis::Compaction {
                self.input(form, Input::Option, "Compaction window", "Tokens")
            } else {
                self.input(form, Input::Option, "Option ID", "Exact option ID")
            });
        }
        cells.push(select(Field::Visibility));
        if !matches!(
            form.edit.axis,
            ModelAxis::Context | ModelAxis::Compaction | ModelAxis::Permission
        ) {
            cells.push(select(Field::Meaning));
        }
        cells.push(self.input(form, Input::Name, "Rule name", "Name this rule"));
        cells.push(self.input(
            form,
            Input::Label,
            "Picker label",
            "Keep the original label",
        ));
        if self.theme.form == editor_ui::form::Form::Narrow {
            return cells;
        }
        let mut rows = Vec::new();
        let mut cells = cells.into_iter();
        let column = |cell| {
            ui::stack_gap(0.0)
                .width(Length::Pct(50.0))
                .child(cell)
                .build()
        };
        while let Some(cell) = cells.next() {
            rows.push(match cells.next() {
                Some(right) => ui::inline(14.0)
                    .width(Length::Pct(100.0))
                    .child(column(cell))
                    .child(column(right))
                    .build(),
                None => cell,
            });
        }
        rows
    }

    fn position(&self, form: &Form, position: usize) -> Element {
        let count = form.edit.original.len();
        ui::inline(8.0)
            .child(ui::desc(
                self.theme,
                format!("Rule {} of {count}", position + 1),
            ))
            .child(self.button(
                "model-option-earlier",
                "Earlier",
                ButtonTone::Neutral,
                position == 0,
                Action::Reorder(Direction::Earlier),
            ))
            .child(self.button(
                "model-option-later",
                "Later",
                ButtonTone::Neutral,
                position + 1 == count,
                Action::Reorder(Direction::Later),
            ))
            .build()
    }

    fn confirmation(&self, name: &str) -> Section<Element> {
        let remove = Rc::clone(self.emit);
        let actions = ui::actions()
            .child(self.button(
                "model-option-keep",
                "Cancel",
                ButtonTone::Quiet,
                false,
                Action::Keep,
            ))
            .child(ui::carved(
                self.theme,
                "model-option-delete",
                CarvedTone::Danger,
                Content::Label("Delete".to_owned()),
                false,
                move || remove(ViewAction::ModelOptions(Action::Delete)),
            ))
            .build();
        Section::rows(
            "Delete rule?",
            vec![Row::Accompanying(ui::form_block(
                self.theme,
                vec![ui::label(self.theme, name), actions],
            ))],
        )
    }

    fn editor(&self, form: &Form, host: &HostData) -> Section<Element> {
        if matches!(form.state, State::Confirming)
            && let Some(original) = form.edit.previous()
        {
            return self.confirmation(&original.name);
        }
        let mut rows = self.fields(form, &form.catalog);
        let existing = matches!(form.edit.slot, Slot::Existing { .. });
        if let Slot::Existing { destination, .. } = form.edit.slot
            && form.edit.original.len() > 1
        {
            rows.push(self.position(form, destination));
        }
        let changed = host.settings.model_customizations() != form.edit.original.as_ref();
        if changed {
            rows.push(ui::callout(
                self.theme,
                Tone::Warning,
                EditError::Changed.to_string(),
            ));
        } else if let State::Problem(error) = &form.state {
            rows.push(ui::callout(self.theme, Tone::Danger, message(error)));
        }
        rows.push(
            ui::actions()
                .child(self.button(
                    "model-option-cancel",
                    "Cancel",
                    ButtonTone::Quiet,
                    false,
                    Action::Cancel,
                ))
                .child(self.button(
                    "model-option-save",
                    "Save",
                    ButtonTone::Primary,
                    changed,
                    Action::Save,
                ))
                .build(),
        );
        Section::rows(
            if existing { "Edit rule" } else { "New rule" },
            vec![Row::Accompanying(ui::form_block(self.theme, rows))],
        )
        .action(existing.then(|| {
            self.button(
                "model-option-remove",
                "Delete…",
                ButtonTone::Quiet,
                changed,
                Action::AskDelete,
            )
        }))
    }
}

fn message(error: &EditError) -> String {
    match error {
        EditError::Invalid(ModelCustomizationsError::BadName { .. }) => {
            "Use at most 256 bytes for each name, ID and label.".to_owned()
        }
        EditError::Invalid(ModelCustomizationsError::TooManyRules { .. }) => {
            "Remove a rule before adding another. The limit is 1,024.".to_owned()
        }
        EditError::Invalid(ModelCustomizationsError::ExecutionDomain { .. }) => {
            "Choose a meaning that matches this setting.".to_owned()
        }
        EditError::Invalid(
            ModelCustomizationsError::Decode(_) | ModelCustomizationsError::Version { .. },
        )
        | EditError::Changed
        | EditError::Name
        | EditError::Model
        | EditError::Option
        | EditError::Compaction
        | EditError::Unchanged
        | EditError::NotSaved
        | EditError::AtEdge => error.to_string(),
    }
}

pub(crate) fn sections(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let view = View { theme, emit };
    vec![match &controller.model_options {
        Some(form) => view.editor(form, host),
        None => view.list(host),
    }]
}
