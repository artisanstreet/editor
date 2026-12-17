use super::{
    Action, AlignItems, ArtisanTheme, ButtonTone, Container, Core, Element, Entry, Icon,
    JustifyContent, Length, Space, Spaced, Style, TextRole, ui,
};
use crate::core::Problem;
use crate::settings::view::{self, ViewAction};
use crate::ui::{
    carved::button::{CarvedButton, Content, Tone},
    engine::engine_glyph,
    kit::IconSize,
};
use aqua_text::overflow::OverflowMode;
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
                accounts.push("No account yet".to_owned());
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
        Some(InstallState::Failed { .. }) => vec!["Download failed".into()],
        Some(InstallState::Absent) | None => vec![provider(engine).into()],
    }
}

const FOUR_ACROSS: f32 = 600.0;
const GAP: Space = Space::S12;
const PAD: Space = Space::S16;

struct Download {
    tone: Tone,
    content: Content,
    ready: bool,
}

impl Entry {
    fn download(&self, engine: EngineId, status: Option<&EngineStatus>) -> Download {
        let busy = self.controller.engines.busy.contains(&engine);
        let failed = self.controller.engines.errors.contains_key(&engine);
        let retry = || Download {
            tone: Tone::Horizon,
            content: Content::IconLabel(Icon::Refresh, "Retry".into()),
            ready: !busy,
        };
        let waiting = || Download {
            tone: Tone::Secondary,
            content: Content::Label("Installing…".into()),
            ready: false,
        };
        match status.map(|s| &s.install) {
            Some(InstallState::Downloading { .. } | InstallState::Verifying { .. }) => waiting(),
            Some(InstallState::Failed { .. }) => retry(),
            Some(InstallState::Installed { .. }) => Download {
                tone: Tone::Secondary,
                content: Content::IconLabel(Icon::Check, "Installed".into()),
                ready: false,
            },
            Some(InstallState::Absent) | None if failed => retry(),
            Some(InstallState::Absent) | None if busy => waiting(),
            Some(InstallState::Absent) | None => Download {
                tone: Tone::Horizon,
                content: Content::IconLabel(Icon::Download, "Download".into()),
                ready: true,
            },
        }
    }

    fn account_controls(
        &self,
        theme: &ArtisanTheme,
        status: &EngineStatus,
        width: f32,
    ) -> Vec<Element> {
        let engine = status.engine;
        let busy = self.controller.engines.busy.contains(&engine);
        let connected = matches!(status.sign_in, SignInState::SignedIn { .. });
        let signing = std::iter::once(&status.sign_in)
            .chain(status.accounts.iter().map(|account| &account.sign_in))
            .any(|state| matches!(state, SignInState::LoggingIn { .. }));
        let mut extras = Vec::new();
        if self.setup.preferred != Some(engine) {
            extras.push(ui::button(
                theme,
                format!("setup-prefer-{engine}"),
                "Make default",
                ButtonTone::Quiet,
                false,
                self.choose(Action::Prefer(engine)),
            ));
        }
        if signing || (connected && !engine.pools_accounts()) {
            return extras;
        }
        if engine == EngineId::Codex && !connected {
            let emit = self.emit();
            extras.push(ui::button(
                theme,
                "setup-key",
                "API key",
                ButtonTone::Quiet,
                busy,
                move || emit(ViewAction::OpenApiKey),
            ));
        }
        let emit = self.emit();
        let connect = CarvedButton::new(
            format!("setup-connect-{engine}"),
            *theme,
            if connected {
                Tone::Secondary
            } else {
                Tone::Horizon
            },
            Content::IconLabel(Icon::User, "Add account".into()),
        )
        .width(width)
        .disabled(busy)
        .on_activate(move |_| emit(ViewAction::AddAccount(engine)))
        .build();
        extras.push(connect);
        extras
    }

    fn engine_card(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        engine: EngineId,
        edge: f32,
    ) -> Element {
        let status = core
            .active_host()
            .and_then(|host| host.engines.get(&engine));
        let installed = status.filter(|s| matches!(s.install, InstallState::Installed { .. }));
        let inner = 2.0f32.mul_add(-PAD.px(), edge);
        let wide = |id: String, tone, content, ready: bool, action: Action| {
            let choose = self.choose(action);
            CarvedButton::new(id, *theme, tone, content)
                .width(inner)
                .disabled(!ready)
                .on_activate(move |_| choose())
                .build()
        };
        let controls = match installed {
            Some(_) if !self.setup.selected.contains(&engine) => vec![wide(
                format!("setup-enable-{engine}"),
                Tone::Secondary,
                Content::Label("Enable".into()),
                true,
                Action::Enable(engine),
            )],
            Some(status) => self.account_controls(theme, status, inner),
            None => {
                let download = self.download(engine, status);
                vec![wide(
                    format!("setup-download-{engine}"),
                    download.tone,
                    download.content,
                    download.ready,
                    Action::Install(engine),
                )]
            }
        };
        let (mark, tint) = engine_glyph(theme, engine);
        let name = ui::inline(Space::S8.px())
            .style(Style::new().min_height(Length::Px(Space::S24.px())))
            .child(ui::label(theme, engine.display_name()))
            .children(
                (self.setup.preferred == Some(engine)).then(|| ui::inset_tag(theme, "Default")),
            )
            .build();
        let identity = ui::stack(Space::S12)
            .style(Style::new().align(AlignItems::CENTER))
            .child(IconSize::Xl.glyph(mark, tint.to_reference_paint()))
            .child(
                ui::stack(Space::S4)
                    .style(Style::new().align(AlignItems::CENTER))
                    .child(name)
                    .children(description(engine, status).into_iter().map(|text| {
                        Container::row()
                            .style(Style::new().max_width(Length::Px(inner)))
                            .child(
                                TextRole::Caption
                                    .text(theme, text)
                                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                                    .overflow(OverflowMode::EndEllipsis)
                                    .build(),
                            )
                            .build()
                    }))
                    .build(),
            )
            .build();
        let body = ui::stack(Space::S16)
            .padded(PAD)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::SPACE_BETWEEN)
                    .min_height(Length::Px(edge))
                    .flex_grow(1.0),
            )
            .child(
                Container::column()
                    .width(inner)
                    .style(Style::new().align(AlignItems::CENTER))
                    .child(Container::new().height(Space::S12.px()).build())
                    .child(identity)
                    .build(),
            )
            .child(
                ui::stack(Space::S4)
                    .style(Style::new().align(AlignItems::CENTER))
                    .children(controls)
                    .build(),
            )
            .build();
        Container::column()
            .width(edge)
            .style(Style::new().flex_shrink(0.0))
            .child(ui::card(theme, vec![body]).style(Style::new().flex_grow(1.0)))
            .build()
            .with_key(format!("setup-engine-{engine}"))
    }

    fn engine_details(&self, core: &Core, theme: &ArtisanTheme, engine: EngineId) -> Vec<Element> {
        let status = core
            .active_host()
            .and_then(|host| host.engines.get(&engine));
        let form = status
            .filter(|status| matches!(status.install, InstallState::Installed { .. }))
            .and_then(|status| view::setup_account(&self.controller, status, theme, &self.emit()));
        let refused = status.and_then(|status| match &status.install {
            InstallState::Failed { message } => Some(Problem::new(message.clone())),
            InstallState::Absent
            | InstallState::Downloading { .. }
            | InstallState::Verifying { .. }
            | InstallState::Installed { .. } => None,
        });
        let problem = self
            .controller
            .engines
            .errors
            .get(&engine)
            .or(refused.as_ref())
            .map(|problem| {
                ui::problem(theme, format!("setup-engine-error-{engine}"), problem).build()
            });
        form.into_iter().chain(problem).collect()
    }

    pub(super) fn engines(&self, core: &Core, theme: &ArtisanTheme, width: f32) -> Element {
        let across: u8 = if width >= FOUR_ACROSS { 4 } else { 2 };
        let count = f32::from(across);
        let edge = (GAP.px().mul_add(1.0 - count, width) / count).floor();
        let rows = EngineId::ALL.chunks(usize::from(across)).map(|engines| {
            Container::row()
                .spaced(GAP)
                .style(Style::new().align(AlignItems::STRETCH))
                .children(
                    engines
                        .iter()
                        .map(|&engine| self.engine_card(core, theme, engine, edge)),
                )
                .build()
        });
        let details = EngineId::ALL
            .into_iter()
            .flat_map(|engine| self.engine_details(core, theme, engine));
        Self::step(
            ui::stack(GAP).children(rows).children(details).build(),
            self.primary(
                theme,
                if self.setup.selected.is_empty() {
                    "Skip for now"
                } else {
                    "Continue"
                },
                Action::Next,
            ),
        )
    }
}
