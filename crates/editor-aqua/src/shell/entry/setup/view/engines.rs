use super::{
    Action, AlignItems, ArtisanTheme, Body, ButtonTone, Container, Core, Element, Entry, Form,
    Icon, JustifyContent, Space, Spaced, Style, Surface, TextRole, centered, ui,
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

fn signing_in(status: &EngineStatus) -> bool {
    std::iter::once(&status.sign_in)
        .chain(status.accounts.iter().map(|account| &account.sign_in))
        .any(|state| matches!(state, SignInState::LoggingIn { .. }))
}

fn caption(status: &EngineStatus) -> Option<String> {
    match &status.install {
        InstallState::Installed { .. } => {
            let mut accounts = std::iter::once(&status.sign_in)
                .chain(status.accounts.iter().map(|seat| &seat.sign_in))
                .filter_map(account);
            let first = accounts.next()?;
            Some(match accounts.count() {
                0 => first,
                more => format!("{first} +{more}"),
            })
        }
        InstallState::Failed { .. } => Some("Download failed".into()),
        InstallState::Absent
        | InstallState::Downloading { .. }
        | InstallState::Verifying { .. } => None,
    }
}

fn progress(received: u64, total: Option<u64>) -> String {
    total.filter(|size| *size > 0).map_or_else(
        || format!("{} MB", received / 1_000_000),
        |total| format!("{}%", received.saturating_mul(100) / total),
    )
}

const FOUR_ACROSS: f32 = 600.0;
const GAP: Space = Space::S12;
const PAD: Space = Space::S6;

struct Download {
    tone: Tone,
    content: Content,
    ready: bool,
}

fn grid(width: f32) -> (u8, f32) {
    let across: u8 = if width >= FOUR_ACROSS { 4 } else { 2 };
    let count = f32::from(across);
    let edge = (GAP.px().mul_add(1.0 - count, width) / count).floor();
    (across, edge)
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
        let waiting = |label: String| Download {
            tone: Tone::Secondary,
            content: Content::Label(label),
            ready: false,
        };
        match status.map(|s| &s.install) {
            Some(InstallState::Downloading {
                received, total, ..
            }) => waiting(progress(*received, *total)),
            Some(InstallState::Verifying { .. }) => waiting("Verifying…".into()),
            Some(InstallState::Failed { .. }) => retry(),
            Some(InstallState::Installed { .. }) => {
                unreachable!("invariant: installed engine {engine} uses enable or connect")
            }
            Some(InstallState::Absent) | None if failed => retry(),
            Some(InstallState::Absent) | None if busy => waiting("Installing…".into()),
            Some(InstallState::Absent) | None => Download {
                tone: Tone::Horizon,
                content: Content::IconLabel(Icon::Download, "Download".into()),
                ready: true,
            },
        }
    }

    fn connect(&self, theme: &ArtisanTheme, status: &EngineStatus, width: f32) -> Option<Element> {
        let engine = status.engine;
        let connected = matches!(status.sign_in, SignInState::SignedIn { .. });
        if signing_in(status) || (connected && !engine.pools_accounts()) {
            return None;
        }
        let emit = self.emit();
        Some(
            CarvedButton::new(
                format!("setup-connect-{engine}"),
                *theme,
                if connected {
                    Tone::Secondary
                } else {
                    Tone::Horizon
                },
                if width < 112.0 {
                    Content::Label("Add account".into())
                } else {
                    Content::IconLabel(Icon::User, "Add account".into())
                },
            )
            .width(width)
            .disabled(self.controller.engines.busy.contains(&engine))
            .on_activate(move |_| emit(ViewAction::AddAccount(engine)))
            .build(),
        )
    }

    fn engine_control(
        &self,
        theme: &ArtisanTheme,
        engine: EngineId,
        status: Option<&EngineStatus>,
        width: f32,
    ) -> Option<Element> {
        let wide = |id: String, shown: Download, action: Action| {
            let choose = self.choose(action);
            CarvedButton::new(id, *theme, shown.tone, shown.content)
                .width(width)
                .disabled(!shown.ready)
                .on_activate(move |_| choose())
                .build()
        };
        match status.filter(|s| matches!(s.install, InstallState::Installed { .. })) {
            Some(_) if !self.setup.selected.contains(&engine) => Some(wide(
                format!("setup-enable-{engine}"),
                Download {
                    tone: Tone::Secondary,
                    content: Content::Label("Enable".into()),
                    ready: true,
                },
                Action::Enable(engine),
            )),
            Some(status) => self.connect(theme, status, width),
            None => Some(wide(
                format!("setup-download-{engine}"),
                self.download(engine, status),
                Action::Install(engine),
            )),
        }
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
        let square = 2.0f32.mul_add(-Surface::Card.padding_px(), edge);
        let body = 2.0f32.mul_add(-Surface::Inset.padding_px(), square);
        let inner = 2.0f32.mul_add(-PAD.px(), body);
        let short = theme.form == Form::Short;
        let caption = status.and_then(caption);
        let compact = short || (caption.is_some() && body < 144.0);
        let (mark, tint) = engine_glyph(theme, engine);
        let caption = caption.map(|text| {
            let position = if compact {
                Style::new()
            } else {
                Style::new().absolute_at(Some(0.0), None, Some(0.0), Some(0.0))
            };
            Container::row()
                .width(inner)
                .style(position.justify(JustifyContent::CENTER))
                .child(
                    TextRole::Caption
                        .text(theme, text)
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .wrap(false)
                        .overflow(OverflowMode::EndEllipsis)
                        .build(),
                )
                .build()
        });
        let size = if compact { IconSize::Lg } else { IconSize::Xl };
        let logo = Container::column()
            .width(inner)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER)
                    .flex_grow(1.0),
            )
            .child(size.glyph(mark, tint.to_reference_paint()))
            .children(caption)
            .build();
        let panel = ui::stack(Space::S4)
            .padded(PAD)
            .height(if short { 84.0 } else { body })
            .child(logo)
            .children(self.engine_control(theme, engine, status, inner))
            .build();
        let header = Container::row()
            .padded(if short {
                Space::S4
            } else if edge < 150.0 {
                Space::S6
            } else {
                Space::S12
            })
            .child(
                TextRole::Heading
                    .text(theme, engine.display_name())
                    .wrap(false)
                    .build()
                    .role(aqua_core::Role::Heading(2)),
            )
            .build();
        Container::column()
            .width(edge)
            .style(Style::new().flex_shrink(0.0))
            .child(crate::ui::kit::surface::framed(theme, header, vec![panel]))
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
        let key = status
            .filter(|status| {
                engine == EngineId::Codex
                    && matches!(status.install, InstallState::Installed { .. })
                    && !matches!(status.sign_in, SignInState::SignedIn { .. })
                    && !signing_in(status)
                    && self.controller.engines.api_key().is_none()
            })
            .map(|_| {
                let emit = self.emit();
                centered(ui::button(
                    theme,
                    "setup-key",
                    format!("Use an API key for {}", engine.display_name()),
                    ButtonTone::Quiet,
                    self.controller.engines.busy.contains(&engine),
                    move || emit(ViewAction::OpenApiKey),
                ))
            });
        form.into_iter().chain(key).chain(problem).collect()
    }

    pub(super) fn accounts(&self, core: &Core, theme: &ArtisanTheme, width: f32) -> Body {
        let (_, edge) = grid(width);
        let cards = Container::row()
            .spaced(GAP)
            .style(
                Style::new()
                    .align(AlignItems::STRETCH)
                    .justify(JustifyContent::CENTER),
            )
            .children(
                self.setup
                    .signing_in_here()
                    .map(|engine| self.engine_card(core, theme, engine, edge)),
            )
            .build();
        let reason = centered(
            TextRole::Label
                .text(theme, "You only do this once on each computer.")
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .build(),
        );
        let details = self
            .setup
            .signing_in_here()
            .flat_map(|engine| self.engine_details(core, theme, engine));
        Body::Step {
            content: ui::stack(GAP)
                .child(cards)
                .child(reason)
                .children(details)
                .build(),
            proceed: centered(ui::button(
                theme,
                "setup-skip-accounts",
                "Skip for now",
                ButtonTone::Quiet,
                false,
                self.choose(Action::Next),
            )),
        }
    }

    pub(super) fn engines(&self, core: &Core, theme: &ArtisanTheme, width: f32) -> Body {
        let (across, edge) = grid(width);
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
        Body::Step {
            content: ui::stack(GAP).children(rows).children(details).build(),
            proceed: self.primary(
                theme,
                if self.setup.selected.is_empty() {
                    "Skip for now"
                } else {
                    "Continue"
                },
                Action::Next,
            ),
        }
    }
}
