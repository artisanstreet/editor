use super::{ADD, ViewAction, ui};
use crate::settings::{controller::SettingsController, ui::Ink};
use aqua_ui::element::{Element, Key};
use editor_core::{Core, Screen, SettingsPage};
use editor_ui::{
    dialog::{Dialog, DialogHost},
    kit::{ButtonTone, Space, Spaced},
    theme::ArtisanTheme,
};
use std::{collections::BTreeSet, rc::Rc};

const INSTALL: &str =
    "curl -fsSL https://github.com/artisanstreet/editor/releases/latest/download/install.sh | sh";
const SIGN_IN: &str = "ae account login";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComputerAction {
    Add,
    Close,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum AddingComputer {
    #[default]
    Closed,
    Waiting {
        known: BTreeSet<String>,
    },
}

fn machine_ids(core: &Core) -> BTreeSet<String> {
    core.account()
        .machines()
        .into_iter()
        .map(|machine| machine.id)
        .collect()
}

impl AddingComputer {
    fn waiting(core: &Core) -> Self {
        Self::Waiting {
            known: machine_ids(core),
        }
    }

    pub(crate) fn sync(&mut self, core: &Core) {
        if let Self::Waiting { known } = self
            && (!matches!(core.screen(), Screen::Settings(SettingsPage::Hosts))
                || !machine_ids(core).is_subset(known))
        {
            *self = Self::Closed;
        }
    }
}

impl SettingsController {
    pub(crate) fn computer_action(&mut self, core: &Core, action: ComputerAction) {
        self.adding_computer = match action {
            ComputerAction::Add => AddingComputer::waiting(core),
            ComputerAction::Close => AddingComputer::Closed,
        };
    }
}

fn instructions(theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let words = |value: &str| ui::typed(theme, ui::DESC, Ink::Muted, value);
    let installed = ui::inline(5.0)
        .child(words("Already has Artisan? Run"))
        .child(ui::code_pill(theme, SIGN_IN))
        .child(words("instead."))
        .build();
    let send = Rc::clone(emit);
    let copy = ui::button(
        theme,
        "settings-computer-copy",
        "Copy command",
        ButtonTone::Primary,
        false,
        move || send(ViewAction::CopyText(INSTALL.to_owned())),
    );
    ui::stack_gap(16.0)
        .padded(Space::S8)
        .child(ui::desc(
            theme,
            "Run this on the other computer and sign in to your account. It connects here by itself.",
        ))
        .child(ui::command(theme, INSTALL))
        .child(installed)
        .child(ui::actions().child(copy).build())
        .build()
}

#[derive(Default, Debug)]
pub struct ComputerDialog {
    mounted: Option<DialogHost>,
}

impl ComputerDialog {
    pub fn dispose(&mut self, app: &mut aqua::UiApp) {
        if let Some(dialog) = self.mounted.take() {
            dialog.dispose(app);
        }
    }

    pub fn sync(&self, app: &mut aqua::UiApp) {
        if let Some(dialog) = &self.mounted {
            dialog.sync(app);
        }
    }

    pub fn mount(
        &mut self,
        app: &mut aqua::UiApp,
        controller: &SettingsController,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) {
        if controller.adding_computer == AddingComputer::Closed {
            self.dispose(app);
            return;
        }
        let content = instructions(theme, emit);
        if let Some(dialog) = &self.mounted
            && dialog.is_open(app)
        {
            dialog.set_theme(*theme);
            if let Err(error) = dialog.refresh_content(app, content) {
                tracing::warn!(error = %diagnostics::chain(&error), "could not refresh the add computer dialog");
            }
            return;
        }
        self.dispose(app);
        let Some(owner) = app
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(Key::from(ADD)))
        else {
            return;
        };
        let send = Rc::clone(emit);
        let panel = Dialog::new(
            "settings-computer-dialog",
            *theme,
            "Add a computer",
            content,
        )
        .max_width(424.0)
        .on_dismiss(move |_| send(ViewAction::Computer(ComputerAction::Close)));
        match DialogHost::open(app, owner, panel) {
            Ok(dialog) => self.mounted = Some(dialog),
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open the add computer dialog");
                emit(ViewAction::Computer(ComputerAction::Close));
            }
        }
    }
}
