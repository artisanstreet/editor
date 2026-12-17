use super::{
    controller::{Gear, SettingsController},
    ui::{self, Ink},
    view::ViewAction,
};
use aqua_core::TextPurpose;
use aqua_ui::element::{Container, Element};
use editor_core::account::HAS_LOCAL_FORGE;
use editor_core::account::Provider;
use editor_core::{AccountLink, AccountMachine, AccountPhase, Core, ForgePath, LocalForge};
use editor_ui::{
    carved::{
        Carve, RADIUS_MD, Type,
        avatar::{Avatar, avatar},
        button::{CarvedButton, Content, Tone},
        glyph::{Icon, glyph},
    },
    kit::{ButtonTone, Space, TextRole},
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::rc::Rc;

const PROFILE_NAME: Type = Type::sans(17.0, 22.0, 500);
const PROFILE_HANDLE: Type = Type::sans(14.0, 18.0, 400);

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
        EditorEvent::Submitted => emit(submit.clone()),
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
        AccountPhase::SignedOut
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
            let (email, totp_required) = (&approval.email, &approval.totp_required);
            body = body
                .child(text(theme, format!("Approved for {email}"), false))
                .child(text(
                    theme,
                    if *totp_required {
                        "Enter the 6-digit code from your authenticator app, or a recovery code."
                    } else {
                        "Finish signing in on this device."
                    },
                    true,
                ));
            if *totp_required {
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

fn local_forge(
    forge: &LocalForge,
    email: &str,
) -> (String, Option<(&'static str, &'static str, ViewAction)>) {
    match forge {
        LocalForge::Unknown => ("Its Forge hasn't answered yet.".to_owned(), None),
        LocalForge::Unenrolled => (
            "Its Forge isn't on the account.".to_owned(),
            Some(("forges-pair", "Pair this machine", ViewAction::ForgeEnroll)),
        ),
        LocalForge::Pending => (
            "Its Forge waits for its enrollment code to be claimed below.".to_owned(),
            None,
        ),
        LocalForge::Claimed { email: claimed } => (
            format!(
                "Its Forge is claimed for {}.",
                claimed.as_deref().unwrap_or(email)
            ),
            Some(("forges-confirm", "Confirm", ViewAction::ForgeConfirm)),
        ),
        LocalForge::Enrolled { .. } => (
            "Its Forge is on the account and connects directly.".to_owned(),
            None,
        ),
        LocalForge::Revoked { .. } => (
            "Its Forge was removed from the account.".to_owned(),
            Some(("forges-pair", "Pair it again", ViewAction::ForgeEnroll)),
        ),
        LocalForge::OtherAccount => ("Its Forge belongs to another account.".to_owned(), None),
    }
}

pub fn forges(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    machines(controller, core, theme, emit)
}

fn machine_row(
    core: &Core,
    theme: &ArtisanTheme,
    machine: AccountMachine,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let carve = Carve::of(theme);
    let id = machine.id;
    let live = core.machine_live(&id);
    let connecting = core.machine_connecting(&id);
    let connection = match (core.machine_path(&id), connecting) {
        (Some(ForgePath::SameMachine), _) => "Connected directly",
        (Some(ForgePath::Lan), _) => "Connected directly on your network",
        (Some(ForgePath::Overlay), _) => "Connected directly over a private network",
        (Some(ForgePath::Public), _) => "Connected directly over the internet",
        (Some(ForgePath::Relay), _) => "Connected via ADR",
        (None, true) => "Connecting…",
        (None, false) => "Disconnected",
    };
    let reconnect = (!live).then(|| {
        let send = Rc::clone(emit);
        let target = id.clone();
        ui::carved(
            theme,
            format!("forges-connect-{id}"),
            Tone::Horizon,
            Content::Icon(
                if connecting {
                    Icon::Spinner
                } else {
                    Icon::Refresh
                },
                format!("Reconnect {}", machine.label),
            ),
            connecting,
            move || send(ViewAction::ForgeConnect(target.clone())),
        )
    });
    let gear = Gear::Computer(id);
    let send = Rc::clone(emit);
    let open = gear.clone();
    let controls = ui::actions()
        .children(reconnect)
        .child(ui::gear(
            theme,
            gear.key(),
            format!("{} options", machine.label),
            move || send(ViewAction::Gear(Some(open.clone()))),
        ))
        .build();
    ui::machine_row(
        Some(ui::tile(glyph(Icon::Laptop, 20.0, carve.ink_dim))),
        ui::titled(theme, ui::label(theme, machine.label), Some(connection)),
        Some(controls),
        true,
    )
}

pub(crate) fn computers(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Element> {
    let account = core.account();
    let email = account
        .profile()
        .map_or_default(|profile| profile.email.as_str());
    let mut machines: Vec<Element> = account
        .machines()
        .into_iter()
        .map(|machine| machine_row(core, theme, machine, emit))
        .collect();
    if machines.is_empty() {
        machines.push(ui::row(theme, "No computers on this account yet", "", None));
    }
    let mut enroll = Vec::new();
    let (detail, action) = local_forge(&account.local_forge(), email);
    if let Some((id, label, action)) = action.filter(|_| HAS_LOCAL_FORGE) {
        let send = Rc::clone(emit);
        let check = Rc::clone(emit);
        enroll.push(ui::row(
            theme,
            "This computer",
            &detail,
            Some(
                ui::actions()
                    .child(ui::carved(
                        theme,
                        "forges-check",
                        Tone::Secondary,
                        Content::Icon(Icon::Refresh, "Check again".to_owned()),
                        false,
                        move || check(ViewAction::ForgeRefresh),
                    ))
                    .child(ui::button(
                        theme,
                        id,
                        label,
                        ButtonTone::Neutral,
                        false,
                        move || send(action.clone()),
                    ))
                    .build(),
            ),
        ));
    }
    let claim = Rc::clone(emit);
    enroll.push(ui::block(
        ui::stack_gap(12.0)
            .width(aqua_ui::style::Length::Pct(100.0))
            .child(ui::markdown(
                theme,
                ui::DESC,
                Ink::Muted,
                "Run `ae account enroll` on the other machine and paste the code below.",
            ))
            .child(
                ui::inline(10.0)
                    .width(aqua_ui::style::Length::Pct(100.0))
                    .child(ui::input(
                        theme,
                        editor(
                            true,
                            Rc::clone(&controller.forge_code),
                            ("forges-code", TextPurpose::Plain),
                            "ART-8K2P-9X4M",
                            ViewAction::ForgeClaim,
                            theme,
                            Rc::clone(emit),
                        ),
                    ))
                    .child(ui::button(
                        theme,
                        "forges-claim",
                        "Claim",
                        ButtonTone::Primary,
                        false,
                        move || claim(ViewAction::ForgeClaim),
                    ))
                    .build(),
            )
            .build(),
    ));
    if let Some(error) = account.last_error() {
        enroll.push(ui::block(
            ui::problem(theme, "account-error", error).build(),
        ));
    }
    vec![
        ui::section(theme, "Computers", None, ui::card(theme, machines)),
        ui::section(theme, "Enroll Computer", None, ui::card(theme, enroll)),
    ]
}

#[expect(
    clippy::too_many_lines,
    reason = "the Forges page lays out its enrollment states in one top-to-bottom column"
)]
fn machines(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let account = core.account();
    let email = account
        .profile()
        .map_or_default(|profile| profile.email.as_str());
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
    let (detail, action) = local_forge(&account.local_forge(), email);
    let mut local_actions = ui::actions().child(button(
        theme,
        "forges-check",
        "Check again",
        ButtonTone::Neutral,
        false,
        ViewAction::ForgeRefresh,
        Rc::clone(emit),
    ));
    if let Some((id, label, action)) = action {
        local_actions = local_actions.child(button(
            theme,
            id,
            label,
            ButtonTone::Primary,
            false,
            action,
            Rc::clone(emit),
        ));
    }
    if HAS_LOCAL_FORGE {
        rows = rows.child(
            line(theme, "This machine", detail)
                .child(local_actions.build())
                .build(),
        );
    }
    rows = rows.child(
        ui::stack(Space::S4)
            .child(text(theme, "Another machine", false))
            .child(ui::markdown(
                theme,
                ui::DESC,
                Ink::Muted,
                "Run `ae account enroll` on it, then claim the code it printed.",
            ))
            .child(
                ui::actions()
                    .width(aqua_ui::style::Length::Pct(100.0))
                    .child(ui::grow(editor(
                        false,
                        Rc::clone(&controller.forge_code),
                        ("forges-code", TextPurpose::Plain),
                        "Code from another machine",
                        ViewAction::ForgeClaim,
                        theme,
                        Rc::clone(emit),
                    )))
                    .child(button(
                        theme,
                        "forges-claim",
                        "Claim",
                        ButtonTone::Primary,
                        false,
                        ViewAction::ForgeClaim,
                        Rc::clone(emit),
                    ))
                    .build(),
            )
            .build(),
    );
    if let Some(error) = account.last_error() {
        rows = rows.child(ui::problem(theme, "account-error", error).build());
    }
    rows.build()
}

fn stacked_pair(theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let rename = Rc::clone(emit);
    let sign_out = Rc::clone(emit);
    let top = CarvedButton::new(
        "account-edit",
        *theme,
        Tone::Secondary,
        Content::Icon(Icon::Gear, "Edit display name".to_owned()),
    )
    .size(38.0, 34.0)
    .on_activate(move |_| {
        rename(ViewAction::Manage(super::management::Action::Open(
            super::management::Edit::Name,
        )));
    })
    .build();
    let bottom = CarvedButton::new(
        "account-sign-out",
        *theme,
        Tone::Danger,
        Content::Icon(Icon::Logout, "Sign out".to_owned()),
    )
    .size(38.0, 38.0)
    .lift(8.0)
    .on_activate(move |_| sign_out(ViewAction::AccountSignOut))
    .build();
    ui::overlap(38.0, 64.0, vec![(26.0, bottom), (0.0, top)])
}

fn upgrade(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let providers = matches!(
        core.account().phase(),
        AccountPhase::SignedOut | AccountPhase::Error { .. }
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
                    ViewAction::AccountProvider(provider),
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
    ui::section(
        theme,
        "Upgrade to Artisan Cloud",
        None,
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

fn local(core: &Core, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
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
        ui::row(
            theme,
            "Local account",
            "Your workspace stays on this computer. Upgrade to keep your work and connect more computers.",
            Some(upgrade),
        ),
        ui::row(
            theme,
            "Marketplace",
            "Allow online searches and downloads without an Artisan account.",
            Some(toggle),
        ),
    ];
    if let Some(problem) = core.account().last_error() {
        rows.push(ui::block(
            ui::problem(theme, "local-account-error", problem).build(),
        ));
    }
    ui::section(theme, "Account", None, ui::card(theme, rows))
}

pub(crate) fn page(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    account: Option<&editor_ui::chrome::account::Account>,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    if core.account().is_local() {
        return if core.account().upgrading() {
            upgrade(controller, core, theme, emit)
        } else {
            local(core, theme, emit)
        };
    }
    let Some(profile) = core.account().profile() else {
        return ui::section(
            theme,
            "Sign in",
            None,
            ui::card(
                theme,
                vec![ui::block(sign_in(controller, core, theme, emit))],
            ),
        );
    };
    if let Some(edit) = super::management::editing(controller, core, theme, emit) {
        return edit;
    }
    let username = profile
        .username
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let handle = username.map(|name| format!("@{}", name.trim_start_matches('@')));
    let display_name = match profile.display_name.trim() {
        "" => username.unwrap_or("Artisan account"),
        name => name,
    };
    let identity = ui::inline(16.0)
        .child(avatar(
            theme,
            account,
            display_name,
            Avatar {
                edge: 64.0,
                radius: RADIUS_MD,
                initial: Type::sans(24.0, 32.0, 500),
                ring: false,
            },
        ))
        .child(
            ui::stack_gap(3.0)
                .child(ui::typed(theme, PROFILE_NAME, Ink::Plain, display_name))
                .children(handle.map(|handle| ui::typed(theme, PROFILE_HANDLE, Ink::Muted, handle)))
                .build(),
        )
        .build();
    let hero = ui::hero(identity, stacked_pair(theme, emit));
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
    ui::column()
        .child(ui::section(
            theme,
            "Profile",
            None,
            ui::card(
                theme,
                super::management::profile_rows(controller, core, theme, emit, hero),
            ),
        ))
        .children(super::management::sections(controller, core, theme, emit))
        .child(ui::section(
            theme,
            "Privacy and policies",
            None,
            ui::card(
                theme,
                vec![
                    telemetry_row(core, theme, emit),
                    ui::row(theme, "Legal", "", Some(policies)),
                ],
            ),
        ))
        .build()
}

fn telemetry_row(core: &Core, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let telemetry = artisan_api::switch_decl("telemetry");
    let change = Rc::clone(emit);
    let share = editor_ui::switch::Switch::new(
        "account-telemetry",
        *theme,
        telemetry.switch(core.settings().get(telemetry.key)).on(),
        telemetry.label,
    )
    .on_change(move |allow| change(ViewAction::SetTelemetry(allow)))
    .build();
    ui::row(theme, telemetry.label, telemetry.description, Some(share))
}
