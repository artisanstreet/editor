use super::{
    controller::SettingsController, engine_view, management, mcp_view, model_options,
    view::ViewAction,
};
use aqua_ui::element::{Element, Key};
use artisan_api::EngineId;
use editor_core::{Core, Screen, SettingsPage, SettingsSection};
use editor_ui::{
    dialog::{Dialog, DialogDismissReason, DialogHost},
    form::Form,
    theme::ArtisanTheme,
};
use std::rc::Rc;

pub const OWNER: &str = "settings-dialog";
const NARROW: f32 = 440.0;
const LIST: f32 = 560.0;
const WIDE: f32 = 680.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    EngineAccount(EngineId),
    McpServer { existing: bool },
    ModelRule { existing: bool },
    Account { title: &'static str, lists: bool },
}

impl Subject {
    const fn title(self) -> &'static str {
        match self {
            Self::EngineAccount(_) => "Add an account",
            Self::McpServer { existing: false } => "Add an MCP server",
            Self::McpServer { existing: true } => "Edit MCP server",
            Self::ModelRule { existing: false } => "Add a rule",
            Self::ModelRule { existing: true } => "Edit rule",
            Self::Account { title, .. } => title,
        }
    }

    const fn width(self) -> f32 {
        match self {
            Self::EngineAccount(_) | Self::Account { lists: false, .. } => NARROW,
            Self::Account { lists: true, .. } => LIST,
            Self::McpServer { .. } | Self::ModelRule { .. } => WIDE,
        }
    }

    fn dismiss(self, reason: DialogDismissReason) -> ViewAction {
        match self {
            Self::EngineAccount(engine) => ViewAction::DismissEngineAccount(engine, reason),
            Self::McpServer { .. } => ViewAction::McpCancel,
            Self::ModelRule { .. } => ViewAction::ModelOptions(model_options::Action::Cancel),
            Self::Account { .. } => ViewAction::Manage(management::Action::Dismiss),
        }
    }
}

struct OpenForm {
    subject: Subject,
    content: Element,
    focus: Option<String>,
}

fn open_form(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<OpenForm> {
    let Screen::Settings(page) = core.screen() else {
        return None;
    };
    if controller.shows(core, SettingsPage::Account)
        && core.account().profile().is_some()
        && let Some(edit) = &controller.management.edit
    {
        return Some(OpenForm {
            subject: Subject::Account {
                title: management::title(edit),
                lists: edit.lists(),
            },
            content: management::form(controller, core, theme, emit, edit),
            focus: controller
                .management
                .field
                .is_some()
                .then(|| "account-field".to_owned()),
        });
    }
    let host = core.active_host().filter(|host| host.outage().is_none())?;
    let section = |section| controller.shows(core, SettingsPage::Section(section));
    if (section(SettingsSection::McpServers) || controller.shows(core, SettingsPage::Extensions))
        && let Some(editing) = &controller.extensions.editing
    {
        return Some(OpenForm {
            subject: Subject::McpServer {
                existing: matches!(editing, super::extensions::McpEditing::Existing(_)),
            },
            content: mcp_view::form(controller, theme, Rc::clone(emit)),
            focus: Some("settings-mcp-field-0".to_owned()),
        });
    }
    if section(SettingsSection::ModelOptions)
        && let Some(form) = &controller.model_options
    {
        return Some(OpenForm {
            subject: Subject::ModelRule {
                existing: form.edits_existing(),
            },
            content: model_options::form(form, host, theme, emit),
            focus: None,
        });
    }
    EngineId::ALL
        .into_iter()
        .filter(|engine| controller.searching() || page.parent() == SettingsPage::Engine(*engine))
        .find_map(|engine| {
            let status = host.engines.get(&engine)?;
            let (content, focus) = engine_view::add_account_form(controller, status, theme, emit)?;
            Some(OpenForm {
                subject: Subject::EngineAccount(engine),
                content,
                focus,
            })
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Mounting {
    Settled,
    AwaitingSettings,
}

#[derive(Default, Debug)]
pub struct FormDialog {
    mounted: Option<(Subject, DialogHost)>,
}

impl FormDialog {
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
    ) -> Mounting {
        let Some(form) = open_form(controller, core, theme, emit) else {
            self.dispose(app);
            return Mounting::Settled;
        };
        let content = form.content;
        if let Some((subject, dialog)) = &self.mounted
            && *subject == form.subject
            && dialog.is_open(app)
        {
            dialog.set_theme(*theme);
            if let Err(error) = dialog.refresh_content(app, content) {
                tracing::warn!(subject = ?form.subject, error = %diagnostics::chain(&error), "could not refresh a settings form");
            }
            return Mounting::Settled;
        }
        self.dispose(app);
        let Some(owner) = app
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(Key::from(OWNER)))
            .filter(|owner| app.tree().rect(*owner).is_some())
        else {
            return Mounting::AwaitingSettings;
        };
        let send = Rc::clone(emit);
        let subject = form.subject;
        let panel = Dialog::new("settings-form-dialog", *theme, subject.title(), content)
            .stacked()
            .max_width(subject.width())
            .on_dismiss(move |reason| send(subject.dismiss(reason)));
        match DialogHost::open(app, owner, panel) {
            Ok(dialog) => {
                self.mounted = Some((subject, dialog));
                if theme.form != Form::Narrow
                    && let Some(field) = form.focus
                {
                    app.focus_key(field.as_str());
                }
            }
            Err(error) => {
                tracing::warn!(?subject, error = %diagnostics::chain(&error), "could not open a settings form");
            }
        }
        Mounting::Settled
    }
}
