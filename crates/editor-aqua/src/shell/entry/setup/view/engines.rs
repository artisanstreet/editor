use super::{
    Action, ArtisanTheme, ButtonTone, Core, Destination, Element, Entry, Icon, Space, heading, ui,
};
use crate::settings::view::{self, ViewAction};
use crate::ui::{
    carved::button::{Content, Tone},
    engine::engine_glyph,
    kit::IconSize,
};
use artisan_api::{EngineId, EngineStatus, InstallState, PlanReading, SignInState};

fn provider(engine: EngineId) -> &'static str {
    match engine {
        EngineId::Claude => "Anthropic",
        EngineId::Codex => "OpenAI",
        EngineId::OpenCode => "Multiple providers",
        EngineId::Antigravity => "Google",
    }
}

fn account(state: &SignInState) -> Option<String> {
    match state {
        SignInState::SignedIn { account, plan } => {
            let user = account.as_deref().unwrap_or("Signed in");
            Some(
                plan.as_ref()
                    .and_then(PlanReading::label)
                    .map_or_else(|| user.to_owned(), |plan| format!("{user} · {plan}")),
            )
        }
        SignInState::Unknown => Some("Checking accounts…".into()),
        SignInState::LoggingIn { .. } => Some("Signing in…".into()),
        SignInState::Failed { .. } | SignInState::SignedOut => None,
    }
}

fn description(engine: EngineId, status: Option<&EngineStatus>) -> Vec<String> {
    match status.map(|s| &s.install) {
        Some(InstallState::Installed { .. }) => {
            let mut accounts: Vec<_> = status
                .into_iter()
                .flat_map(|s| {
                    std::iter::once(&s.sign_in).chain(s.accounts.iter().map(|seat| &seat.sign_in))
                })
                .filter_map(account)
                .collect();
            if accounts.is_empty() {
                accounts.push("Installed · No accounts connected".to_owned());
            }
            accounts
        }
        Some(InstallState::Downloading {
            received, total, ..
        }) => vec![total.filter(|size| *size > 0).map_or_else(
            || format!("Downloading · {} MB", received / 1_000_000),
            |total| format!("Downloading · {}%", received.saturating_mul(100) / total),
        )],
        Some(InstallState::Verifying { .. }) => vec!["Verifying download…".into()],
        Some(InstallState::Failed { message }) => vec![message.clone()],
        Some(InstallState::Absent) | None => vec![provider(engine).into()],
    }
}

impl Entry {
    fn install_button(
        &self,
        theme: &ArtisanTheme,
        engine: EngineId,
        status: Option<&EngineStatus>,
    ) -> Element {
        let busy = self.controller.engines.busy.contains(&engine);
        let (content, disabled) = match status.map(|s| &s.install) {
            Some(InstallState::Downloading { .. } | InstallState::Verifying { .. }) => {
                (Content::Label("Installing…".into()), true)
            }
            Some(InstallState::Failed { .. }) => {
                (Content::IconLabel(Icon::Refresh, "Retry".into()), busy)
            }
            Some(InstallState::Installed { .. }) => {
                (Content::IconLabel(Icon::Check, "Installed".into()), true)
            }
            Some(InstallState::Absent) | None
                if self.controller.engines.errors.contains_key(&engine) =>
            {
                (Content::IconLabel(Icon::Refresh, "Retry".into()), busy)
            }
            Some(InstallState::Absent) | None
                if busy || self.setup.page == super::Page::Restore =>
            {
                (Content::Label("Installing…".into()), true)
            }
            Some(InstallState::Absent) | None => {
                (Content::IconLabel(Icon::Download, "Download".into()), false)
            }
        };
        ui::carved(
            theme,
            format!("setup-download-{engine}"),
            if disabled {
                Tone::Secondary
            } else {
                Tone::Horizon
            },
            content,
            disabled,
            self.choose(Action::Install(engine)),
        )
    }

    fn account_controls(&self, theme: &ArtisanTheme, status: &EngineStatus) -> Element {
        let engine = status.engine;
        let mut actions = ui::actions();
        let busy = self.controller.engines.busy.contains(&engine);
        let connected = matches!(status.sign_in, SignInState::SignedIn { .. });
        if self.setup.preferred != Some(engine) {
            actions = actions.child(ui::button(
                theme,
                format!("setup-prefer-{engine}"),
                "Make default",
                ButtonTone::Quiet,
                false,
                self.choose(Action::Prefer(engine)),
            ));
        }
        let signing = std::iter::once(&status.sign_in)
            .chain(status.accounts.iter().map(|account| &account.sign_in))
            .any(|state| matches!(state, SignInState::LoggingIn { .. }));
        if !signing && (!connected || engine.pools_accounts()) {
            if engine == EngineId::Codex && !connected {
                let emit = self.emit();
                actions = actions.child(ui::button(
                    theme,
                    "setup-key",
                    "API key",
                    ButtonTone::Neutral,
                    busy,
                    move || emit(ViewAction::OpenApiKey),
                ));
            }
            let emit = self.emit();
            actions = actions.child(ui::carved(
                theme,
                format!("setup-connect-{engine}"),
                if connected {
                    Tone::Secondary
                } else {
                    Tone::Horizon
                },
                Content::IconLabel(Icon::User, "Add account".into()),
                busy,
                move || emit(ViewAction::AddAccount(engine)),
            ));
        }
        actions.build()
    }

    fn engine_row(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        engine: EngineId,
        restore: bool,
        width: f32,
    ) -> Element {
        let status = core
            .active_host()
            .and_then(|host| host.engines.get(&engine));
        let installed = status.filter(|s| matches!(s.install, InstallState::Installed { .. }));
        let name = ui::inline(Space::S8.px())
            .child(ui::label(theme, engine.display_name()))
            .children(
                (self.setup.preferred == Some(engine) && !restore)
                    .then(|| ui::inset_tag(theme, "Default")),
            )
            .build();
        let (mark, tint) = engine_glyph(theme, engine);
        let identity = ui::stack(Space::S4)
            .child(name)
            .children(
                description(engine, status)
                    .into_iter()
                    .map(|text| ui::desc(theme, text)),
            )
            .build();
        let actions = match installed {
            Some(_) if !restore && !self.setup.selected.contains(&engine) => {
                self.control(theme, "Enable", Action::Enable(engine), ButtonTone::Neutral)
            }
            Some(status) if !restore => self.account_controls(theme, status),
            Some(_) | None => self.install_button(theme, engine, status),
        };
        let tile = Some(ui::tile(
            IconSize::Lg.glyph(mark, tint.to_reference_paint()),
        ));
        let row = if width < 624.0 && installed.is_some() && !restore {
            ui::block(
                ui::stack(Space::S12)
                    .child(ui::machine_row(tile, identity, None, false))
                    .child(actions)
                    .build(),
            )
        } else {
            ui::machine_row(tile, identity, Some(actions), true)
        };
        let mut block = ui::stack(Space::S4).child(row);
        if !restore && let Some(status) = installed {
            block = block.child(view::setup_account(
                &self.controller,
                status,
                theme,
                &self.emit(),
            ));
        }
        if let Some(problem) = self.controller.engines.errors.get(&engine) {
            block = block.child(ui::block(
                ui::problem(theme, format!("setup-engine-error-{engine}"), problem).build(),
            ));
        }
        block.build()
    }

    pub(super) fn engines(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        restore: bool,
        width: f32,
    ) -> Element {
        let mut rows = Vec::new();
        if restore {
            rows.push(ui::row(
                theme,
                "Workspace preferences",
                "Loaded from Artisan Cloud.",
                Some(ui::inset_tag(theme, "Synced")),
            ));
        }
        rows.extend(
            EngineId::ALL
                .into_iter()
                .filter(|engine| !restore || self.setup.selected.contains(engine))
                .map(|engine| self.engine_row(core, theme, engine, restore, width)),
        );
        let (title, detail, footer) = if restore {
            let name = core
                .account()
                .profile()
                .map(|p| p.display_name.trim())
                .filter(|name| !name.is_empty());
            (
                name.map_or_else(
                    || "Welcome back".to_owned(),
                    |name| format!("Welcome back, {name}"),
                ),
                "We’re setting up this computer from your Artisan account.",
                self.control(
                    theme,
                    "Finish in the background",
                    Action::Open(Destination::Workspace),
                    ButtonTone::Neutral,
                ),
            )
        } else {
            (
                "Choose your engines".to_owned(),
                "Download engines and connect your accounts. Installations can continue in the background.",
                self.footer(
                    theme,
                    if self.setup.selected.is_empty() {
                        "Skip for now"
                    } else {
                        "Continue"
                    },
                ),
            )
        };
        ui::stack(Space::S24)
            .child(heading(theme, &title, detail, false))
            .child(ui::card(theme, rows))
            .child(footer)
            .build()
    }
}
