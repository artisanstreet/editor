use super::{Action, Core, EngineId, Entry, InstallState, LocalForge, Mode, Page, Permissions, Rc};
use crate::frame::sign_in::card;
use crate::ui::{
    carved::button::{CarvedButton, Tone},
    kit::{IconSize, Space, Spaced, Surface, TextRole},
    text::mount::EditorController,
    theme::ArtisanTheme,
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::SignInState;

fn note(theme: &ArtisanTheme, words: impl Into<String>) -> Element {
    TextRole::Label
        .text(theme, words.into())
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .wrap(true)
        .build()
}

fn line(left: Element, right: Element) -> Element {
    Container::row()
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .spaced(Space::S12)
        .child(left)
        .child(right)
        .build()
}

impl Entry {
    fn control(
        &self,
        theme: &ArtisanTheme,
        label: &str,
        action: Action,
        tone: Tone,
        disabled: bool,
    ) -> Element {
        let target = Rc::clone(&self.setup.action);
        let suffix = match action {
            Action::Toggle(engine)
            | Action::Prefer(engine)
            | Action::Install(engine)
            | Action::Show(Page::Account(engine)) => engine.as_str(),
            Action::Pair
            | Action::Refresh
            | Action::Permissions(_)
            | Action::Show(_)
            | Action::Publish
            | Action::Open(_) => "setup",
        };
        CarvedButton::label(
            format!("setup-{suffix}-{label}"),
            *theme,
            tone,
            label.to_owned(),
        )
        .disabled(disabled)
        .on_activate(move |_| target.set(Some(action)))
        .build()
    }

    fn connection(core: &Core, engine: EngineId) -> (String, &'static str, Action, bool) {
        let login = Action::Show(Page::Account(engine));
        let status = core.active_host().and_then(|h| h.engines.get(&engine));
        match status.map(|s| (&s.install, &s.sign_in)) {
            Some((InstallState::Installed { .. }, SignInState::SignedIn { account, .. })) => (
                account.clone().unwrap_or_else(|| "Signed in".into()),
                "Ready",
                login,
                false,
            ),
            Some((InstallState::Installed { .. }, SignInState::Unknown)) => {
                ("Checking account…".into(), "Check", login, false)
            }
            Some((InstallState::Installed { .. }, SignInState::LoggingIn { .. })) => {
                ("Waiting for sign-in".into(), "Continue", login, true)
            }
            Some((
                InstallState::Installed { .. },
                SignInState::SignedOut | SignInState::Failed { .. },
            )) => ("Authorization required".into(), "Sign in", login, true),
            Some((InstallState::Downloading { received, .. }, _)) => (
                format!("Downloading · {} MB", received / 1_000_000),
                "Installing",
                Action::Install(engine),
                false,
            ),
            Some((InstallState::Verifying { .. }, _)) => (
                "Verifying download…".into(),
                "Installing",
                Action::Install(engine),
                false,
            ),
            Some((InstallState::Failed { message }, _)) => {
                (message.clone(), "Retry", Action::Install(engine), true)
            }
            Some((InstallState::Absent, _)) | None => (
                "Waiting for installation".into(),
                "Install",
                Action::Install(engine),
                true,
            ),
        }
    }
    fn engine_row(&self, core: &Core, theme: &ArtisanTheme, engine: EngineId) -> Element {
        let (icon, tint) = crate::ui::engine::engine_glyph(theme, engine);
        let selected = self.setup.selected.contains(&engine);
        let (copy, label, action, chosen) = match self.setup.page {
            Page::Engines => {
                let provider = match engine {
                    EngineId::Claude => "Anthropic",
                    EngineId::Codex => "OpenAI",
                    EngineId::OpenCode => "Multiple providers",
                    EngineId::Antigravity => "Google",
                };
                (
                    provider.to_owned(),
                    if selected { "Selected" } else { "Add" },
                    Action::Toggle(engine),
                    selected,
                )
            }
            Page::Defaults => {
                let current = self.setup.preferred == Some(engine);
                (
                    String::new(),
                    if current { "Default" } else { "Use" },
                    Action::Prefer(engine),
                    current,
                )
            }
            Page::Provision => Self::connection(core, engine),
            Page::Workspace | Page::Computer | Page::Account(_) | Page::Project | Page::Reveal => {
                unreachable!("engine rows belong to selection, defaults or provisioning")
            }
        };
        let name = Container::column()
            .style(Style::new().flex_shrink(1.0).min_width(Length::Px(0.0)))
            .child(TextRole::Title.text(theme, engine.display_name()).build())
            .children((!copy.is_empty()).then(|| note(theme, copy)))
            .build();
        let brand = Container::row()
            .style(Style::new().align(AlignItems::CENTER).flex_shrink(1.0))
            .spaced(Space::S12)
            .child(IconSize::Lg.glyph(icon, tint.to_reference_paint()))
            .child(name)
            .build();
        let busy = matches!(action, Action::Install(_))
            && (self.controller.engines.busy.contains(&engine)
                || core
                    .active_host()
                    .and_then(|host| host.engines.get(&engine))
                    .is_some_and(|s| {
                        matches!(
                            s.install,
                            InstallState::Downloading { .. } | InstallState::Verifying { .. }
                        )
                    }));
        line(
            brand,
            self.control(
                theme,
                label,
                action,
                if chosen {
                    Tone::Horizon
                } else {
                    Tone::Secondary
                },
                busy,
            ),
        )
    }

    fn setup_field(
        &self,
        theme: &ArtisanTheme,
        key: &'static str,
        state: Rc<std::cell::RefCell<super::Editor>>,
        mode: Mode,
        placeholder: &str,
    ) -> Element {
        let emit = self.emit();
        let input = EditorController::from_shared(state, move |_| {
            emit(crate::settings::view::ViewAction::AccountPresentationChanged);
        })
        .element_with_notice_keyed(key, mode, theme, placeholder, true, false);
        Surface::Field.build(
            theme,
            vec![Container::column().padded(Space::S8).child(input).build()],
        )
    }
    fn setup_computer(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        rows: &mut Vec<Element>,
    ) -> (&'static str, &'static str, Element) {
        let quiet = |label, action| self.control(theme, label, action, Tone::Quiet, false);

        let returning = core
            .account()
            .fleet()
            .is_some_and(|state| state.revision > 0)
            || !core.account().machines().is_empty();
        let returning = self.setup.preview_returning.unwrap_or(returning);
        let binding = if self.setup.preview_returning.is_some() {
            LocalForge::Unenrolled
        } else {
            core.account().local_forge()
        };
        let (caption, button) = match binding {
            LocalForge::Unenrolled | LocalForge::Revoked { .. } => {
                ("Computer name", "Add computer")
            }
            LocalForge::Claimed { .. } => (
                "Confirm that this computer belongs to your account.",
                "Confirm",
            ),
            LocalForge::OtherAccount => (
                "This computer belongs to another Artisan account.",
                "Switch account",
            ),
            LocalForge::Enrolled { .. } => ("Connecting to this computer…", "Reconnect"),
            LocalForge::Pending => (
                "Waiting for your pairing code to be claimed.",
                "Check pairing",
            ),
            LocalForge::Unknown => ("Checking this computer…", "Retry"),
        };
        rows.push(note(theme, caption));
        if matches!(binding, LocalForge::Unenrolled | LocalForge::Revoked { .. }) {
            rows.push(self.setup_field(
                theme,
                "setup-name",
                Rc::clone(&self.setup.name),
                Mode::SingleLine,
                core.device_name(),
            ));
        }
        if let Some(error) = core
            .account()
            .last_error()
            .filter(|_| self.setup.preview_returning.is_none())
        {
            rows.push(note(theme, error.headline()));
        }
        let busy = core.account().pairing() && self.setup.preview_returning.is_none();
        (
            if returning {
                "Welcome back"
            } else {
                "Set up Artisan Editor"
            },
            if returning {
                "Add this computer to your fleet to use your engines and preferences here."
            } else {
                "Give this computer a name so you can find it from any device."
            },
            line(
                quiet("Use workspace", Action::Open(false)),
                self.control(
                    theme,
                    if busy { "Connecting…" } else { button },
                    Action::Pair,
                    Tone::Horizon,
                    busy,
                ),
            ),
        )
    }
    fn setup_engines(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        rows: &mut Vec<Element>,
    ) -> (&'static str, &'static str, Element) {
        let quiet = |label, action| self.control(theme, label, action, Tone::Quiet, false);

        rows.extend(EngineId::ALL.map(|engine| self.engine_row(core, theme, engine)));
        (
            "Choose your engines",
            "These engines will be available on every computer in your fleet.",
            line(
                quiet("Skip for now", Action::Show(Page::Project)),
                self.control(
                    theme,
                    "Continue",
                    Action::Show(Page::Defaults),
                    Tone::Horizon,
                    self.setup.selected.is_empty(),
                ),
            ),
        )
    }
    fn setup_defaults(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        rows: &mut Vec<Element>,
    ) -> (&'static str, &'static str, Element) {
        let primary = |label, action| self.control(theme, label, action, Tone::Horizon, false);
        let quiet = |label, action| self.control(theme, label, action, Tone::Quiet, false);

        rows.extend(
            self.setup
                .selected
                .iter()
                .map(|&engine| self.engine_row(core, theme, engine)),
        );
        let full = self.setup.permissions == Permissions::Full;
        rows.push(line(
            note(
                theme,
                if full {
                    "Allow unrestricted access on every computer."
                } else {
                    "Use each engine’s built-in safeguards."
                },
            ),
            self.control(
                theme,
                if full { "Full access" } else { "Auto" },
                Action::Permissions(if full {
                    Permissions::Auto
                } else {
                    Permissions::Full
                }),
                Tone::Secondary,
                false,
            ),
        ));
        rows.push(self.setup_field(
            theme,
            "setup-instructions",
            Rc::clone(&self.setup.instructions),
            Mode::Prompt,
            "Global instructions (optional)",
        ));
        (
            "How do you work?",
            "Choose a default engine and permissions for new threads.",
            line(
                quiet("Back", Action::Show(Page::Engines)),
                primary("Set up fleet", Action::Publish),
            ),
        )
    }
    fn setup_provision(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        rows: &mut Vec<Element>,
    ) -> (&'static str, &'static str, Element) {
        let primary = |label, action| self.control(theme, label, action, Tone::Horizon, false);

        for &engine in &self.setup.selected {
            rows.push(self.engine_row(core, theme, engine));
            if let Some(problem) = self.controller.engines.errors.get(&engine) {
                rows.push(note(theme, problem.headline()));
            }
        }
        let ready = self.setup.selected.iter().all(|engine| {
            core.active_host()
                .and_then(|h| h.engines.get(engine))
                .is_some_and(|s| matches!(s.sign_in, SignInState::SignedIn { .. }))
        });
        (
            "Connect your engines",
            "Sign in where needed. You can finish any remaining setup in Settings.",
            line(
                note(
                    theme,
                    if ready {
                        "Your engines are ready."
                    } else {
                        "Setup continues in the background."
                    },
                ),
                primary("Continue", Action::Show(Page::Project)),
            ),
        )
    }
    fn setup_account(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        rows: &mut Vec<Element>,
        engine: EngineId,
    ) -> (&'static str, &'static str, Element) {
        let quiet = |label, action| self.control(theme, label, action, Tone::Quiet, false);

        if let Some(status) = core.active_host().and_then(|h| h.engines.get(&engine)) {
            rows.push(crate::settings::view::setup_account(
                &self.controller,
                status,
                theme,
                &self.emit(),
            ));
        }
        if let Some(error) = self.controller.engines.errors.get(&engine) {
            rows.push(note(theme, error.headline()));
        }
        (
            engine.display_name(),
            "Connect an account for this engine on this computer.",
            quiet("Back to engines", Action::Show(Page::Provision)),
        )
    }
    pub(crate) fn setup_screen(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        titlebar: Element,
        width: f32,
    ) -> Element {
        let step = self.setup.page;
        let primary = |label, action| self.control(theme, label, action, Tone::Horizon, false);
        let quiet = |label, action| self.control(theme, label, action, Tone::Quiet, false);
        let mut rows = Vec::new();
        let (title, subtitle, footer) = match step {
            Page::Computer => self.setup_computer(core, theme, &mut rows),
            Page::Engines => self.setup_engines(core, theme, &mut rows),
            Page::Defaults => self.setup_defaults(core, theme, &mut rows),
            Page::Provision => self.setup_provision(core, theme, &mut rows),
            Page::Account(engine) => self.setup_account(core, theme, &mut rows, engine),
            Page::Project | Page::Reveal => {
                rows.push(primary("Open a folder", Action::Open(true)));
                (
                    "Where shall we start?",
                    "Choose a project on this computer or start a thread without a folder.",
                    line(
                        quiet(
                            "Back",
                            Action::Show(if self.setup.selected.is_empty() {
                                Page::Engines
                            } else {
                                Page::Provision
                            }),
                        ),
                        quiet("Start without a folder", Action::Open(false)),
                    ),
                )
            }
            Page::Workspace => unreachable!("workspace has no setup page"),
        };
        if let Some(problem) = core
            .account()
            .fleet_error()
            .filter(|_| self.setup.preview_returning.is_none())
        {
            rows.push(line(
                note(theme, problem.headline()),
                quiet("Retry sync", Action::Refresh),
            ));
        }
        let header = card::header(
            AlignItems::CENTER,
            vec![card::wordmark(theme), super::sweep::mark(theme)],
        );
        let heading = Container::column()
            .spaced(Space::S6)
            .child(TextRole::Heading.text(theme, title).build())
            .child(note(theme, subtitle))
            .build();
        let body = Container::column()
            .spaced(Space::S20)
            .padded(Space::S20)
            .child(heading)
            .child(
                Container::column()
                    .spaced(Space::S12)
                    .children(rows)
                    .build(),
            )
            .child(footer)
            .build();
        let pane = Container::column()
            .width((width - 40.0).clamp(280.0, 490.0))
            .child(card::framed(theme, header, vec![body]))
            .build();
        let viewport = Scroll::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .style(Style::new().column())
            .child(
                Container::column()
                    .style(
                        Style::new()
                            .align(AlignItems::CENTER)
                            .justify(JustifyContent::CENTER)
                            .min_height(Length::Pct(100.0))
                            .flex_shrink(0.0),
                    )
                    .padded(Space::S16)
                    .child(pane)
                    .build(),
            )
            .build()
            .with_key("setup-scroll");
        Container::column()
            .style(
                crate::ui::kit::surface::frame(theme)
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .child(titlebar)
            .child(viewport)
            .build()
    }
}
