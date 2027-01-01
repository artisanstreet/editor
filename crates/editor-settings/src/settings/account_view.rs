use super::{
    controller::SettingsController,
    search::{self, Detail, Row, Section, Terms},
    ui::{self, Ink},
    view::ViewAction,
};
use aqua_core::TextPurpose;
use aqua_ui::element::{Container, Element};
use editor_core::account::BrowserSignIn;
use editor_core::account::Provider;
use editor_core::{AccountLink, AccountPhase, Core};
use editor_ui::{
    carved::{
        RADIUS_MD, Type,
        avatar::{Avatar, avatar},
    },
    kit::{ButtonTone, Space, TextRole},
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::rc::Rc;

fn text(theme: &ArtisanTheme, value: impl Into<String>, muted: bool) -> Element {
    let ink = if muted { Ink::Muted } else { Ink::Plain };
    ui::text(theme, TextRole::Label, ink, value)
}
fn button(
    theme: &ArtisanTheme,
    id: impl Into<String>,
    label: &str,
    tone: ButtonTone,
    disabled: bool,
    action: ViewAction,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    ui::button(theme, id, label, tone, disabled, move || {
        emit(action.clone());
    })
}
fn line(theme: &ArtisanTheme, title: impl Into<String>, detail: impl Into<String>) -> Container {
    ui::stack(Space::S4)
        .child(text(theme, title, false))
        .child(text(theme, detail, true))
}
pub(super) fn editor(
    bare: bool,
    state: Rc<std::cell::RefCell<editor_ui::text::Editor>>,
    (key, purpose): (&'static str, TextPurpose),
    placeholder: &'static str,
    submit: ViewAction,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    EditorController::from_shared(state, move |event| match event {
        EditorEvent::Submitted | EditorEvent::CommandSubmitted => emit(submit.clone()),
        EditorEvent::Changed => emit(ViewAction::AccountEdited),
        EditorEvent::PresentationChanged => emit(ViewAction::AccountPresentationChanged),
        EditorEvent::SelectionChanged { .. }
        | EditorEvent::List(_)
        | EditorEvent::PastedFiles { .. } => {}
    })
    .purpose(purpose)
    .element_with_notice_keyed(key, Mode::SingleLine, theme, placeholder, bare, false)
}

#[expect(
    clippy::too_many_lines,
    reason = "the sign-in card renders each account phase as one branch of a single layout"
)]
fn sign_in(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let action = |id, label, tone, disabled, action| {
        button(theme, id, label, tone, disabled, action, Rc::clone(emit))
    };
    let start = || {
        action(
            "sign-in-start-over",
            "Start over",
            ButtonTone::Neutral,
            false,
            ViewAction::AccountDismiss,
        )
    };
    let mut body = ui::stack(Space::S8);
    match core.account().phase() {
        AccountPhase::SignedOut { .. }
        | AccountPhase::Requesting
        | AccountPhase::Browser { .. }
        | AccountPhase::Passkey
        | AccountPhase::Error { .. } => {
            let busy = matches!(
                core.account().phase(),
                AccountPhase::Requesting | AccountPhase::Browser { .. } | AccountPhase::Passkey
            );
            body = body
                .child(text(theme, "Email", false))
                .child(editor(
                    false,
                    Rc::clone(&controller.sign_in.email),
                    ("sign-in-email", TextPurpose::Email),
                    "you@example.com",
                    ViewAction::AccountRequestLink,
                    theme,
                    Rc::clone(emit),
                ))
                .child(
                    ui::actions()
                        .child(action(
                            "sign-in-submit",
                            if busy {
                                "Sending…"
                            } else {
                                "Email me a sign-in link"
                            },
                            ButtonTone::Primary,
                            busy,
                            ViewAction::AccountRequestLink,
                        ))
                        .build(),
                );
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            if !busy {
                body = body.child(
                    ui::actions()
                        .child(action(
                            "sign-in-browser",
                            "Continue in browser",
                            ButtonTone::Neutral,
                            false,
                            ViewAction::AccountBrowser(BrowserSignIn::ExistingSession),
                        ))
                        .build(),
                );
            }
            if let AccountPhase::Error { message } = core.account().phase() {
                body = body.child(
                    ui::problem(
                        theme,
                        "sign-in-error",
                        &editor_core::Problem::new(message.clone()),
                    )
                    .action(start())
                    .build(),
                );
            }
        }
        AccountPhase::DeviceApproval { code } => {
            body = body
                .child(text(
                    theme,
                    format!("Approve in your browser only if the code is {code}."),
                    false,
                ))
                .child(ui::actions().child(start()).build());
        }
        AccountPhase::Restoring => {
            body = body.child(text(theme, "This device's sign-in was saved by an earlier Editor. Checking it with the account service…", true))
                .child(ui::actions().child(action("sign-in-retry", "Try again", ButtonTone::Neutral, false, ViewAction::AccountRefresh)).child(action("sign-in-use-another", "Use another account", ButtonTone::Neutral, false, ViewAction::AccountSignOut)).build());
        }
        AccountPhase::Pending { email, .. } => {
            body = body
                .child(text(
                    theme,
                    format!("Check {email} for the sign-in link, then open it."),
                    false,
                ))
                .child(text(theme, "Waiting for the email approval…", true))
                .child(ui::actions().child(start()).build());
        }
        AccountPhase::EmailApproved { approval, .. } => {
            let (email, challenge) = (&approval.email, &approval.challenge);
            body = body
                .child(text(theme, format!("Approved for {email}"), false))
                .child(text(theme, challenge.instruction(), true));
            if challenge.needs_code() {
                body = body.child(editor(
                    false,
                    Rc::clone(&controller.sign_in.second_factor),
                    ("sign-in-second-factor", TextPurpose::OneTimeCode),
                    "6-digit code",
                    ViewAction::AccountFinish,
                    theme,
                    Rc::clone(emit),
                ));
            }
            body = body.child(
                ui::actions()
                    .child(start())
                    .child(action(
                        "sign-in-finish",
                        "Finish sign-in",
                        ButtonTone::Primary,
                        false,
                        ViewAction::AccountFinish,
                    ))
                    .build(),
            );
        }
        AccountPhase::Finalizing { .. } => {
            body = body.child(text(theme, "Finishing the sign-in…", true));
        }
        AccountPhase::Authenticated { .. } => {}
    }
    body.build()
}

pub fn forges(core: &Core, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let account = core.account();
    let machines = account.machines();
    let mut rows = ui::stack(Space::S12);
    if machines.is_empty() {
        rows = rows.child(text(theme, "No computers on this account yet.", true));
    }
    for machine in machines {
        let id = machine.id.clone();
        let live = core.machine_live(&id);
        let connecting = core.machine_connecting(&id);
        let (kind, label, tone, action) = if live {
            (
                "open",
                "Open",
                ButtonTone::Quiet,
                ViewAction::ForgeOpen(id.clone()),
            )
        } else {
            (
                "connect",
                if connecting {
                    "Connecting…"
                } else {
                    "Connect"
                },
                ButtonTone::Primary,
                ViewAction::ForgeConnect(id.clone()),
            )
        };
        let seen = machine.last_seen_at.as_deref().map_or_else(
            || "Never connected".to_owned(),
            |seen| format!("Last seen {seen}"),
        );
        rows = rows.child(
            line(theme, machine.label, seen)
                .child(
                    ui::actions()
                        .child(button(
                            theme,
                            format!("forges-{kind}-{id}"),
                            label,
                            tone,
                            connecting,
                            action,
                            Rc::clone(emit),
                        ))
                        .child(button(
                            theme,
                            format!("forges-remove-{id}"),
                            "Remove",
                            ButtonTone::Quiet,
                            false,
                            ViewAction::ForgeRemove(id),
                            Rc::clone(emit),
                        ))
                        .build(),
                )
                .build(),
        );
    }
    if let Some(error) = account.last_error() {
        rows = rows.child(ui::problem(theme, "account-error", error).build());
    }
    rows.build()
}

fn upgrade(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let providers = matches!(
        core.account().phase(),
        AccountPhase::SignedOut { .. } | AccountPhase::Error { .. }
    )
    .then(|| {
        ui::actions()
            .children(Provider::ALL.map(|provider| {
                button(
                    theme,
                    format!("upgrade-{}", provider.name()),
                    &format!("Continue with {}", provider.name()),
                    ButtonTone::Neutral,
                    false,
                    ViewAction::AccountBrowser(BrowserSignIn::Provider(provider)),
                    Rc::clone(emit),
                )
            }))
            .build()
    });
    let cancel = button(
        theme,
        "upgrade-cancel",
        "Cancel",
        ButtonTone::Neutral,
        false,
        ViewAction::AccountSignOut,
        Rc::clone(emit),
    );
    Section::whole(
        "Upgrade to Artisan Cloud",
        "sign in account",
        ui::card(
            theme,
            vec![
                ui::row(
                    theme,
                    "Sign in or create an account",
                    "Your threads, engines and settings on this computer come with you.",
                    Some(cancel),
                ),
                ui::block(
                    ui::stack(Space::S16)
                        .child(sign_in(controller, core, theme, emit))
                        .children(providers)
                        .build(),
                ),
                agreement(theme, emit),
            ],
        ),
    )
}

fn agreement(theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let links = [
        ("upgrade-terms", "Terms of Service", AccountLink::Terms),
        ("upgrade-privacy", "Privacy Policy", AccountLink::Privacy),
    ]
    .map(|(id, label, link)| {
        button(
            theme,
            id,
            label,
            ButtonTone::Quiet,
            false,
            ViewAction::OpenUrl(link.url()),
            Rc::clone(emit),
        )
    });
    ui::row(
        theme,
        "Terms and privacy",
        "By continuing, you agree to both.",
        Some(ui::actions().children(links).build()),
    )
}

fn local(core: &Core, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Section<Element> {
    let upgrade = button(
        theme,
        "local-upgrade",
        "Upgrade to Artisan Cloud",
        ButtonTone::Primary,
        false,
        ViewAction::Upgrade,
        Rc::clone(emit),
    );
    let marketplace = Rc::clone(emit);
    let toggle = editor_ui::switch::Switch::new(
        "local-marketplace",
        *theme,
        core.account().marketplace_allowed(),
        "Marketplace",
    )
    .on_change(move |allow| marketplace(ViewAction::MarketplaceAccess(allow)))
    .build();
    let mut rows = vec![
        Row::described(
            "Local account",
            "cloud",
            "Your workspace stays on this computer. Upgrade to keep your work and connect more computers.",
            Detail::WhenMatched,
            Some(upgrade),
        ),
        Row::described(
            "Marketplace",
            "",
            "Allow online searches and downloads without an Artisan account.",
            Detail::WhenMatched,
            Some(toggle),
        ),
    ];
    if let Some(problem) = core.account().last_error() {
        rows.push(Row::Accompanying(ui::block(
            ui::problem(theme, "local-account-error", problem).build(),
        )));
    }
    Section::rows("Account", rows)
}

pub(crate) fn page(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    account: Option<&editor_ui::chrome::account::Account>,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    if core.account().is_local() {
        return if core.account().upgrading() {
            vec![upgrade(controller, core, theme, emit)]
        } else {
            vec![
                local(core, theme, emit),
                Section::rows("Privacy", sharing_rows(core, theme, emit)),
            ]
        };
    }
    let Some(profile) = core.account().profile() else {
        return vec![Section::whole(
            "Sign in",
            "login email",
            ui::card(
                theme,
                vec![ui::block(sign_in(controller, core, theme, emit))],
            ),
        )];
    };
    let username = profile
        .username
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let display_name = match profile.display_name.trim() {
        "" => username.unwrap_or("Artisan account"),
        name => name,
    };
    let portrait = avatar(
        theme,
        account,
        display_name,
        Avatar {
            edge: 40.0,
            radius: RADIUS_MD,
            initial: Type::sans(16.0, 22.0, 500),
            ring: false,
        },
    );
    let policies = ui::actions()
        .child(button(
            theme,
            "account-terms",
            "Terms of Service",
            ButtonTone::Quiet,
            false,
            ViewAction::OpenUrl(AccountLink::Terms.url()),
            Rc::clone(emit),
        ))
        .child(button(
            theme,
            "account-privacy",
            "Privacy Policy",
            ButtonTone::Quiet,
            false,
            ViewAction::OpenUrl(AccountLink::Privacy.url()),
            Rc::clone(emit),
        ))
        .build();
    let mut privacy = sharing_rows(core, theme, emit);
    privacy.push(Row::setting(
        "Policies",
        "legal terms service privacy policy",
        policies,
    ));
    let management = super::management::sections(controller, core, theme, emit, portrait);
    management
        .yours
        .into_iter()
        .chain([Section::rows("Privacy", privacy), management.access])
        .collect()
}

fn sharing_rows(
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Row<Element>> {
    use editor_core::telemetry::{CRASHES_KEY, USAGE_KEY};
    let mut rows = vec![
        sharing_row(core, theme, emit, USAGE_KEY, "telemetry analytics tracking"),
        sharing_row(core, theme, emit, CRASHES_KEY, "telemetry error tracking"),
    ];
    if let Some(id) = core.telemetry().install_id() {
        rows.push(Row::Found {
            terms: Terms::named("Analytics ID", "telemetry identifier delete data"),
            content: search::Content::Custom(vec![ui::value_row(
                theme,
                "Analytics ID",
                ui::Value::text(id.as_str()),
                Some(button(
                    theme,
                    "account-analytics-id",
                    "Copy",
                    ButtonTone::Neutral,
                    false,
                    ViewAction::CopyText(id.as_str().to_owned()),
                    Rc::clone(emit),
                )),
            )]),
        });
    }
    rows
}

fn sharing_row(
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
    key: &'static str,
    keywords: &'static str,
) -> Row<Element> {
    let sharing = artisan_api::switch_decl(key);
    let change = Rc::clone(emit);
    let share = editor_ui::switch::Switch::new(
        format!("account-{key}"),
        *theme,
        sharing.switch(core.settings().get(key)).on(),
        sharing.label,
    )
    .on_change(move |allow| change(ViewAction::SetSharing(key, allow)))
    .build();
    Row::described(
        sharing.label,
        keywords,
        sharing.description,
        Detail::WhenMatched,
        Some(share),
    )
}
