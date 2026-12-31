use super::{
    controller::{Gear, SettingsController},
    engines::Adding,
    search::{Body, Detail, Row, Section},
    ui::{self, Ink},
    view::ViewAction,
};
use aqua_ui::element::Element;
use aqua_ui::style::Style;
use artisan_api::{
    AccountId, EngineCommand, EngineId, EngineStatus, InstallState, PlanReading, Pooling, Seat,
    SignInState,
};
use editor_core::{Core, HostData, Problem, SettingsPage, SettingsSection};
use editor_ui::{
    carved::{
        Carve,
        glyph::{Icon, glyph},
        menu::{Entry, MenuItem},
    },
    dialog::DialogDismissReason,
    form::Form,
    kit::{ButtonTone, IconSize},
    select::{Select, SelectEntry, SelectMenu},
    switch::Switch,
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::rc::Rc;

fn button(
    theme: &ArtisanTheme,
    id: impl Into<String>,
    label: impl Into<String>,
    tone: ButtonTone,
    disabled: bool,
    action: ViewAction,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    ui::button(theme, id, label, tone, disabled, move || {
        emit(action.clone());
    })
}
fn failure(theme: &ArtisanTheme, key: String, headline: String, detail: &str) -> Element {
    let problem = if detail.trim().is_empty() {
        Problem::new(headline)
    } else {
        Problem::detailed(headline, detail)
    };
    ui::block(ui::problem(theme, key, &problem).build())
}
fn installation_copy(status: &EngineStatus) -> String {
    let label = status.engine.display_name();
    match &status.install {
        InstallState::Absent => format!("{label} is not installed yet."),
        InstallState::Downloading {
            version,
            received,
            total,
        } => total.filter(|total| *total > 0).map_or_else(
            || format!("Installing {label} {version}…"),
            |total| {
                format!(
                    "Installing {label} {version}… {}%",
                    received.saturating_mul(100) / total
                )
            },
        ),
        InstallState::Verifying { version } => format!("Verifying {label} {version}…"),
        InstallState::Installed { version, .. } => {
            format!("{label} {version} is installed and managed by this Forge.")
        }
        InstallState::Failed { .. } => format!("{label} couldn't be installed."),
    }
}
fn version_entries(status: &EngineStatus) -> Vec<SelectEntry<String>> {
    let InstallState::Installed { version, update } = &status.install else {
        return Vec::new();
    };
    let mut versions: Vec<String> = status
        .versions
        .iter()
        .filter(|published| !published.unsupported || published.version == *version)
        .map(|published| published.version.clone())
        .collect();
    if let Some(update) = update
        && !versions.contains(update)
    {
        versions.insert(0, update.clone());
    }
    if !versions.contains(version) {
        versions.push(version.clone());
    }
    versions
        .into_iter()
        .map(|version| SelectEntry::item(version.clone(), version))
        .collect()
}

fn choose_version(status: &EngineStatus, chosen: String) -> Option<ViewAction> {
    let InstallState::Installed { version, update } = &status.install else {
        return None;
    };
    let engine = status.engine;
    (chosen != *version).then(|| {
        if update.as_deref() == Some(chosen.as_str()) {
            ViewAction::EngineAction(engine, EngineCommand::Update {})
        } else {
            ViewAction::EngineUse(engine, chosen)
        }
    })
}

pub(crate) fn version_key(engine: EngineId) -> String {
    format!("settings-engine-version-{engine}")
}

pub(crate) fn version_menu(
    controller: &SettingsController,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> SelectMenu<String> {
    let current = match &status.install {
        InstallState::Installed { version, .. } => Some(version.clone()),
        InstallState::Absent
        | InstallState::Downloading { .. }
        | InstallState::Verifying { .. }
        | InstallState::Failed { .. } => None,
    };
    let engine = status.engine;
    let change = Rc::clone(&emit);
    let picked = status.clone();
    SelectMenu::new(
        *theme,
        current,
        version_entries(status),
        controller.version_select(engine),
        ui::CONTROL_WIDTH,
    )
    .on_change(move |chosen| {
        if let Some(action) = choose_version(&picked, chosen) {
            change(action);
        }
    })
    .on_open_change(move |open| emit(ViewAction::VersionMenu(engine, open)))
}

fn spinner(theme: &ArtisanTheme) -> Element {
    glyph(Icon::Spinner, 16.0, Carve::of(theme).ink_dim)
}

fn setting_switch(
    host: &HostData,
    theme: &ArtisanTheme,
    setting: artisan_api::SettingDecl,
    id: String,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let host_id = host.id.clone();
    let instance = host.instance();
    let toggle = Rc::clone(emit);
    let enabled = setting.switch(host.setting(setting.key)).on();
    Switch::new(id, *theme, enabled, setting.label)
        .on_change(move |enabled| {
            toggle(ViewAction::SetHostSetting(
                host_id.clone(),
                instance,
                setting.key,
                enabled,
            ));
        })
        .build()
}

fn behaviour(
    host: &HostData,
    engine: EngineId,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let rows = engine
        .behaviours()
        .iter()
        .map(|option| {
            let setting = option.declaration();
            let id = format!("settings-engine-{}", setting.key);
            let control = setting_switch(host, theme, setting, id, emit);
            Row::described(
                setting.label,
                "",
                setting.description,
                Detail::WhenMatched,
                Some(control),
            )
        })
        .collect();
    Section::rows("Behaviour", rows)
}

fn installation(
    controller: &SettingsController,
    host: &HostData,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let engine = status.engine;
    let busy = controller.engines.busy.contains(&engine);
    let enabled = setting_switch(
        host,
        theme,
        *artisan_api::switch_decl(engine.enabled_setting()),
        format!("settings-engine-enabled-{engine}"),
        emit,
    );
    let control = match &status.install {
        InstallState::Absent | InstallState::Failed { .. } => button(
            theme,
            format!("settings-engine-install-{engine}"),
            if matches!(status.install, InstallState::Absent) {
                "Install"
            } else {
                "Try again"
            },
            ButtonTone::Primary,
            busy,
            ViewAction::EngineAction(engine, EngineCommand::Install {}),
            Rc::clone(emit),
        ),
        InstallState::Installed { version, .. } => {
            let change = Rc::clone(emit);
            let open = Rc::clone(emit);
            let picked = status.clone();
            ui::fixed_to(
                if theme.form == Form::Narrow {
                    ui::COMPACT_CONTROL_WIDTH
                } else {
                    ui::CONTROL_WIDTH
                },
                Select::new(
                    version_key(engine),
                    *theme,
                    Some(version.clone()),
                    version_entries(status),
                    controller.version_select(engine),
                )
                .label(format!("{} version", engine.display_name()))
                .on_change(move |chosen| {
                    if let Some(action) = choose_version(&picked, chosen) {
                        change(action);
                    }
                })
                .on_open_change(move |state| open(ViewAction::VersionMenu(engine, state)))
                .build(),
            )
        }
        InstallState::Downloading { .. } | InstallState::Verifying { .. } => {
            ui::desc(theme, installation_copy(status))
        }
    };
    let working = busy
        || matches!(
            status.install,
            InstallState::Downloading { .. } | InstallState::Verifying { .. }
        );
    let name = ui::inline(8.0)
        .child(ui::label(theme, engine.display_name()))
        .children(working.then(|| spinner(theme)))
        .build();
    let mark = IconSize::Md.glyph(
        editor_ui::engine::engine_icon(theme, engine),
        Carve::of(theme).ink.to_reference_paint(),
    );
    let mut blocks = vec![ui::machine_row(
        Some(ui::tile(mark)),
        name,
        Some(ui::actions().child(enabled).child(control).build()),
        false,
    )];
    if let InstallState::Failed { message } = &status.install {
        blocks.push(failure(
            theme,
            format!("settings-engine-install-error-{engine}"),
            installation_copy(status),
            message,
        ));
    }
    Section::new(
        None,
        "",
        Body::Rows(vec![Row::custom(
            "Version",
            "install update enable",
            blocks,
        )]),
    )
}

fn pool_switch(
    theme: &ArtisanTheme,
    engine: EngineId,
    seat: Seat,
    pooling: Pooling,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let key = match &seat {
        Seat::Primary => format!("settings-engine-pooling-{engine}"),
        Seat::Pooled { account } => format!("settings-engine-pooling-{engine}-{account}"),
    };
    let send = Rc::clone(emit);
    Switch::new(key, *theme, pooling.is_included(), "Use for turns")
        .on_change(move |included| {
            send(ViewAction::EngineAction(
                engine,
                EngineCommand::SetPooling {
                    seat: seat.clone(),
                    pooling: if included {
                        Pooling::Included
                    } else {
                        Pooling::Excluded
                    },
                },
            ));
        })
        .build()
}

fn account_row(
    theme: &ArtisanTheme,
    sign_in: &SignInState,
    open_gear: Option<&Gear>,
    gear: Gear,
    pool: Option<Element>,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let (title, sub) = match sign_in {
        SignInState::SignedIn {
            account: Some(account),
            ..
        } if account == "API Key" => ("API Key".to_owned(), Some("API Key".to_owned())),
        SignInState::SignedIn {
            account: Some(account),
            plan,
        } => (account.clone(), plan_label(plan.as_ref())),
        SignInState::SignedIn {
            account: None,
            plan,
        } => ("Signed in".to_owned(), plan_label(plan.as_ref())),
        SignInState::Unknown => ("Checking this account…".to_owned(), None),
        SignInState::LoggingIn { .. } => ("Signing in…".to_owned(), None),
        SignInState::SignedOut => ("Not signed in".to_owned(), None),
        SignInState::Failed { .. } => ("Couldn't read this account".to_owned(), None),
    };
    let heading = ui::inline(8.0)
        .style(Style::new().wrap(true))
        .child(ui::label(theme, title.clone()))
        .children(
            matches!(sign_in, SignInState::SignedIn { .. }).then(|| ui::inset_tag(theme, "Active")),
        )
        .build();
    let send = Rc::clone(emit);
    let key = gear.key();
    let expanded = open_gear == Some(&gear);
    let options = ui::gear(
        theme,
        key,
        format!("{title} options"),
        expanded,
        move || send(ViewAction::Gear(Some(gear.clone()))),
    );
    let trailing = match pool {
        Some(pool) => ui::inline(12.0).child(pool).child(options).build(),
        None => options,
    };
    ui::machine_row(
        None,
        ui::titled(theme, heading, sub.as_deref()),
        Some(trailing),
        true,
    )
    .style(Style::new().wrap(true))
}

#[derive(Clone)]
enum LoginTarget {
    Primary,
    Pooled(AccountId),
}

impl LoginTarget {
    fn submit(&self, engine: EngineId) -> ViewAction {
        match self {
            Self::Primary => ViewAction::EngineCode(engine),
            Self::Pooled(account) => ViewAction::PooledCode(engine, account.clone()),
        }
    }

    fn cancel(&self) -> EngineCommand {
        match self {
            Self::Primary => EngineCommand::CancelLogin {},
            Self::Pooled(account) => EngineCommand::RemoveAccount {
                account: account.clone(),
            },
        }
    }
}

fn code_page(url: &str) -> Option<&str> {
    url.strip_prefix("https://")
        .filter(|address| !address.contains(['?', '#']))
}

fn sign_in_instruction(
    engine: EngineId,
    url: Option<&str>,
    code: Option<&str>,
    accepts_code: bool,
) -> String {
    let name = engine.display_name();
    match (url, code) {
        (url, Some(_)) => url.and_then(code_page).map_or_else(
            || "Enter this code on the sign-in page.".to_owned(),
            |address| format!("Enter this code at {address}."),
        ),
        (Some(_), None) if accepts_code => {
            format!("Approve {name} in your browser, then paste the code it gives you.")
        }
        (Some(_), None) => format!("Approve {name} in your browser to finish."),
        (None, None) => format!("Waiting for {name}…"),
    }
}

fn sign_ins(status: &EngineStatus) -> impl Iterator<Item = (&SignInState, LoginTarget)> {
    std::iter::once((&status.sign_in, LoginTarget::Primary)).chain(
        status
            .accounts
            .iter()
            .map(|pooled| (&pooled.sign_in, LoginTarget::Pooled(pooled.id.clone()))),
    )
}

fn code_key(engine: EngineId) -> String {
    format!("settings-engine-login-code-{engine}")
}

fn code_field(
    field: &Rc<std::cell::RefCell<editor_ui::text::Editor>>,
    engine: EngineId,
    submit: ViewAction,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let send = Rc::clone(emit);
    let editor = EditorController::from_shared(Rc::clone(field), move |event| match event {
        EditorEvent::Changed => send(ViewAction::EngineEdited),
        EditorEvent::PresentationChanged => send(ViewAction::EnginePresentationChanged),
        EditorEvent::Submitted | EditorEvent::CommandSubmitted => send(submit.clone()),
        EditorEvent::SelectionChanged { .. }
        | EditorEvent::List(_)
        | EditorEvent::PastedFiles { .. } => {}
    });
    ui::field(
        theme,
        "Code",
        ui::input(
            theme,
            editor.element_with_notice_keyed(
                code_key(engine),
                Mode::SingleLine,
                theme,
                "Paste the code",
                true,
                false,
            ),
        ),
    )
}

fn sign_in_form(
    controller: &SettingsController,
    engine: EngineId,
    sign_in: &SignInState,
    target: &LoginTarget,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let SignInState::LoggingIn {
        url,
        code,
        accepts_code,
    } = sign_in
    else {
        return None;
    };
    let field = accepts_code
        .then(|| controller.engines.login_codes.get(&engine))
        .flatten();
    let pasted = field.is_some_and(|field| !field.borrow().text().trim().is_empty());
    let make = |key: &str, label: &str, tone, disabled, action| {
        button(
            theme,
            format!("settings-engine-{key}-{engine}"),
            label,
            tone,
            disabled,
            action,
            Rc::clone(emit),
        )
    };
    let next = |ready| {
        if ready {
            ButtonTone::Primary
        } else {
            ButtonTone::Neutral
        }
    };
    let links = url.as_ref().map(|url| {
        let copy = match code {
            Some(code) => make(
                "copy-code",
                "Copy code",
                ButtonTone::Neutral,
                false,
                ViewAction::CopyText(code.clone()),
            ),
            None => make(
                "copy-link",
                "Copy link",
                ButtonTone::Neutral,
                false,
                ViewAction::CopyText(url.clone()),
            ),
        };
        let open = make(
            "open",
            "Open sign-in page",
            next(!pasted),
            false,
            ViewAction::OpenUrl(url.clone()),
        );
        ui::halves(8.0, copy, open)
    });
    let cancelling = controller.engines.cancelling.contains(&engine);
    let cancel = make(
        "cancel-login",
        if cancelling {
            "Cancelling…"
        } else {
            "Cancel"
        },
        ButtonTone::Quiet,
        cancelling,
        ViewAction::EngineAction(engine, target.cancel()),
    );
    let submit = field.map(|_| {
        make(
            "code",
            "Submit code",
            next(pasted),
            !pasted || controller.engines.busy.contains(&engine),
            target.submit(engine),
        )
    });
    Some(
        ui::stack_gap(16.0)
            .child(ui::desc(
                theme,
                sign_in_instruction(engine, url.as_deref(), code.as_deref(), *accepts_code),
            ))
            .children(
                code.as_deref()
                    .map(|code| ui::otp(theme, code, "Sign-in code")),
            )
            .children(links)
            .children(
                field.map(|field| code_field(field, engine, target.submit(engine), theme, emit)),
            )
            .child(ui::footer(
                None,
                ui::actions().child(cancel).children(submit).build(),
            ))
            .build(),
    )
}

fn api_key_form(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let field = controller.engines.api_key()?;
    let send = Rc::clone(emit);
    let editor = EditorController::from_shared(Rc::clone(field), move |event| match event {
        EditorEvent::Submitted | EditorEvent::CommandSubmitted => send(ViewAction::SaveApiKey),
        EditorEvent::Changed | EditorEvent::PresentationChanged => {
            send(ViewAction::EnginePresentationChanged);
        }
        EditorEvent::SelectionChanged { .. }
        | EditorEvent::List(_)
        | EditorEvent::PastedFiles { .. } => {}
    })
    .password();
    let key = ui::field(
        theme,
        "API Key",
        ui::input(
            theme,
            editor.element_with_notice_keyed(
                "settings-codex-api-key",
                Mode::SingleLine,
                theme,
                "sk-…",
                true,
                false,
            ),
        ),
    );
    let actions = ui::actions()
        .child(button(
            theme,
            "settings-codex-api-key-cancel",
            "Cancel",
            ButtonTone::Quiet,
            false,
            ViewAction::CancelApiKey,
            Rc::clone(emit),
        ))
        .child(button(
            theme,
            "settings-codex-api-key-save",
            "Save",
            ButtonTone::Primary,
            false,
            ViewAction::SaveApiKey,
            Rc::clone(emit),
        ))
        .build();
    Some(ui::stack_gap(16.0).child(key).child(actions).build())
}

fn account_choice(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let make = |key: &str, label: &str, tone, action| {
        button(
            theme,
            key,
            label,
            tone,
            controller.engines.busy.contains(&EngineId::Codex),
            action,
            Rc::clone(emit),
        )
    };
    ui::stack_gap(16.0)
        .child(ui::desc(
            theme,
            "Sign in with your ChatGPT account, or use an OpenAI API key.",
        ))
        .child(ui::halves(
            8.0,
            make(
                "settings-codex-use-key",
                "Use an API key",
                ButtonTone::Neutral,
                ViewAction::OpenApiKey,
            ),
            make(
                "settings-codex-use-account",
                "Sign in",
                ButtonTone::Primary,
                ViewAction::AddAccount(EngineId::Codex),
            ),
        ))
        .build()
}

pub(crate) fn shows_add_account_form(
    controller: &SettingsController,
    status: &EngineStatus,
) -> bool {
    !controller.engines.cancelling.contains(&status.engine)
        && (controller
            .engines
            .adding
            .as_ref()
            .is_some_and(|adding| adding.engine() == status.engine)
            || sign_ins(status).any(|(state, _)| matches!(state, SignInState::LoggingIn { .. })))
}

pub(crate) fn add_account_form(
    controller: &SettingsController,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<(Element, Option<String>)> {
    let engine = status.engine;
    if !shows_add_account_form(controller, status) {
        return None;
    }
    let signing_in = sign_ins(status)
        .find_map(|(state, target)| sign_in_form(controller, engine, state, &target, theme, emit));
    let (form, focus) = match (signing_in, &controller.engines.adding) {
        (Some(form), _) => (form, Some(code_key(engine))),
        (None, Some(adding)) if adding.engine() == engine => match adding {
            Adding::Choosing => (account_choice(controller, theme, emit), None),
            Adding::ApiKey(_) => (
                api_key_form(controller, theme, emit)?,
                Some("settings-codex-api-key".to_owned()),
            ),
            Adding::Starting(_) => (
                ui::desc(theme, sign_in_instruction(engine, None, None, false)),
                None,
            ),
        },
        (None, _) => return None,
    };
    let problem = controller
        .engines
        .errors
        .get(&engine)
        .map(|problem| ui::problem(theme, "settings-engine-form-error", problem).build());
    Some((
        ui::stack_gap(16.0).children(problem).child(form).build(),
        focus,
    ))
}

pub(crate) fn dismiss_account(
    controller: &mut SettingsController,
    core: &Core,
    engine: EngineId,
    reason: DialogDismissReason,
) {
    let signing_in = core
        .active_host()
        .and_then(|host| host.engines.get(&engine))
        .and_then(|status| {
            sign_ins(status)
                .find(|(state, _)| matches!(state, SignInState::LoggingIn { .. }))
                .map(|(_, target)| target)
        });
    match (signing_in, reason) {
        (Some(_), DialogDismissReason::Backdrop) => {}
        (Some(target), DialogDismissReason::Escape | DialogDismissReason::CloseButton) => {
            controller.engine_action(core, engine, target.cancel());
        }
        (None, _) => controller.engines.adding = None,
    }
}

fn add_account(
    controller: &SettingsController,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    if !matches!(status.install, InstallState::Installed { .. }) {
        return None;
    }
    let engine = status.engine;
    let signing_in =
        sign_ins(status).any(|(state, _)| matches!(state, SignInState::LoggingIn { .. }));
    Some(button(
        theme,
        format!("settings-add-account-{engine}"),
        "Add new",
        ButtonTone::Primary,
        signing_in || controller.engines.busy.contains(&engine),
        if engine == EngineId::Codex {
            ViewAction::ChooseAccount
        } else {
            ViewAction::AddAccount(engine)
        },
        Rc::clone(emit),
    ))
}

fn pooled_account(
    controller: &SettingsController,
    engine: EngineId,
    pooled: &artisan_api::AccountStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let mut content = Vec::new();
    if let SignInState::Failed { message } = &pooled.sign_in {
        content.push(failure(
            theme,
            format!("settings-engine-account-error-{engine}-{}", pooled.id),
            "Couldn't read this account.".to_owned(),
            message,
        ));
    }
    content.push(account_row(
        theme,
        &pooled.sign_in,
        controller.gear.as_ref(),
        Gear::PooledAccount(engine, pooled.id.clone()),
        Some(pool_switch(
            theme,
            engine,
            Seat::Pooled {
                account: pooled.id.clone(),
            },
            pooled.pooling,
            emit,
        )),
        emit,
    ));
    let name = match &pooled.sign_in {
        SignInState::SignedIn { account, .. } => account.clone().unwrap_or_default(),
        SignInState::Unknown
        | SignInState::SignedOut
        | SignInState::LoggingIn { .. }
        | SignInState::Failed { .. } => String::new(),
    };
    Row::custom(name, "", content)
}

fn status_row(theme: &ArtisanTheme, copy: &str) -> Row<Element> {
    Row::Accompanying(ui::row_of(
        theme,
        ui::typed(theme, ui::LABEL, Ink::Muted, copy),
        None,
        false,
    ))
}

fn account(
    controller: &SettingsController,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let engine = status.engine;
    let pooled = engine.pools_accounts() && !status.accounts.is_empty();
    let mut blocks = Vec::new();
    match &status.sign_in {
        SignInState::SignedIn { account, .. } => blocks.push(Row::custom(
            account.clone().unwrap_or_default(),
            "",
            vec![account_row(
                theme,
                &status.sign_in,
                controller.gear.as_ref(),
                Gear::Account(engine),
                pooled.then(|| {
                    pool_switch(theme, engine, Seat::Primary, status.primary_pooling, emit)
                }),
                emit,
            )],
        )),
        SignInState::Failed { message } => blocks.push(Row::Accompanying(failure(
            theme,
            format!("settings-engine-account-error-{engine}"),
            "Couldn't read the account status.".to_owned(),
            message,
        ))),
        SignInState::SignedOut if engine == EngineId::OpenCode => {
            blocks.push(Row::Accompanying(ui::machine_row(
                None,
                ui::titled(
                    theme,
                    ui::label(theme, "Not signed in"),
                    Some("Free models only"),
                ),
                None,
                true,
            )));
        }
        SignInState::Unknown => blocks.push(status_row(theme, "Checking accounts…")),
        SignInState::SignedOut => blocks.push(status_row(theme, "No accounts connected")),
        SignInState::LoggingIn { .. } => blocks.push(status_row(theme, "Signing in…")),
    }
    blocks.extend(
        status
            .accounts
            .iter()
            .filter(|pooled| !matches!(pooled.sign_in, SignInState::LoggingIn { .. }))
            .map(|pooled| pooled_account(controller, engine, pooled, theme, emit)),
    );
    Section::new(
        Some("Accounts"),
        if engine == EngineId::Codex {
            "sign in login api key"
        } else {
            "sign in login"
        },
        Body::Rows(blocks),
    )
    .action(add_account(controller, status, theme, emit))
}

pub(crate) fn gear_entries(gear: &Gear) -> Vec<Entry<ViewAction>> {
    match gear {
        Gear::Account(engine) => vec![Entry::Item(
            MenuItem::new(
                ViewAction::EngineAction(*engine, EngineCommand::Logout {}),
                "Remove account",
                Icon::Trash,
            )
            .danger(),
        )],
        Gear::PooledAccount(engine, account) => vec![Entry::Item(
            MenuItem::new(
                ViewAction::EngineAction(
                    *engine,
                    EngineCommand::RemoveAccount {
                        account: account.clone(),
                    },
                ),
                "Remove account",
                Icon::Trash,
            )
            .danger(),
        )],
        Gear::Computer(_) | Gear::Mcp(_) | Gear::Skill(_) | Gear::Memory(_) | Gear::Browser(_) => {
            Vec::new()
        }
    }
}

pub(crate) fn page(
    controller: &SettingsController,
    host: &HostData,
    engine: EngineId,
    selected: SettingsPage,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let label = engine.display_name();
    let Some(status) = host.engines.get(&engine) else {
        let note = if host.is_live() {
            format!("This Forge reported no {label} engine.")
        } else {
            "Waiting for the Forge to connect…".into()
        };
        return vec![Section::new(
            None,
            "",
            Body::Rows(vec![Row::Accompanying(ui::note(theme, &note))]),
        )];
    };
    let mut sections = Vec::new();
    if selected.shows(SettingsSection::Installation(engine)) {
        sections.push(installation(controller, host, status, theme, emit));
    }
    if !engine.behaviours().is_empty() && selected.shows(SettingsSection::Behaviour(engine)) {
        sections.push(behaviour(host, engine, theme, emit));
    }
    if selected.shows(SettingsSection::Account(engine)) {
        sections.push(account(controller, status, theme, emit));
    }
    sections
}

fn plan_label(plan: Option<&PlanReading>) -> Option<String> {
    plan.and_then(PlanReading::label).map(str::to_owned)
}

pub(crate) fn add_account_command(status: Option<&EngineStatus>) -> EngineCommand {
    match status {
        Some(status)
            if status.engine.pools_accounts()
                && matches!(status.sign_in, SignInState::SignedIn { .. }) =>
        {
            EngineCommand::AddAccount {}
        }
        Some(_) | None => EngineCommand::Login {},
    }
}

pub fn setup(
    controller: &SettingsController,
    status: &EngineStatus,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let engine = status.engine;
    let block = |form: Element| {
        ui::centered_card(
            theme,
            ui::block(
                ui::stack_gap(14.0)
                    .child(ui::label(
                        theme,
                        format!("Sign in to {}", engine.display_name()),
                    ))
                    .child(form)
                    .build(),
            ),
        )
    };
    let mut forms = Vec::new();
    for (state, target) in sign_ins(status) {
        forms.extend(sign_in_form(controller, engine, state, &target, theme, emit).map(block));
        if let SignInState::Failed { message } = state {
            forms.push(ui::note(theme, message));
        }
    }
    if engine == EngineId::Codex {
        forms.extend(api_key_form(controller, theme, emit).map(block));
    }
    (!forms.is_empty()).then(|| ui::stack(editor_ui::kit::Space::S8).children(forms).build())
}
