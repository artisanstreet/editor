use super::{controller::SettingsController, ui, view::ViewAction};
use aqua_ui::element::Element;
use artisan_api::{EngineCommand, EngineId, EngineStatus, Secret, VaultAction, VaultStatus};
use editor_core::{Core, Problem, SettingsPage, SettingsSection};
use editor_ui::{
    kit::ButtonTone,
    text::{
        Editor, Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Edit,
    SetupToken,
    Save,
    Cancel,
    Pause,
    Resume,
    Remove,
    ConfirmRemoval,
}

enum Draft {
    Key {
        field: Rc<RefCell<Editor>>,
        setup_token: bool,
    },
    Removal,
}

pub(crate) struct Form {
    engine: EngineId,
    account: String,
    status: VaultStatus,
    draft: Draft,
}

fn account(core: &Core) -> Option<&str> {
    let host = core.active_host()?;
    let profile = core.account().profile()?;
    profile
        .machines
        .iter()
        .any(|machine| machine.id == host.id.0 && machine.revoked_at.is_none())
        .then_some(profile.account_id.as_str())
}

fn field_key(engine: EngineId, setup_token: bool) -> String {
    format!("settings-vault-key-{engine}-{setup_token}")
}

impl Form {
    pub(crate) fn editor(&self) -> Option<(String, Rc<RefCell<Editor>>)> {
        match &self.draft {
            Draft::Key { field, setup_token } => {
                Some((field_key(self.engine, *setup_token), Rc::clone(field)))
            }
            Draft::Removal => None,
        }
    }

    pub(crate) fn current(&self, core: &Core, page: SettingsPage) -> bool {
        page.shows(SettingsSection::Account(self.engine))
            && account(core) == Some(self.account.as_str())
            && core
                .active_host()
                .and_then(|host| host.engines.get(&self.engine))
                .and_then(|status| status.vault)
                == Some(self.status)
    }
}

pub(crate) fn handle(
    controller: &mut SettingsController,
    core: &Core,
    engine: EngineId,
    action: Action,
) {
    let Some(account) = account(core) else { return };
    let Some(status) = core
        .active_host()
        .and_then(|host| host.engines.get(&engine))
        .and_then(|status| status.vault)
    else {
        return;
    };
    if controller.engines.busy.contains(&engine) || status == VaultStatus::Blocked {
        return;
    }
    controller.engines.errors.remove(&engine);
    let active =
        controller.engines.vault.as_ref().filter(|form| {
            form.engine == engine && form.account == account && form.status == status
        });
    let operation = match action {
        Action::Edit | Action::SetupToken | Action::Remove => {
            controller.engines.api_key = None;
            let draft = if action == Action::Remove {
                Draft::Removal
            } else {
                Draft::Key {
                    field: Rc::new(RefCell::new(Editor::new("", Mode::SingleLine))),
                    setup_token: action == Action::SetupToken,
                }
            };
            controller.engines.vault = Some(Form {
                engine,
                account: account.to_owned(),
                status,
                draft,
            });
            return;
        }
        Action::Cancel => {
            controller.engines.vault = None;
            return;
        }
        Action::Save => {
            let Some(Draft::Key { field, setup_token }) = active.map(|form| &form.draft) else {
                return;
            };
            let key = Secret::from(field.borrow().text().trim());
            if !(1..=16384).contains(&key.expose().len())
                || !key.expose().bytes().all(|byte| byte.is_ascii_graphic())
            {
                controller
                    .engines
                    .errors
                    .insert(engine, Problem::new("Enter one key without spaces."));
                return;
            }
            field.borrow_mut().set_text("");
            VaultAction::Save {
                key,
                setup_token: *setup_token,
            }
        }
        Action::ConfirmRemoval => {
            if !matches!(active.map(|form| &form.draft), Some(Draft::Removal)) {
                return;
            }
            VaultAction::Remove
        }
        Action::Pause => VaultAction::Pause,
        Action::Resume => VaultAction::Resume,
    };
    controller.engines.vault = None;
    controller.engine_action(
        core,
        engine,
        EngineCommand::Vault {
            account_id: account.to_owned(),
            operation,
        },
    );
}

fn provider(engine: EngineId) -> &'static str {
    match engine {
        EngineId::Codex => "OpenAI API key",
        EngineId::Claude => "Anthropic API key",
        EngineId::OpenCode => "OpenCode Zen API key",
        EngineId::Antigravity => "Gemini API key",
    }
}

fn input(
    theme: &ArtisanTheme,
    engine: EngineId,
    field: &Rc<RefCell<Editor>>,
    setup_token: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let send = Rc::clone(emit);
    let editor = EditorController::from_shared(Rc::clone(field), move |event| match event {
        EditorEvent::Submitted => send(ViewAction::Vault(engine, Action::Save)),
        EditorEvent::Changed | EditorEvent::PresentationChanged => {
            send(ViewAction::EnginePresentationChanged);
        }
        EditorEvent::SelectionChanged { .. }
        | EditorEvent::List(_)
        | EditorEvent::PastedFiles { .. } => {}
    })
    .password();
    let name = if setup_token {
        "Claude setup token"
    } else {
        provider(engine)
    };
    ui::field(
        theme,
        name,
        ui::input(
            theme,
            editor.element_with_notice_keyed(
                field_key(engine, setup_token),
                Mode::SingleLine,
                theme,
                if setup_token {
                    "Paste the token from claude setup-token"
                } else {
                    "Paste your API key"
                },
                true,
                false,
            ),
        ),
    )
}

fn description(engine: EngineId, state: VaultStatus) -> (&'static str, &'static str) {
    match state {
        VaultStatus::Empty => (
            provider(engine),
            "Save an encrypted key for all your enrolled computers. Local accounts take precedence.",
        ),
        VaultStatus::Waiting => (
            "Waiting for access",
            "Open Editor on another computer with this key, unlock Passwords or use ae vault recovery restore.",
        ),
        VaultStatus::Saved => (
            "Key saved",
            "Your enrolled computers use this key when no local account is connected.",
        ),
        VaultStatus::Paused => (
            "Paused on this computer",
            "Your other computers can still use the saved key.",
        ),
        VaultStatus::Blocked => (
            "Access blocked",
            "Allow this computer in Artisan Passwords to use saved keys.",
        ),
    }
}

pub(crate) fn section(
    controller: &SettingsController,
    core: &Core,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let account = account(core)?;
    let state = status.vault?;
    let engine = status.engine;
    let busy = controller.engines.busy.contains(&engine);
    let button = |action: Action, label: &'static str, tone| {
        let send = Rc::clone(emit);
        ui::button(
            theme,
            format!("settings-vault-{engine}-{action:?}"),
            label,
            tone,
            busy,
            move || {
                send(ViewAction::Vault(engine, action));
            },
        )
    };
    let draft = controller
        .engines
        .vault
        .as_ref()
        .filter(|form| form.engine == engine && form.account == account && form.status == state)
        .map(|form| &form.draft);
    let body = match draft {
        Some(Draft::Key { field, setup_token }) => ui::form_block(
            theme,
            vec![
                input(theme, engine, field, *setup_token, emit),
                ui::row_of(
                    theme,
                    ui::desc(theme, "Encrypted for your enrolled computers."),
                    Some(
                        ui::actions()
                            .child(button(Action::Cancel, "Cancel", ButtonTone::Quiet))
                            .child(button(Action::Save, "Save to vault", ButtonTone::Primary))
                            .build(),
                    ),
                    true,
                ),
            ],
        ),
        Some(Draft::Removal) => ui::row(
            theme,
            "Remove this key from the vault?",
            "Your computers will stop using it when they sync. The provider key remains valid.",
            Some(
                ui::actions()
                    .child(button(Action::Cancel, "Cancel", ButtonTone::Quiet))
                    .child(button(
                        Action::ConfirmRemoval,
                        "Remove key",
                        ButtonTone::Neutral,
                    ))
                    .build(),
            ),
        ),
        None => {
            let (title, detail) = description(engine, state);
            let control = (state != VaultStatus::Blocked).then(|| {
                let mut actions = ui::actions();
                if state != VaultStatus::Empty {
                    actions = actions.child(button(Action::Remove, "Remove…", ButtonTone::Quiet));
                }
                if state == VaultStatus::Saved {
                    actions =
                        actions.child(button(Action::Pause, "Pause here", ButtonTone::Neutral));
                }
                if state == VaultStatus::Paused {
                    actions = actions.child(button(Action::Resume, "Resume", ButtonTone::Primary));
                }
                if engine == EngineId::Claude {
                    actions = actions.child(button(
                        Action::SetupToken,
                        "Setup token…",
                        ButtonTone::Neutral,
                    ));
                }
                actions
                    .child(if state == VaultStatus::Empty {
                        button(Action::Edit, "Add key…", ButtonTone::Primary)
                    } else {
                        button(Action::Edit, "Replace key…", ButtonTone::Neutral)
                    })
                    .build()
            });
            ui::row(theme, title, detail, control)
        }
    };
    Some(ui::section(
        theme,
        "Artisan Editor Vault",
        None,
        ui::card(theme, vec![body]),
    ))
}
