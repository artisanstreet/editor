use super::{Action, Core, Destination, Entry, LocalForge, Page, Rc, save::Progress};
use crate::frame::sign_in::card;
use crate::settings::ui;
use crate::ui::{
    carved::{
        Carve,
        glyph::{Icon, glyph},
    },
    kit::{ButtonTone, Space, Spaced, Surface, TextRole},
    theme::ArtisanTheme,
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element},
    style::{Length, Style},
};

mod engines;
mod pages;

fn heading(theme: &ArtisanTheme, title: &str, subtitle: &str, centered: bool) -> Element {
    ui::stack(Space::S6)
        .style(Style::new().align(if centered {
            AlignItems::CENTER
        } else {
            AlignItems::START
        }))
        .child(
            TextRole::Heading
                .text(theme, title.to_owned())
                .wrap(true)
                .build()
                .role(aqua_core::Role::Heading(1)),
        )
        .child(ui::text(theme, TextRole::Label, ui::Ink::Muted, subtitle))
        .build()
}

fn between(left: Element, right: Element) -> Element {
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

fn center(children: Vec<Element>) -> Element {
    ui::stack(Space::S24)
        .style(Style::new().align(AlignItems::CENTER))
        .children(children)
        .build()
}

impl Entry {
    fn choose(&self, action: Action) -> impl Fn() + 'static {
        let target = Rc::clone(&self.setup.action);
        move || {
            target.replace(Some(action.clone()));
        }
    }

    fn control(
        &self,
        theme: &ArtisanTheme,
        label: &str,
        action: Action,
        tone: ButtonTone,
    ) -> Element {
        ui::button(
            theme,
            format!("setup-{label}"),
            label,
            tone,
            false,
            self.choose(action),
        )
    }

    fn primary(&self, theme: &ArtisanTheme, label: &str, action: Action) -> Element {
        self.control(theme, label, action, ButtonTone::Primary)
    }

    fn back_button(&self, theme: &ArtisanTheme) -> Element {
        self.control(theme, "Back", Action::Back, ButtonTone::Quiet)
    }

    fn footer(&self, theme: &ArtisanTheme, label: &str) -> Element {
        between(
            self.back_button(theme),
            self.primary(theme, label, Action::Next),
        )
    }

    pub(in crate::shell::entry) fn sign_in_navigation(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        card: Element,
    ) -> Element {
        if cfg!(target_arch = "wasm32")
            || matches!(core.account().phase(), crate::core::AccountPhase::Restoring)
        {
            return card;
        }
        let label = if core.account().upgrading() {
            "Keep using Local"
        } else {
            "Back"
        };
        center(vec![
            card,
            self.control(theme, label, Action::Back, ButtonTone::Quiet),
        ])
    }

    fn welcome(&self, theme: &ArtisanTheme) -> Element {
        let greeting = if self.setup.returning {
            "Welcome back. We found Artisan activity on this computer."
        } else {
            "It looks like you’re new here. Let’s make Artisan yours."
        };
        center(vec![
            card::wordmark(theme),
            heading(theme, "Welcome to Artisan Editor", greeting, true),
            self.primary(theme, "Get started", Action::Next),
        ])
    }

    fn comparison(&self, theme: &ArtisanTheme, width: f32) -> Element {
        let stacked = width < 400.0;
        let edge = if stacked {
            width
        } else {
            (width - Space::S16.px()) / 2.0
        };
        let cards = if stacked {
            Container::column()
        } else {
            Container::row()
        };
        let cards = cards
            .spaced(Space::S16)
            .child(self.account_option(theme, edge, false))
            .child(self.account_option(theme, edge, true))
            .build();
        ui::stack(Space::S24)
            .child(heading(
                theme,
                "How do you want to use Artisan?",
                "Choose where your workspace lives.",
                true,
            ))
            .child(cards)
            .build()
    }

    fn account_option(&self, theme: &ArtisanTheme, width: f32, cloud: bool) -> Element {
        let carve = Carve::of(theme);
        let compact = width < 330.0;
        let (title, scope, surface, control) = if cloud {
            (
                "Artisan account",
                "Multiple computers",
                Surface::Dialog,
                self.primary(
                    theme,
                    if compact {
                        "Sign in or sign up"
                    } else {
                        "Sign in or create an account"
                    },
                    Action::Next,
                ),
            )
        } else {
            (
                "Local account",
                "This computer only",
                Surface::Card,
                self.control(
                    theme,
                    "Continue locally",
                    Action::Local,
                    ButtonTone::Neutral,
                ),
            )
        };
        let identity = ui::stack(Space::S6)
            .child(
                ui::inline(Space::S8.px())
                    .height(Space::S24.px())
                    .child(TextRole::Title.text(theme, title).build())
                    .children((cloud && !compact).then(|| ui::inset_tag(theme, "Recommended")))
                    .build(),
            )
            .child(ui::desc(theme, scope))
            .build();
        let rows = [
            ("Run engines locally", true),
            ("Skip Artisan sign-in", !cloud),
            ("Sign in from anywhere", cloud),
            (
                if compact {
                    "Sync settings"
                } else {
                    "Sync engines and settings"
                },
                cloud,
            ),
            (
                if compact {
                    "Automatic PC setup"
                } else {
                    "Set up new computers automatically"
                },
                cloud,
            ),
            (
                if compact {
                    "ADR relay"
                } else {
                    "Relay connections through ADR"
                },
                cloud,
            ),
        ];
        let list = ui::stack(if compact { Space::S12 } else { Space::S20 })
            .children(rows.map(|(label, available)| {
                let (icon, tint, ink, state) = if available {
                    (Icon::Check, carve.ink, ui::Ink::Plain, "Included")
                } else {
                    (Icon::Close, carve.ink_dim, ui::Ink::Muted, "Unavailable")
                };
                ui::inline(Space::S8.px())
                    .child(glyph(icon, 16.0, tint).aria_label(state))
                    .child(ui::text(theme, TextRole::Label, ink, label))
                    .build()
            }))
            .build();
        let content = ui::stack(if compact { Space::S20 } else { Space::S32 })
            .child(identity)
            .child(list)
            .child(control)
            .build();
        Container::column()
            .width(width)
            .child(surface.build(theme, vec![ui::block(content)]))
            .build()
    }

    fn computer(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let account = core.account();
        let busy = account.pairing();
        let (title, detail, action) = if account.is_local() {
            (
                "Preparing your Local workspace",
                "Connecting to the Forge on this computer.",
                Some("Reconnect"),
            )
        } else {
            match account.local_forge() {
                LocalForge::Unknown => (
                    "Setting up this computer",
                    "Checking this computer’s Forge.",
                    Some("Check again"),
                ),
                LocalForge::Unenrolled => (
                    "Setting up this computer",
                    "Adding this computer to your Artisan account.",
                    Some("Add computer"),
                ),
                LocalForge::Pending => (
                    "Pairing in progress",
                    "A pairing request is already open on this computer.",
                    Some("Check again"),
                ),
                LocalForge::Claimed { .. } => (
                    "Add this computer?",
                    "Confirm that this Forge belongs to your Artisan account.",
                    Some("Confirm"),
                ),
                LocalForge::Revoked { .. } => (
                    "Reconnect this computer?",
                    "This Forge was previously removed from your account.",
                    Some("Reconnect"),
                ),
                LocalForge::OtherAccount => (
                    "This computer is already connected",
                    "Sign in with the Artisan account that owns this Forge.",
                    Some("Switch account"),
                ),
                LocalForge::Enrolled { .. } => (
                    "Setting up this computer",
                    "Connecting to Forge and loading your preferences.",
                    Some("Reconnect"),
                ),
            }
        };
        let name = if self.setup.previewing() {
            "Studio"
        } else {
            core.device_name()
        };
        let mut rows = vec![ui::machine_row(
            Some(ui::tile(glyph(Icon::Laptop, 22.0, Carve::of(theme).ink))),
            ui::stack(Space::S4)
                .child(ui::label(theme, name))
                .child(ui::desc(theme, detail))
                .build(),
            action
                .filter(|_| !busy)
                .map(|label| self.primary(theme, label, Action::Pair)),
            true,
        )];
        if let Some(problem) = account.last_error() {
            rows.push(ui::block(
                ui::problem(theme, "setup-connect-error", problem).build(),
            ));
        }
        if let Some(problem) = self.setup.loading_problem.as_ref() {
            rows.push(ui::block(
                ui::problem(theme, "setup-read-error", problem).build(),
            ));
        }
        if let Some(problem) = account.fleet_error() {
            rows.push(ui::row(
                theme,
                problem.headline(),
                "Check your connection and try again.",
                Some(self.control(theme, "Retry sync", Action::Refresh, ButtonTone::Neutral)),
            ));
        }
        ui::stack(Space::S24)
            .child(heading(
                theme,
                title,
                account
                    .profile()
                    .map_or("Your data stays on this computer.", |profile| {
                        profile.email.as_str()
                    }),
                false,
            ))
            .child(ui::card(theme, rows))
            .child(if account.is_local() && account.setup_complete() {
                self.control(theme, "Use Artisan Cloud", Action::Back, ButtonTone::Quiet)
            } else {
                self.back_button(theme)
            })
            .build()
    }

    fn saving(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let error = match &self.setup.save {
            Progress::Failed(_, problem) | Progress::CompletionFailed(_, problem) => Some(problem),
            Progress::Syncing(_) => core.account().fleet_error(),
            Progress::Applying { .. } | Progress::Idle => None,
        };
        match error {
            None => center(vec![
                card::wordmark(theme),
                heading(
                    theme,
                    "Preparing your workspace",
                    "Saving your preferences…",
                    true,
                ),
            ]),
            Some(problem) => ui::stack(Space::S20)
                .child(ui::problem(theme, "setup-save-error", problem).build())
                .child(self.primary(theme, "Try again", Action::Retry))
                .build(),
        }
    }

    pub(crate) fn setup_screen(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
        titlebar: Element,
        width: f32,
    ) -> Element {
        let width = (width - 64.0).clamp(280.0, 788.0);
        let body = match self.setup.page {
            Page::Welcome => self.welcome(theme),
            Page::Choice => self.comparison(theme, width),
            Page::Computer => self.computer(core, theme),
            Page::Engines => self.engines(core, theme, false, width),
            Page::Restore => self.engines(core, theme, true, width),
            Page::Features => self.features(core, theme),
            Page::Speech => self.speech(core, theme),
            Page::ComputerUse => self.computer_use(theme),
            Page::Defaults => self.personalize(core, theme),
            Page::Project => self.projects(core, theme),
            Page::Saving => self.saving(core, theme),
            Page::SignIn | Page::Start | Page::Workspace => {
                unreachable!("invariant: setup screens are shown only within the wizard")
            }
        };
        let page = Container::column()
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER)
                    .min_height(Length::Pct(100.0))
                    .flex_shrink(0.0),
            )
            .padded(Space::S24)
            .child(Container::column().width(width).child(body).build())
            .build();
        let viewport =
            crate::settings::view::scroll_page(format!("setup-{:?}", self.setup.page), page);
        Container::column()
            .style(
                crate::ui::kit::surface::frame(theme)
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .child(titlebar)
            .children(matches!(self.setup.page, Page::Choice).then(|| {
                let (_, height) = crate::frame::view::wordmark_size();
                Container::new()
                    .height(height + crate::frame::view::WORDMARK_INK_RISE)
                    .build()
            }))
            .child(viewport)
            .children(matches!(self.setup.page, Page::Choice).then(|| {
                let (left, top) = crate::frame::view::wordmark_origin();
                let (width, height) = crate::frame::view::wordmark_size();
                let rows = crate::frame::wordmark::Wordmark::default().shown(core.clock().now());
                Container::new()
                    .width(width)
                    .height(height)
                    .style(Style::new().absolute_at(Some(left), Some(top), None, None))
                    .child(crate::frame::view::wordmark_ink(
                        theme,
                        &rows,
                        theme.colors.text,
                    ))
                    .build()
                    .with_key("setup-wordmark")
            }))
            .build()
    }
}
