use super::{Core, Gear, ViewAction, ui};
use crate::settings::controller::SettingsController;
use aqua_ui::element::{Element, Key};
use artisan_account::network::machine_label::MachineLabel;
use editor_core::AccountMachine;
use editor_ui::{
    dialog::{Dialog, DialogHost},
    kit::{ButtonTone, Space, Spaced},
    text::{
        Editor, Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

const INPUT: &str = "settings-computer-name";

pub(crate) struct Renaming {
    machine: String,
    name: Rc<RefCell<Editor>>,
}

impl Renaming {
    fn label(&self) -> Option<MachineLabel> {
        MachineLabel::parse(self.name.borrow().text())
    }
}

fn machine_of(core: &Core, id: &str) -> Option<AccountMachine> {
    core.account()
        .machines()
        .into_iter()
        .find(|machine| machine.id == id)
}

impl SettingsController {
    pub(crate) fn open_rename(&mut self, core: &Core, machine: String) {
        self.renaming = machine_of(core, &machine).map(|known| {
            let mut name = Editor::new(&known.label, Mode::SingleLine);
            name.select_all();
            Renaming {
                machine,
                name: Rc::new(RefCell::new(name)),
            }
        });
    }

    pub(crate) fn save_rename(&mut self, core: &mut Core) {
        let Some(label) = self.renaming.as_ref().and_then(Renaming::label) else {
            return;
        };
        let Some(Renaming { machine, .. }) = self.renaming.take() else {
            return;
        };
        if machine_of(core, &machine).is_some_and(|known| known.label != label.as_str()) {
            core.account_mut().rename_machine(machine, label);
        }
    }
}

#[derive(Default, Debug)]
pub struct RenameDialog {
    mounted: Option<(String, DialogHost)>,
}

impl RenameDialog {
    pub fn dispose(&mut self, app: &mut aqua::UiApp) {
        if let Some((_, dialog)) = self.mounted.take() {
            dialog.dispose(app);
        }
    }

    pub fn mount(
        &mut self,
        app: &mut aqua::UiApp,
        controller: &SettingsController,
        core: &Core,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) {
        let Some(renaming) = &controller.renaming else {
            self.dispose(app);
            return;
        };
        if machine_of(core, &renaming.machine).is_none() {
            self.dispose(app);
            emit(ViewAction::CancelComputerRename);
            return;
        }
        let content = content(renaming, theme, emit);
        if let Some((machine, dialog)) = &self.mounted
            && *machine == renaming.machine
            && dialog.is_open(app)
        {
            dialog.set_theme(*theme);
            if let Err(error) = dialog.refresh_content(app, content) {
                tracing::warn!(error = %diagnostics::chain(&error), "could not refresh the rename dialog");
            }
            return;
        }
        self.dispose(app);
        let gear = Gear::Computer(renaming.machine.clone()).key();
        let Some(owner) = app
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(Key::from(gear)))
        else {
            emit(ViewAction::CancelComputerRename);
            return;
        };
        let send = Rc::clone(emit);
        let panel = Dialog::new(
            "settings-computer-rename",
            *theme,
            "Rename computer",
            content,
        )
        .stacked()
        .max_width(480.0)
        .on_dismiss(move |_| send(ViewAction::CancelComputerRename));
        match DialogHost::open(app, owner, panel) {
            Ok(dialog) => {
                let input = aqua_ui::tree::hash_key(Key::from(INPUT));
                if let Some(node) = app.tree().sole_node_with_key(input) {
                    app.tree_mut().set_focused(Some(node));
                }
                self.mounted = Some((renaming.machine.clone(), dialog));
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open the rename dialog");
                emit(ViewAction::CancelComputerRename);
            }
        }
    }
}

fn content(renaming: &Renaming, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let send = Rc::clone(emit);
    let editor =
        EditorController::from_shared(Rc::clone(&renaming.name), move |event| match event {
            EditorEvent::Changed | EditorEvent::PresentationChanged => {
                send(ViewAction::ComputerNameEdited);
            }
            EditorEvent::Submitted | EditorEvent::CommandSubmitted => {
                send(ViewAction::SaveComputerRename);
            }
            EditorEvent::SelectionChanged { .. }
            | EditorEvent::List(_)
            | EditorEvent::PastedFiles { .. } => {}
        });
    let input = ui::input(
        theme,
        editor.element_with_notice_keyed(
            INPUT,
            Mode::SingleLine,
            theme,
            "Computer name",
            true,
            false,
        ),
    );
    let (cancel, save) = (Rc::clone(emit), Rc::clone(emit));
    ui::stack_gap(16.0)
        .padded(Space::S8)
        .child(input)
        .child(
            ui::actions()
                .child(ui::button(
                    theme,
                    "settings-computer-rename-cancel",
                    "Cancel",
                    ButtonTone::Neutral,
                    false,
                    move || cancel(ViewAction::CancelComputerRename),
                ))
                .child(ui::button(
                    theme,
                    "settings-computer-rename-save",
                    "Save",
                    ButtonTone::Primary,
                    renaming.label().is_none(),
                    move || save(ViewAction::SaveComputerRename),
                ))
                .build(),
        )
        .build()
}
