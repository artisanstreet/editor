use super::{Action, Change, Emit, Field, Form, HostData, OptionValue, Picker, ViewAction};
use crate::settings::{
    search::{Detail, Row, Section},
    ui,
};
use aqua_ui::{
    element::{Element, Scroll},
    style::Length,
};
use editor_ui::{
    kit::{ButtonTone, Space},
    select::{Select, SelectEntry, SelectState},
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

pub(super) type Setting = Row<Element>;
pub(super) type Group = Section<Element>;

pub(super) struct Panel<'a> {
    pub form: &'a Form,
    pub host: &'a HostData,
    pub theme: &'a ArtisanTheme,
    pub emit: &'a Emit,
}

impl Field {
    pub(super) const fn mode(self) -> Mode {
        match self {
            Self::Personality | Self::Project | Self::Instructions => Mode::Document,
            Self::Pearl
            | Self::Name
            | Self::Limit
            | Self::ProjectLimit
            | Self::Background
            | Self::Metered
            | Self::Budget
            | Self::Reserve => Mode::SingleLine,
        }
    }
    const fn key(self) -> &'static str {
        match self {
            Self::Pearl => "pearl",
            Self::Name => "name",
            Self::Personality => "personality",
            Self::Project => "project",
            Self::Instructions => "instructions",
            Self::Limit => "role-limit",
            Self::ProjectLimit => "project-limit",
            Self::Background => "background",
            Self::Metered => "metered",
            Self::Budget => "budget",
            Self::Reserve => "reserve",
        }
    }
}

pub(super) fn row(
    label: impl Into<String>,
    hint: impl Into<String>,
    control: Option<Element>,
) -> Setting {
    Row::described(label, "", hint, Detail::Shown, control)
}

pub(super) fn send(emit: &Emit, change: Change) {
    emit(ViewAction::Daemon(Action::Select(OptionValue::Change(
        change,
    ))));
}

impl Panel<'_> {
    pub(super) fn button(&self, id: impl Into<String>, label: &str, action: Action) -> Element {
        let emit = Rc::clone(self.emit);
        ui::button(
            self.theme,
            id,
            label,
            ButtonTone::Neutral,
            false,
            move || emit(ViewAction::Daemon(action.clone())),
        )
    }

    pub(super) fn select(
        &self,
        key: &'static str,
        placeholder: &str,
        selected: Option<OptionValue>,
        entries: Vec<SelectEntry<OptionValue>>,
    ) -> Element {
        let mut pickers = self.form.pickers.borrow_mut();
        let picker = pickers.entry(key).or_insert_with(|| Picker {
            selected: None,
            entries: Vec::new(),
            state: Rc::new(RefCell::new(SelectState::new(web_time::Instant::now()))),
        });
        picker.selected.clone_from(&selected);
        picker.entries.clone_from(&entries);
        let change = Rc::clone(self.emit);
        let emit = Rc::clone(self.emit);
        Select::new(
            key,
            *self.theme,
            selected,
            entries,
            Rc::clone(&picker.state),
        )
        .label(placeholder.to_owned())
        .on_change(move |value| change(ViewAction::Daemon(Action::Select(value))))
        .on_open_change(move |open| emit(ViewAction::Daemon(Action::Open(key, open))))
        .build()
    }

    pub(super) fn scope(&self, key: &'static str) -> Setting {
        let mut entries = vec![SelectEntry::item(OptionValue::Scope(None), "All projects")];
        let mut projects = self
            .host
            .projects
            .values()
            .filter(|project| !project.removed && !project.id.is_scratch())
            .collect::<Vec<_>>();
        projects.sort_by_key(|project| &project.name);
        entries.extend(projects.into_iter().map(|project| {
            SelectEntry::item(
                OptionValue::Scope(Some(project.id.clone())),
                project.name.clone(),
            )
        }));
        row(
            "Apply to",
            "",
            Some(self.select(
                key,
                "All projects",
                Some(OptionValue::Scope(self.form.scope.clone())),
                entries,
            )),
        )
    }

    pub(super) fn errors(&self) -> Vec<Group> {
        self.form
            .error
            .as_ref()
            .map(|message| Section::rows("Needs attention", vec![row(message, "", None)]))
            .into_iter()
            .collect()
    }

    pub(super) fn edit(&self, field: Field, label: &str, hint: &str, value: &str) -> Setting {
        let Some(editing) = self
            .form
            .editing
            .as_ref()
            .filter(|edit| edit.field == field)
        else {
            let button = self.button(
                format!("daemon-edit-{}", field.key()),
                "Edit",
                Action::Begin(field, value.to_owned()),
            );
            let summary = if value.is_empty() {
                hint.to_owned()
            } else if field.mode() == Mode::SingleLine && field != Field::Name {
                format!("{value}  {hint}")
            } else {
                let mut preview = value.split_whitespace().collect::<Vec<_>>().join(" ");
                if preview.len() > 220 {
                    preview.truncate(preview.floor_char_boundary(220));
                    preview.push('…');
                }
                preview
            };
            return row(label, summary, Some(button));
        };
        let emit = Rc::clone(self.emit);
        let editor =
            EditorController::from_shared(Rc::clone(&editing.input), move |event| match event {
                EditorEvent::Changed | EditorEvent::PresentationChanged => {
                    emit(ViewAction::Daemon(Action::Edited));
                }
                EditorEvent::Submitted if field.mode() == Mode::SingleLine => {
                    emit(ViewAction::Daemon(Action::Save));
                }
                EditorEvent::SelectionChanged { .. }
                | EditorEvent::Submitted
                | EditorEvent::List(_)
                | EditorEvent::PastedFiles { .. } => {}
            });
        let input = editor
            .element_with_chrome(field.mode(), self.theme, hint, true, false)
            .with_key("settings-daemon-field");
        let input = if field.mode() == Mode::SingleLine {
            input
        } else {
            Scroll::new()
                .preserve_offset(true)
                .height(Length::Px(ui::CONTROL_WIDTH))
                .child(input)
                .build()
                .with_key("settings-daemon-input")
        };
        let save = Rc::clone(self.emit);
        Row::custom(
            label,
            "",
            vec![ui::block(
                ui::stack(Space::S12)
                    .child(ui::label(self.theme, label))
                    .child(ui::desc(self.theme, hint))
                    .child(input)
                    .child(
                        ui::actions()
                            .child(self.button("daemon-edit-cancel", "Cancel", Action::Cancel))
                            .child(ui::button(
                                self.theme,
                                "daemon-edit-save",
                                "Save",
                                ButtonTone::Primary,
                                false,
                                move || save(ViewAction::Daemon(Action::Save)),
                            ))
                            .build(),
                    )
                    .build(),
            )],
        )
    }
}
