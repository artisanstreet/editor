use super::{ADD, ViewAction, ui};
use crate::settings::{controller::SettingsController, ui::Ink};
use aqua_ui::element::{Element, Key};
use editor_core::{ComputerPairing, Core};
use editor_ui::{
    dialog::{Dialog, DialogHost},
    kit::{ButtonTone, Space, Spaced},
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::rc::Rc;

pub(crate) const CODE: &str = "settings-computer-code";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComputerAction {
    Add,
    CodeChanged,
    Pair,
    Close,
}

const CODE_LENGTH: usize = 8;

fn typed_code(text: &str) -> String {
    let mut code = artisan_account::normalise_code(text);
    code.truncate(CODE_LENGTH);
    code
}

fn run_pair(theme: &ArtisanTheme) -> Element {
    let words = |value: &str| ui::typed(theme, ui::DESC, Ink::Muted, value);
    ui::inline(5.0)
        .child(words("Run"))
        .child(ui::code_pill(theme, "ae pair"))
        .child(words("on the other computer, then enter its code."))
        .build()
}

impl SettingsController {
    pub(crate) fn computer_action(&self, core: &mut Core, action: ComputerAction) {
        match action {
            ComputerAction::Add => self.add_computer(core),
            ComputerAction::CodeChanged => self.computer_code_changed(core),
            ComputerAction::Pair => self.pair_computer(core),
            ComputerAction::Close => core.account_mut().close_computer_pairing(),
        }
    }

    fn add_computer(&self, core: &mut Core) {
        self.computer_code.borrow_mut().set_text("");
        core.account_mut().open_computer_pairing();
    }

    fn computer_code_changed(&self, core: &mut Core) {
        let mut editor = self.computer_code.borrow_mut();
        let typed = typed_code(editor.text());
        if typed != editor.text() {
            editor.set_text(&typed);
        }
        drop(editor);
        core.account_mut().retype_computer_code();
    }

    fn pair_computer(&self, core: &mut Core) {
        let typed = self.computer_code.borrow().text().to_owned();
        if typed.len() == CODE_LENGTH {
            core.account_mut().pair_computer(&typed);
        }
    }

    fn computer_code_input(&self, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
        let state = Rc::clone(&self.computer_code);
        let caret = Rc::clone(&state);
        let send = Rc::clone(emit);
        let field = EditorController::from_shared(Rc::clone(&state), move |event| match event {
            EditorEvent::Submitted => send(ViewAction::Computer(ComputerAction::Pair)),
            EditorEvent::Changed => send(ViewAction::Computer(ComputerAction::CodeChanged)),
            EditorEvent::SelectionChanged { range, .. } => {
                let mut editor = caret.borrow_mut();
                let end = editor.text().len();
                if range.is_empty() && range.end != end {
                    editor.set_selection(end..end, false);
                }
            }
            EditorEvent::PresentationChanged
            | EditorEvent::List(_)
            | EditorEvent::PastedFiles { .. } => {}
        })
        .element_with_notice_keyed(
            CODE,
            Mode::SingleLine,
            theme,
            "Pairing code",
            true,
            false,
        );
        ui::otp_input(theme, state.borrow().text(), CODE_LENGTH, field)
    }

    fn computer_pairing(
        &self,
        pairing: &ComputerPairing,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> Option<Element> {
        let typed = self.computer_code.borrow().text().to_owned();
        let shown = || {
            let (first, last) = typed.split_at(CODE_LENGTH / 2);
            ui::otp(theme, &format!("{first}-{last}"))
        };
        let (instruction, code, label, ready) = match pairing {
            ComputerPairing::Closed => return None,
            ComputerPairing::Entering | ComputerPairing::Failed(_) => (
                run_pair(theme),
                self.computer_code_input(theme, emit),
                "Add computer",
                typed.len() == CODE_LENGTH,
            ),
            ComputerPairing::Claiming => (run_pair(theme), shown(), "Checking…", false),
            ComputerPairing::AwaitingApproval => (
                ui::desc(
                    theme,
                    "Code accepted. Approve your account on the other computer to finish.",
                ),
                shown(),
                "Waiting…",
                false,
            ),
        };
        let problem = match pairing {
            ComputerPairing::Failed(problem) => {
                Some(ui::problem(theme, "settings-computer-pair-error", problem).build())
            }
            ComputerPairing::Closed
            | ComputerPairing::Entering
            | ComputerPairing::Claiming
            | ComputerPairing::AwaitingApproval => None,
        };
        let send = Rc::clone(emit);
        let submit = ui::button(
            theme,
            "settings-computer-pair",
            label,
            ButtonTone::Primary,
            !ready,
            move || send(ViewAction::Computer(ComputerAction::Pair)),
        );
        Some(
            ui::stack_gap(16.0)
                .padded(Space::S8)
                .child(instruction)
                .child(code)
                .children(problem)
                .child(ui::actions().child(submit).build())
                .build(),
        )
    }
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
        core: &Core,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) {
        let Some(content) =
            controller.computer_pairing(core.account().computer_pairing(), theme, emit)
        else {
            self.dispose(app);
            return;
        };
        if let Some(dialog) = &self.mounted
            && dialog.is_open(app)
        {
            dialog.set_theme(*theme);
            if let Err(error) = dialog.refresh_content(app, content) {
                tracing::warn!(error = %diagnostics::chain(&error), "could not refresh computer pairing");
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
            Ok(dialog) => {
                self.mounted = Some(dialog);
                app.focus_key(CODE);
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open computer pairing");
                emit(ViewAction::Computer(ComputerAction::Close));
            }
        }
    }
}
