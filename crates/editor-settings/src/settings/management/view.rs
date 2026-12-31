use super::super::{
    account_view::editor,
    controller::SettingsController,
    search::{self, Row, Section, Terms},
    ui::{self, Value},
    view::ViewAction,
};
use super::{Action, Edit, Form, Method};
use aqua_core::TextPurpose;
use aqua_ui::element::{Element, Media};
use artisan_account::network::{
    AccountProfile,
    settings::{Deletion, MethodState, Session, Settings},
};
use chrono::{DateTime, FixedOffset};
use editor_core::{Core, Problem, account::AUTH_ORIGIN};
use editor_ui::{
    carved::button::{Content, Tone},
    kit::ButtonTone,
    local_time,
    scroll_edge::ScrollEdges,
    text::Editor,
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

const PICTURE_BUTTON: f32 = 74.0;

struct Page<'a> {
    form: &'a Form,
    list_edges: &'a ScrollEdges,
    core: &'a Core,
    theme: &'a ArtisanTheme,
    emit: &'a Rc<dyn Fn(ViewAction)>,
    #[cfg(target_arch = "wasm32")]
    wake: aqua::mailbox::Sender<()>,
}

fn label(method: Method) -> &'static str {
    match method {
        Method::Email => "Email link",
        Method::Github => "GitHub",
        Method::Google => "Google",
    }
}

struct Labels {
    title: &'static str,
    description: &'static str,
    save: &'static str,
}

const fn labels(edit: &Edit) -> Labels {
    match edit {
        Edit::Name => Labels {
            title: "Name",
            description: "How people see your name across Artisan Street.",
            save: "Save",
        },
        Edit::Username => Labels {
            title: "Username",
            description: "Use letters, numbers, underscores or hyphens.",
            save: "Save",
        },
        Edit::Phone => Labels {
            title: "Phone number",
            description: "Include the country code or leave blank to remove the number.",
            save: "Save",
        },
        Edit::Picture => Labels {
            title: "Profile picture",
            description: "Adjust the crop before saving.",
            save: "Save",
        },
        Edit::Enroll => Labels {
            title: "Set up two-step sign-in",
            description: "Scan this code in your authenticator, save the recovery codes somewhere safe, then enter the six-digit code.",
            save: "Verify",
        },
        Edit::TurnOff => Labels {
            title: "Turn off two-step sign-in?",
            description: "Enter the six-digit code from your authenticator.",
            save: "Turn off",
        },
        Edit::Unlink(Method::Email) => Labels {
            title: "Turn off email sign-in?",
            description: "You won’t be able to use this method to sign in until you turn it on again.",
            save: "Turn off",
        },
        Edit::Unlink(Method::Google) => Labels {
            title: "Unlink Google?",
            description: "You won’t be able to use this method to sign in until you link it again.",
            save: "Unlink",
        },
        Edit::Unlink(Method::Github) => Labels {
            title: "Unlink GitHub?",
            description: "You won’t be able to use this method to sign in until you link it again.",
            save: "Unlink",
        },
        Edit::Passkeys => Labels {
            title: "Passkeys",
            description: "",
            save: "",
        },
        Edit::AddPasskey => Labels {
            title: "Add a passkey",
            description: "Enter the six-digit code from your authenticator.",
            save: "Continue",
        },
        Edit::RemovePasskey(_) => Labels {
            title: "Remove passkey?",
            description: "You won’t be able to sign in with it. Delete it from your password manager too.",
            save: "Remove",
        },
        Edit::Sessions => Labels {
            title: "Other sessions",
            description: "",
            save: "",
        },
        Edit::SignOutAll => Labels {
            title: "Sign out everywhere?",
            description: "This ends every session, including this one.",
            save: "Sign out everywhere",
        },
        Edit::Disable => Labels {
            title: "Disable account?",
            description: "You’ll be signed out on all devices. Sign in again to reactivate your account.",
            save: "Disable account",
        },
        Edit::Delete => Labels {
            title: "Delete account?",
            description: "Your account and its data will be permanently removed in 30 days. You can cancel before then.",
            save: "Schedule deletion",
        },
    }
}

fn others(settings: &Settings) -> impl Iterator<Item = &Session> {
    settings
        .sessions
        .iter()
        .filter(|session| !session.is_current)
}

fn date(at: DateTime<FixedOffset>) -> String {
    local_time::date(at.timestamp_millis())
        .expect("invariant: a parsed account date is a valid timestamp")
}

fn dated(what: &str, at: DateTime<FixedOffset>) -> String {
    format!("{what} {}", date(at))
}

fn date_and_time(at: DateTime<FixedOffset>) -> String {
    local_time::date_and_time(at.timestamp_millis())
        .expect("invariant: a parsed session time is a valid timestamp")
}

impl<'a> Page<'a> {
    fn of(
        controller: &'a SettingsController,
        core: &'a Core,
        theme: &'a ArtisanTheme,
        emit: &'a Rc<dyn Fn(ViewAction)>,
    ) -> Self {
        Self {
            form: &controller.management,
            list_edges: &controller.list_edges,
            core,
            theme,
            emit,
            #[cfg(target_arch = "wasm32")]
            wake: controller.wake_mailbox().sender(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn choose_picture(&self) -> Element {
        let emit = Rc::clone(self.emit);
        ui::sized_button(
            self.theme,
            "account-picture",
            "Change",
            PICTURE_BUTTON,
            move || emit(ViewAction::Manage(Action::Open(Edit::Picture))),
        )
    }

    #[cfg(target_arch = "wasm32")]
    fn choose_picture(&self) -> Element {
        let emit = Rc::clone(self.emit);
        let wake = self.wake.clone();
        let announce: Rc<dyn Fn(Action)> = Rc::new(move |action| {
            emit(ViewAction::Manage(action));
            match wake.send(()) {
                Ok(()) | Err(aqua::mailbox::SendError::Full(())) => {}
                Err(aqua::mailbox::SendError::Closed(())) => {
                    tracing::debug!("a profile picture arrived after settings closed");
                }
            }
        });
        ui::sized_button(
            self.theme,
            "account-picture",
            "Change",
            PICTURE_BUTTON,
            move || {
                if let Err(error) = super::browser_picture::open(Rc::clone(&announce)) {
                    announce(Action::Open(Edit::Picture));
                    announce(Action::Picked(Err(Problem::detailed(
                        "Couldn’t open the file picker.",
                        format!("{error:?}"),
                    ))));
                }
            },
        )
    }

    fn waits(&self, action: &Action) -> bool {
        self.core.account().management().busy() && action.waits_for_account()
    }

    fn button(
        &self,
        id: &str,
        title: &str,
        tone: ButtonTone,
        disabled: bool,
        action: ViewAction,
    ) -> Element {
        let emit = Rc::clone(self.emit);
        ui::button(
            self.theme,
            format!("account-{id}"),
            title,
            tone,
            disabled,
            move || emit(action.clone()),
        )
    }

    fn action(&self, id: &str, title: &str, action: Action) -> Element {
        self.button(
            id,
            title,
            ButtonTone::Neutral,
            self.waits(&action),
            ViewAction::Manage(action),
        )
    }

    fn row(
        &self,
        title: &str,
        keywords: &'static str,
        description: impl Into<String>,
        value: Value,
        control: Option<Element>,
    ) -> Row<Element> {
        Row::Found {
            terms: Terms {
                name: title.to_owned(),
                keywords,
                description: description.into(),
            },
            content: search::Content::Custom(vec![ui::value_row(
                self.theme, title, value, control,
            )]),
        }
    }

    fn known(&self, value: impl FnOnce(&Settings) -> String) -> Value {
        self.settings()
            .map_or(Value::Loading, |settings| Value::Text(value(settings)))
    }

    fn settings(&self) -> Option<&Settings> {
        self.core.account().management().settings()
    }

    fn account(&self) -> &AccountProfile {
        self.core
            .account()
            .profile()
            .expect("invariant: Account details require a signed-in profile")
    }

    fn profile(&self, portrait: Element) -> Section<Element> {
        let profile = self.account();
        let edit = |id, edit| Some(self.action(id, "Edit", Action::Open(edit)));
        let username = profile.username.as_deref().unwrap_or("Not set");
        let mut rows = vec![
            self.row(
                "Picture",
                "avatar photo image profile",
                "",
                Value::Shown(portrait),
                Some(self.choose_picture()),
            ),
            self.row(
                "Name",
                "display profile",
                &profile.display_name,
                Value::text(&profile.display_name),
                edit("name", Edit::Name),
            ),
            self.row(
                "Username",
                "handle",
                username,
                Value::text(username),
                edit("username", Edit::Username),
            ),
            self.row(
                "Phone number",
                "",
                "",
                self.known(|settings| settings.phone.clone().unwrap_or_else(|| "Not set".into())),
                edit("phone", Edit::Phone),
            ),
            self.row(
                "Email",
                "address",
                &profile.email,
                Value::text(&profile.email),
                None,
            ),
            self.row(
                "Plan",
                "subscription",
                "",
                self.core
                    .account()
                    .relay_quota()
                    .map_or(Value::Empty, |quota| {
                        Value::text(quota.subscription.label())
                    }),
                None,
            ),
        ];
        if self.form.edit.is_none()
            && let Some(problem) = self.problem()
        {
            rows.push(Row::Accompanying(ui::block(
                ui::problem(self.theme, "account-management-error", problem)
                    .action(self.action("reload", "Try again", Action::Reload))
                    .build(),
            )));
        }
        Section::rows("Profile", rows)
    }

    fn sign_in(&self) -> Section<Element> {
        let (status, edit, title) = if self.account().totp_enrolled {
            ("On", Edit::TurnOff, "Turn off")
        } else {
            ("Off", Edit::Enroll, "Set up")
        };
        let mut rows = vec![self.row(
            "Two-step sign-in",
            "2fa totp authenticator security",
            "",
            Value::text(status),
            Some(self.action("totp", title, Action::Open(edit))),
        )];
        rows.extend([Method::Email, Method::Google, Method::Github].map(|kind| self.method(kind)));
        rows.push(self.passkeys());
        Section::rows("Sign-in", rows)
    }

    fn method(&self, method: Method) -> Row<Element> {
        let id = method.slug();
        let (value, control) = match self.settings() {
            None => (Value::Loading, None),
            Some(settings) => match settings.method(method) {
                MethodState::Linked { since } => (
                    Value::Text(match method {
                        Method::Email => "On".to_owned(),
                        Method::Google | Method::Github => dated("Linked", since),
                    }),
                    settings.multiple_methods().then(|| {
                        let title = match method {
                            Method::Email => "Turn off",
                            Method::Google | Method::Github => "Unlink",
                        };
                        self.action(id, title, Action::Open(Edit::Unlink(method)))
                    }),
                ),
                MethodState::EnableEmail => (
                    Value::text("Off"),
                    Some(self.action(id, "Turn on", Action::EnableEmail)),
                ),
                MethodState::Retired => (Value::text("Not available"), None),
                MethodState::LinkProvider => {
                    let account = &self.account().account_id;
                    let url = format!(
                        "{AUTH_ORIGIN}/link?provider={id}&account={account}&return_to=%2Fauth%2Flink"
                    );
                    (
                        Value::text("Not linked"),
                        Some(self.button(
                            id,
                            "Link",
                            ButtonTone::Neutral,
                            false,
                            ViewAction::OpenUrl(url),
                        )),
                    )
                }
            },
        };
        self.row(label(method), "login sign-in method", "", value, control)
    }

    fn passkeys(&self) -> Row<Element> {
        let listed = self.settings().map(|settings| settings.passkeys.as_deref());
        let value = match listed {
            None => Value::Loading,
            Some(None) => Value::text("Not available"),
            Some(Some([])) => Value::text("None"),
            Some(Some(passkeys)) => Value::Text(passkeys.len().to_string()),
        };
        let manageable = listed.flatten().is_some_and(|passkeys| {
            !passkeys.is_empty() || self.core.account().passkeys_supported()
        });
        self.row(
            "Passkeys",
            "login face touch id security key",
            "",
            value,
            manageable.then(|| self.action("passkeys", "Manage", Action::Open(Edit::Passkeys))),
        )
    }

    fn sessions(&self) -> Section<Element> {
        let others = self.settings().map(|settings| others(settings).count());
        Section::rows(
            "Sessions",
            vec![
                self.row(
                    "This device",
                    "session sign out log out",
                    self.core.device_name(),
                    Value::text(self.core.device_name()),
                    Some(self.button(
                        "current",
                        "Sign out",
                        ButtonTone::Neutral,
                        false,
                        ViewAction::AccountSignOut,
                    )),
                ),
                self.row(
                    "Other sessions",
                    "devices sign out everywhere all",
                    "",
                    match others {
                        None => Value::Loading,
                        Some(0) => Value::text("None"),
                        Some(count) => Value::Text(count.to_string()),
                    },
                    others
                        .filter(|count| *count > 0)
                        .map(|_| self.action("sessions", "Manage", Action::Open(Edit::Sessions))),
                ),
            ],
        )
    }

    fn access(&self) -> Section<Element> {
        let delete = |value| {
            self.row(
                "Delete account",
                "remove",
                "Schedule permanent deletion in 30 days.",
                value,
                Some(self.action("delete", "Delete", Action::Open(Edit::Delete))),
            )
        };
        let deletion = match self.settings().map(|settings| &settings.deletion) {
            None => delete(Value::Loading),
            Some(Deletion::None | Deletion::Cancelled) => delete(Value::Empty),
            Some(Deletion::Pending { purge_after }) => self.row(
                "Delete account",
                "deletion scheduled cancel",
                "",
                Value::Text(dated("Scheduled for", *purge_after)),
                Some(self.action("keep", "Cancel deletion", Action::Keep)),
            ),
            Some(Deletion::Done) => {
                self.row("Delete account", "", "", Value::text("Deleted"), None)
            }
        };
        Section::rows(
            "Account access",
            vec![
                self.row(
                    "Disable account",
                    "deactivate",
                    "Sign in again to reactivate your account.",
                    Value::Empty,
                    Some(self.action("disable", "Disable", Action::Open(Edit::Disable))),
                ),
                deletion,
            ],
        )
    }

    fn session_list(&self) -> Vec<Element> {
        let rows = self
            .settings()
            .into_iter()
            .flat_map(others)
            .enumerate()
            .map(|(index, session)| {
                let at = session.last_seen_at.unwrap_or(session.created_at);
                let mut seen = if self.theme.form == editor_ui::form::Form::Narrow {
                    date(at)
                } else {
                    date_and_time(at)
                };
                if let Some(country) = &session.country_code {
                    seen.push_str(", ");
                    seen.push_str(country);
                }
                ui::Entry {
                    title: session
                        .label()
                        .unwrap_or_else(|| "Unknown device".to_owned()),
                    value: Value::Text(seen),
                    control: Some(self.action(
                        &format!("session-{index}"),
                        "Sign out",
                        Action::Revoke(session.id.clone()),
                    )),
                }
            })
            .collect::<Vec<_>>();
        let mut body = vec![if rows.is_empty() {
            ui::desc(self.theme, "Only this device is signed in.")
        } else {
            ui::list(self.theme, self.list_edges, rows)
        }];
        body.extend(self.feedback());
        body.push(ui::footer(
            None,
            self.button(
                "all",
                "Sign out everywhere",
                ButtonTone::Neutral,
                false,
                ViewAction::Manage(Action::Open(Edit::SignOutAll)),
            ),
        ));
        body
    }

    fn passkey_list(&self) -> Vec<Element> {
        let settings = self.settings();
        let addable = self.core.account().passkeys_supported();
        let mut body = Vec::new();
        if addable && let Some(settings) = settings {
            body.push(ui::desc(
                self.theme,
                match settings.method(Method::Email) {
                    MethodState::Linked { .. } | MethodState::EnableEmail => {
                        "Adding a passkey permanently turns off email sign-in."
                    }
                    MethodState::Retired | MethodState::LinkProvider => {
                        "Use your device or password manager to sign in."
                    }
                },
            ));
        }
        let rows = settings
            .into_iter()
            .flat_map(|settings| {
                let removable = settings.multiple_methods();
                settings
                    .passkeys
                    .iter()
                    .flatten()
                    .map(move |passkey| (passkey, removable))
            })
            .enumerate()
            .map(|(index, (passkey, removable))| ui::Entry {
                title: passkey.name.clone(),
                value: Value::Text(passkey.last_used_at.map_or_else(
                    || dated("Added", passkey.created_at),
                    |used| dated("Last used", used),
                )),
                control: removable.then(|| {
                    self.action(
                        &format!("passkey-{index}"),
                        "Remove",
                        Action::Open(Edit::RemovePasskey(passkey.id.clone())),
                    )
                }),
            })
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            body.push(ui::list(self.theme, self.list_edges, rows));
        }
        body.extend(self.feedback());
        if addable {
            let action = Action::Open(Edit::AddPasskey);
            body.push(ui::footer(
                None,
                self.button(
                    "passkey-add",
                    "Add passkey",
                    ButtonTone::Primary,
                    self.waits(&action),
                    ViewAction::Manage(action),
                ),
            ));
        }
        body
    }

    fn problem(&self) -> Option<&Problem> {
        self.form
            .error
            .as_ref()
            .or_else(|| self.core.account().management().problem())
            .or_else(|| self.core.account().last_error())
    }

    fn feedback(&self) -> Option<Element> {
        self.problem()
            .map(|problem| ui::problem(self.theme, "account-management-error", problem).build())
    }

    fn field(&self, edit: &Edit, field: &Rc<RefCell<Editor>>) -> Element {
        ui::input(
            self.theme,
            editor(
                true,
                Rc::clone(field),
                (
                    "account-field",
                    match edit {
                        Edit::Enroll
                        | Edit::TurnOff
                        | Edit::Delete
                        | Edit::Unlink(_)
                        | Edit::AddPasskey
                        | Edit::RemovePasskey(_) => TextPurpose::OneTimeCode,
                        Edit::Username => TextPurpose::Username,
                        Edit::Phone => TextPurpose::Phone,
                        Edit::Name
                        | Edit::Picture
                        | Edit::Passkeys
                        | Edit::Sessions
                        | Edit::SignOutAll
                        | Edit::Disable => TextPurpose::Plain,
                    },
                ),
                match edit {
                    Edit::Name => "Display name",
                    Edit::Username => "Username",
                    Edit::Phone => "+47 123 45 678",
                    Edit::Enroll
                    | Edit::TurnOff
                    | Edit::Delete
                    | Edit::Unlink(_)
                    | Edit::AddPasskey
                    | Edit::RemovePasskey(_) => "Authenticator code",
                    Edit::Picture
                    | Edit::Passkeys
                    | Edit::Sessions
                    | Edit::SignOutAll
                    | Edit::Disable => {
                        unreachable!("invariant: this action has no text field")
                    }
                },
                ViewAction::Manage(Action::Save),
                self.theme,
                Rc::clone(self.emit),
            ),
        )
    }

    fn content(&self, edit: &Edit) -> Vec<Element> {
        match edit {
            Edit::Passkeys => self.passkey_list(),
            Edit::Sessions => self.session_list(),
            Edit::Name
            | Edit::Username
            | Edit::Phone
            | Edit::Picture
            | Edit::Enroll
            | Edit::TurnOff
            | Edit::Unlink(_)
            | Edit::AddPasskey
            | Edit::RemovePasskey(_)
            | Edit::SignOutAll
            | Edit::Disable
            | Edit::Delete => self.fields(edit),
        }
    }

    fn fields(&self, edit: &Edit) -> Vec<Element> {
        let Labels {
            description, save, ..
        } = labels(edit);
        let preparing = *edit == Edit::Picture && self.form.picture.chosen().is_none();
        let enrollment = self
            .core
            .account()
            .management()
            .enrollment()
            .filter(|_| *edit == Edit::Enroll);
        let ready = !preparing && (*edit != Edit::Enroll || enrollment.is_some());
        let mut body = vec![ui::desc(
            self.theme,
            if preparing {
                "Preparing picture…"
            } else if !ready && self.problem().is_none() {
                "Getting your code…"
            } else {
                description
            },
        )];
        if let Some(image) = &self.form.preview {
            body.push(ui::centered(
                Media::new(image.clone()).width(232.0).height(232.0).build(),
            ));
        }
        if *edit == Edit::Picture && !preparing {
            let mut controls = ui::inline(8.0);
            for (id, name, x, y, z) in [
                ("left", "←", -10, 0, 0),
                ("right", "→", 10, 0, 0),
                ("up", "↑", 0, -10, 0),
                ("down", "↓", 0, 10, 0),
                ("out", "−", 0, 0, -2),
                ("in", "+", 0, 0, 2),
            ] {
                controls = controls.child(self.action(id, name, Action::Crop(x, y, z)));
            }
            body.push(ui::centered(controls.build()));
        }
        if let Some(enrollment) = enrollment {
            body.push(ui::label(self.theme, "Recovery codes"));
            body.push(ui::desc(self.theme, enrollment.recovery_codes.join("    ")));
            body.push(self.button(
                "copy-codes",
                "Copy recovery codes",
                ButtonTone::Neutral,
                false,
                ViewAction::CopyText(enrollment.recovery_codes.join("\n")),
            ));
        }
        if let Some(field) = &self.form.field
            && ready
        {
            body.push(self.field(edit, field));
        }
        body.extend(self.feedback());
        let mut controls = ui::actions().child(self.action("cancel", "Cancel", Action::Cancel));
        if ready {
            let submit = Rc::clone(self.emit);
            let tone = match edit {
                Edit::SignOutAll
                | Edit::Disable
                | Edit::Delete
                | Edit::Unlink(_)
                | Edit::RemovePasskey(_)
                | Edit::TurnOff => Tone::Danger,
                Edit::Name
                | Edit::Username
                | Edit::Phone
                | Edit::Picture
                | Edit::AddPasskey
                | Edit::Enroll => Tone::Horizon,
                Edit::Passkeys | Edit::Sessions => {
                    unreachable!("invariant: a list has nothing to save")
                }
            };
            controls = controls.child(ui::carved(
                self.theme,
                "account-save",
                tone,
                Content::Label(save.to_owned()),
                self.core.account().management().busy(),
                move || submit(ViewAction::Manage(Action::Save)),
            ));
        }
        body.push(controls.build());
        body
    }
}

pub(crate) const fn title(edit: &Edit) -> &'static str {
    labels(edit).title
}

pub(crate) fn form(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    shown: &Edit,
) -> Element {
    let page = Page::of(controller, core, theme, emit);
    ui::stack_gap(14.0).children(page.content(shown)).build()
}

pub(crate) struct Sections {
    pub(crate) yours: [Section<Element>; 3],
    pub(crate) access: Section<Element>,
}

pub(crate) fn sections(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    portrait: Element,
) -> Sections {
    let page = Page::of(controller, core, theme, emit);
    Sections {
        yours: [page.profile(portrait), page.sign_in(), page.sessions()],
        access: page.access(),
    }
}
