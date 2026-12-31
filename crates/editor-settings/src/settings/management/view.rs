use super::super::{
    account_view::editor,
    controller::SettingsController,
    search::{Body, Detail, Row, Section},
    ui,
    view::ViewAction,
};
use super::{Action, Edit, Form, Method};
use aqua_core::TextPurpose;
use aqua_ui::element::{Element, Media};
use artisan_account::network::{
    passkeys::Passkey,
    settings::{Deletion, MethodState, Settings},
};
use editor_core::{Core, account::AUTH_ORIGIN};
use editor_ui::{
    carved::button::{Content, Tone},
    kit::ButtonTone,
    text::Editor,
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

struct Page<'a> {
    form: &'a Form,
    core: &'a Core,
    theme: &'a ArtisanTheme,
    emit: &'a Rc<dyn Fn(ViewAction)>,
    #[cfg(target_arch = "wasm32")]
    wake: aqua::mailbox::Sender<()>,
}

fn label(method: Method) -> &'static str {
    match method {
        Method::Email => "Email",
        Method::Github => "GitHub",
        Method::Google => "Google",
    }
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
            core,
            theme,
            emit,
            #[cfg(target_arch = "wasm32")]
            wake: controller.wake_mailbox().sender(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn choose_picture(&self) -> Element {
        self.action("picture", "Choose image", Action::Open(Edit::Picture))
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
        ui::button(
            self.theme,
            "account-picture",
            "Choose image",
            ButtonTone::Neutral,
            self.core.account().management().busy(),
            move || {
                if let Err(error) = super::browser_picture::open(Rc::clone(&announce)) {
                    announce(Action::Open(Edit::Picture));
                    announce(Action::Picked(Err(editor_core::Problem::detailed(
                        "Couldn’t open the file picker.",
                        format!("{error:?}"),
                    ))));
                }
            },
        )
    }

    fn button(&self, id: &str, title: &str, tone: ButtonTone, action: ViewAction) -> Element {
        let emit = Rc::clone(self.emit);
        ui::button(
            self.theme,
            format!("account-{id}"),
            title,
            tone,
            self.core.account().management().busy(),
            move || emit(action.clone()),
        )
    }

    fn action(&self, id: &str, title: &str, action: Action) -> Element {
        self.button(id, title, ButtonTone::Neutral, ViewAction::Manage(action))
    }

    fn row(
        title: impl Into<String>,
        keywords: &'static str,
        detail: impl Into<String>,
        control: Option<Element>,
    ) -> Row<Element> {
        Row::described(title, keywords, detail, Detail::Shown, control)
    }

    fn profile(&self, hero: Element, settings: Option<&Settings>) -> Vec<Row<Element>> {
        let profile = self
            .core
            .account()
            .profile()
            .expect("invariant: Account details require a signed-in profile");
        let mut rows = vec![
            Row::custom("Display name", "avatar sign out", vec![hero]),
            Self::row(
                "Email",
                "",
                &profile.email,
                Some(self.action("reload", "Refresh", Action::Reload)),
            ),
            Self::row(
                "Username",
                "handle",
                profile.username.as_deref().unwrap_or("Not set"),
                Some(self.action("username", "Edit", Action::Open(Edit::Username))),
            ),
        ];
        if let Some(details) = settings {
            rows.push(Self::row(
                "Phone number",
                "",
                details.phone.as_deref().unwrap_or("Not set"),
                Some(self.action("phone", "Edit", Action::Open(Edit::Phone))),
            ));
        }
        rows.push(Self::row(
            "Profile picture",
            "avatar photo image",
            "",
            Some(self.choose_picture()),
        ));
        if let Some(quota) = self.core.account().relay_quota() {
            rows.push(Self::row(
                "Plan",
                "subscription",
                quota.subscription.label(),
                None,
            ));
        }
        if let Some(feedback) = self.feedback() {
            rows.push(Row::Accompanying(ui::block(feedback)));
        }
        rows
    }

    fn methods(&self, settings: &Settings, account: &str, email: &str) -> Section<Element> {
        let mut rows = Vec::new();
        for method in [Method::Email, Method::Google, Method::Github] {
            let id = method.slug();
            let (detail, button) = match settings.method(method) {
                MethodState::Linked { since } => {
                    let detail = if method == Method::Email {
                        email.to_owned()
                    } else {
                        format!("Linked {}", since.format("%b %-d, %Y"))
                    };
                    let action = settings.multiple_methods().then(|| {
                        self.action(
                            id,
                            if method == Method::Email {
                                "Turn off"
                            } else {
                                "Unlink"
                            },
                            Action::Open(Edit::Unlink(method)),
                        )
                    });
                    (detail, action)
                }
                MethodState::EnableEmail => (
                    "Off".into(),
                    Some(self.action(id, "Turn on", Action::EnableEmail)),
                ),
                MethodState::Retired => ("Not available for this account".into(), None),
                MethodState::LinkProvider => {
                    let url = format!(
                        "{AUTH_ORIGIN}/link?provider={id}&account={account}&return_to=%2Fauth%2Flink"
                    );
                    (
                        "Not linked".into(),
                        Some(self.button(
                            id,
                            "Link",
                            ButtonTone::Neutral,
                            ViewAction::OpenUrl(url),
                        )),
                    )
                }
            };
            rows.push(Self::row(label(method), "login", detail, button));
        }
        Section::rows("Sign-in methods", rows)
    }

    fn passkeys(&self, passkeys: &[Passkey], settings: &Settings) -> Option<Section<Element>> {
        let addable = self.core.account().passkeys_supported();
        if passkeys.is_empty() && !addable {
            return None;
        }
        let mut rows: Vec<Row<Element>> = passkeys
            .iter()
            .enumerate()
            .map(|(index, passkey)| {
                let detail = passkey.last_used_at.map_or_else(
                    || format!("Added {}", passkey.created_at.format("%b %-d, %Y")),
                    |used| format!("Last used {}", used.format("%b %-d, %Y")),
                );
                Self::row(
                    &passkey.name,
                    "passkey",
                    detail,
                    settings.multiple_methods().then(|| {
                        self.action(
                            &format!("passkey-{index}"),
                            "Remove…",
                            Action::Open(Edit::RemovePasskey(passkey.id.clone())),
                        )
                    }),
                )
            })
            .collect();
        if addable {
            rows.push(Self::row(
                "This device",
                "passkey face touch id",
                match settings.method(Method::Email) {
                    MethodState::Linked { .. } | MethodState::EnableEmail => {
                        "Adding a passkey permanently turns off email sign-in."
                    }
                    MethodState::Retired | MethodState::LinkProvider => {
                        "Use your device or password manager to sign in."
                    }
                },
                Some(self.action("passkey-add", "Add passkey", Action::Open(Edit::AddPasskey))),
            ));
        }
        Some(Section::rows("Passkeys", rows))
    }

    fn sessions(&self, settings: &Settings) -> Section<Element> {
        let mut rows = Vec::new();
        for (index, session) in settings.sessions.iter().enumerate() {
            let name = session.device.as_deref().unwrap_or(&session.device_name);
            let mut title = session
                .browser
                .as_ref()
                .map_or_else(|| name.to_owned(), |browser| format!("{browser} on {name}"));
            if session.is_current {
                title.push_str(" · This device");
            }
            let mut detail = session.last_seen_at.map_or_else(
                || format!("Signed in {}", session.created_at.format("%b %-d, %Y")),
                |when| format!("Last active {}", when.format("%b %-d, %Y at %H:%M %Z")),
            );
            if let Some(country) = &session.country_code {
                detail.push_str(" · ");
                detail.push_str(country);
            }
            let action = if session.is_current {
                self.button(
                    "current",
                    "Sign out",
                    ButtonTone::Quiet,
                    ViewAction::AccountSignOut,
                )
            } else {
                self.action(
                    &format!("session-{index}"),
                    "Sign out",
                    Action::Revoke(session.id.clone()),
                )
            };
            rows.push(Self::row(title, "device", detail, Some(action)));
        }
        rows.push(Self::row(
            "All sessions",
            "sign out everywhere",
            "Includes this device.",
            Some(self.action("all", "Sign out everywhere", Action::Open(Edit::SignOutAll))),
        ));
        Section::rows("Sessions", rows)
    }

    fn danger(&self, deletion: &Deletion) -> Section<Element> {
        let delete = match deletion {
            Deletion::Pending { purge_after } => Self::row(
                "Deletion scheduled",
                "delete account",
                format!(
                    "Your account will be deleted on {}.",
                    purge_after.format("%b %-d, %Y")
                ),
                Some(self.action("keep", "Cancel deletion", Action::Keep)),
            ),
            Deletion::None | Deletion::Cancelled => Self::row(
                "Delete account",
                "remove",
                "Schedule permanent deletion in 30 days.",
                Some(self.action("delete", "Delete…", Action::Open(Edit::Delete))),
            ),
            Deletion::Done => Self::row("Account deleted", "", "", None),
        };
        Section::rows(
            "Account access",
            vec![
                Self::row(
                    "Disable account",
                    "deactivate",
                    "Sign in again to reactivate your account.",
                    Some(self.action("disable", "Disable…", Action::Open(Edit::Disable))),
                ),
                delete,
            ],
        )
    }

    fn feedback(&self) -> Option<Element> {
        self.form
            .error
            .as_ref()
            .or_else(|| self.core.account().management().problem())
            .or_else(|| self.core.account().last_error())
            .map(|problem| ui::problem(self.theme, "account-management-error", problem).build())
    }

    fn labels(edit: &Edit) -> (&'static str, &'static str, &'static str) {
        match edit {
            Edit::Name => (
                "Display name",
                "How people see your name across Artisan Street.",
                "Save",
            ),
            Edit::Username => (
                "Username",
                "Use letters, numbers, underscores or hyphens.",
                "Save",
            ),
            Edit::Phone => (
                "Phone number",
                "Include the country code or leave blank to remove the number.",
                "Save",
            ),
            Edit::Picture => ("Profile picture", "Adjust the crop before saving.", "Save"),
            Edit::Enroll => (
                "Set up two-step sign-in",
                "Scan this code in your authenticator, save the recovery codes somewhere safe, then enter the six-digit code.",
                "Verify",
            ),
            Edit::TurnOff => (
                "Turn off two-step sign-in?",
                "Enter the six-digit code from your authenticator.",
                "Turn off",
            ),
            Edit::Unlink(method) => (
                label(*method),
                "You won’t be able to use this method to sign in until you link it again.",
                "Remove",
            ),
            Edit::AddPasskey => (
                "Add a passkey",
                "Enter the six-digit code from your authenticator.",
                "Continue",
            ),
            Edit::RemovePasskey(_) => (
                "Remove passkey?",
                "You won’t be able to sign in with it. Delete it from your password manager too.",
                "Remove",
            ),
            Edit::SignOutAll => (
                "Sign out everywhere?",
                "This ends every session, including this one.",
                "Sign out everywhere",
            ),
            Edit::Disable => (
                "Disable account?",
                "You’ll be signed out on all devices. Sign in again to reactivate your account.",
                "Disable account",
            ),
            Edit::Delete => (
                "Delete account?",
                "Your account and its data will be permanently removed in 30 days. You can cancel before then.",
                "Schedule deletion",
            ),
        }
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
                        Edit::Name | Edit::Picture | Edit::SignOutAll | Edit::Disable => {
                            TextPurpose::Plain
                        }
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
                    Edit::Picture | Edit::SignOutAll | Edit::Disable => {
                        unreachable!("invariant: this action has no text field")
                    }
                },
                ViewAction::Manage(Action::Save),
                self.theme,
                Rc::clone(self.emit),
            ),
        )
    }

    fn edit(&self, edit: &Edit) -> Section<Element> {
        let (title, _, _) = Self::labels(edit);
        Section::new(
            Some(title),
            "",
            Body::Editing(ui::card(
                self.theme,
                vec![ui::form_block(self.theme, self.fields(edit))],
            )),
        )
    }

    fn fields(&self, edit: &Edit) -> Vec<Element> {
        let (_, description, save) = Self::labels(edit);
        let preparing = *edit == Edit::Picture && self.form.picture.chosen().is_none();
        let mut body = vec![ui::desc(
            self.theme,
            if preparing {
                "Preparing picture…"
            } else {
                description
            },
        )];
        if let Some(image) = &self.form.preview {
            body.push(Media::new(image.clone()).width(232.0).height(232.0).build());
        }
        if *edit == Edit::Picture && !preparing {
            let mut controls = ui::actions();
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
            body.push(controls.build());
        }
        let enrollment = self.core.account().management().enrollment();
        if let Some(enrollment) = enrollment {
            body.push(ui::label(self.theme, "Recovery codes"));
            body.push(ui::desc(self.theme, enrollment.recovery_codes.join("    ")));
            body.push(self.button(
                "copy-codes",
                "Copy recovery codes",
                ButtonTone::Neutral,
                ViewAction::CopyText(enrollment.recovery_codes.join("\n")),
            ));
        }
        let ready = !preparing && (*edit != Edit::Enroll || enrollment.is_some());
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

pub(crate) fn editing(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Section<Element>> {
    let page = Page::of(controller, core, theme, emit);
    page.form
        .edit
        .as_ref()
        .filter(|edit| **edit != Edit::AddPasskey)
        .map(|edit| page.edit(edit))
}

pub(crate) fn passkey_form(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    core.account().profile()?;
    let page = Page::of(controller, core, theme, emit);
    page.form
        .edit
        .as_ref()
        .filter(|edit| **edit == Edit::AddPasskey)
        .map(|edit| ui::stack_gap(14.0).children(page.fields(edit)).build())
}

pub(crate) fn profile_rows(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    hero: Element,
) -> Vec<Row<Element>> {
    let page = Page::of(controller, core, theme, emit);
    page.profile(hero, core.account().management().settings())
}

pub(crate) fn sections(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let page = Page::of(controller, core, theme, emit);
    let account = core.account();
    let management = account.management();
    let profile = account
        .profile()
        .expect("invariant: the signed-in Account page has a profile");
    let details = management.settings();
    let mut sections = Vec::new();
    let (status, action, title) = if profile.totp_enrolled {
        ("On", Edit::TurnOff, "Turn off")
    } else {
        ("Off", Edit::Enroll, "Set up")
    };
    sections.push(Section::rows(
        "Security",
        vec![Page::row(
            "Two-step sign-in",
            "2fa totp authenticator",
            status,
            Some(page.action("totp", title, Action::Open(action))),
        )],
    ));
    if let Some(settings) = details {
        sections.push(page.methods(settings, &profile.account_id, &profile.email));
        if let Some(passkeys) = &settings.passkeys {
            sections.extend(page.passkeys(passkeys, settings));
        }
        sections.push(page.sessions(settings));
        sections.push(page.danger(&settings.deletion));
    }
    sections
}
