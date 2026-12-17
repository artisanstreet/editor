use super::{
    Action, Core, Destination, Entry, LocalForge, Page, Rc, intro::Presence, save::Progress,
};
use crate::frame::sign_in::card;
use crate::settings::ui;
use crate::ui::{
    carved::{
        Carve,
        button::{Content, Tone},
        glyph::{Icon, glyph},
    },
    form::Form,
    kit::{ButtonTone, Row, Space, Spaced, Surface, TextRole, surface::Depth},
    theme::{ArtisanTheme, Contrast, Opacity},
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element},
    style::{Length, Style},
};

use std::sync::Arc;

mod engines;
mod pages;

const FULL_CARD_WIDTH: f32 = 310.0;

fn account_heading_offset(roomy: bool, height: f32) -> f32 {
    if roomy {
        Space::S24.px() + ((height - 760.0) / 5.0).clamp(0.0, 64.0)
    } else {
        0.0
    }
}

fn page_width(theme: &ArtisanTheme, window: f32, choice: bool) -> f32 {
    let margin = if theme.form == Form::Narrow {
        2.0 * Space::S16.px()
    } else {
        64.0
    };
    let widest = if choice { 656.0 } else { 788.0 };
    (window - margin).clamp(280.0, widest)
}

fn artwork(svg: &'static str, style: Style, opacity: f32) -> Element {
    let source: Arc<str> = svg.into();
    Canvas::new()
        .style(style)
        .on_paint(move |bounds| {
            vec![aqua_core::DisplayItem::SvgMask {
                bounds,
                source: Arc::clone(&source),
                tint: None,
                opacity,
            }]
        })
        .build()
        .aria_hidden()
        .exclude_from_hit_testing()
}

fn account_frame(
    theme: &ArtisanTheme,
    cloud: bool,
    compact: bool,
    identity: Element,
    body: Element,
) -> Element {
    let contrast = theme.colors.contrast == Contrast::High;
    let title = card::header(AlignItems::START, vec![identity]);
    let header = if compact || contrast || theme.form == Form::Short {
        title
    } else {
        let landscape = if cloud {
            Container::new().height(84.0).build()
        } else {
            artwork(
                include_str!("view/ridge.svg"),
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Px(84.0)),
                1.0,
            )
        };
        ui::stack(Space::S8).child(landscape).child(title).build()
    };
    if !cloud || contrast {
        return card::framed(theme, header, vec![body]);
    }
    let dye = artwork(
        include_str!("view/aurora.svg"),
        Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)),
        if theme.colors.mode.is_dark() && !compact {
            1.0
        } else {
            0.36
        },
    );
    let glass = Surface::Inset
        .build(theme, vec![body])
        .style(Depth::Recessed.style(theme, theme.colors.frame.at(Opacity::ScrollEdgeTint)));
    let stack = ui::stack(Space::S8).child(header).child(glass).build();
    Surface::Card
        .build(theme, vec![dye, stack])
        .style(Style::new().clip(true))
}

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

fn present(content: Element, presence: Presence) -> Element {
    Container::column()
        .style(
            Style::new()
                .opacity(presence.opacity)
                .transform(aqua_core::Transform2D::translate(0.0, presence.shift)),
        )
        .child(content)
        .build()
}

fn mark(core: &Core, theme: &ArtisanTheme) -> Element {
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
}

fn covers_mark(window_width: f32, width: f32) -> bool {
    let (left, _) = crate::frame::view::wordmark_origin();
    let (mark_width, _) = crate::frame::view::wordmark_size();
    (window_width - width) / 2.0 < left + mark_width + Space::S16.px()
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
        self.control(theme, "Back", Action::Back, ButtonTone::Neutral)
    }

    fn footer(&self, theme: &ArtisanTheme, label: &str) -> Element {
        between(
            self.back_button(theme),
            self.primary(theme, label, Action::Next),
        )
    }

    fn exit(&self, theme: &ArtisanTheme, label: &str, content: Content) -> Element {
        Container::column()
            .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
            .child(ui::carved(
                theme,
                format!("setup-{label}"),
                Tone::Quiet,
                content,
                false,
                self.choose(Action::Back),
            ))
            .child(Container::new().height(Space::S24.px()).build())
            .build()
    }

    fn exit_back(&self, theme: &ArtisanTheme, label: &str) -> Element {
        self.exit(
            theme,
            label,
            Content::IconLabel(Icon::ArrowLeft, label.to_owned()),
        )
    }

    fn exit_onward(&self, theme: &ArtisanTheme, label: &str) -> Element {
        self.exit(
            theme,
            label,
            Content::LabelIcon(label.to_owned(), Icon::ArrowRight),
        )
    }

    pub(in crate::shell::entry) fn sign_in_exit(
        &self,
        core: &Core,
        theme: &ArtisanTheme,
    ) -> Option<Element> {
        if cfg!(any(target_arch = "wasm32", target_os = "ios"))
            || matches!(core.account().phase(), crate::core::AccountPhase::Restoring)
        {
            return None;
        }
        Some(if core.account().upgrading() {
            self.exit_back(theme, "Keep using Local")
        } else {
            self.exit_back(theme, "Back")
        })
    }

    fn computer_exit(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let account = core.account();
        if account.is_local() && account.setup_complete() {
            self.exit_onward(theme, "Use Artisan Cloud")
        } else {
            self.exit_back(theme, "Back")
        }
    }

    fn welcome(&self, theme: &ArtisanTheme, window_width: f32) -> Element {
        let mut title_theme = *theme;
        title_theme.typography.scale *= (window_width / 400.0).clamp(1.2, 3.0);
        let title = TextRole::Heading
            .text(&title_theme, "Welcome to Artisan Editor")
            .wrap(true)
            .build()
            .role(aqua_core::Role::Heading(1));
        present(
            Container::column()
                .style(Style::new().align(AlignItems::CENTER))
                .child(title)
                .build(),
            self.setup.scene.greeting,
        )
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
        cards
            .spaced(Space::S16)
            .child(self.account_option(theme, edge, false))
            .child(self.account_option(theme, edge, true))
            .build()
    }

    fn account_option(&self, theme: &ArtisanTheme, width: f32, cloud: bool) -> Element {
        let carve = Carve::of(theme);
        let compact = width < FULL_CARD_WIDTH;
        let (title, id, label, action) = if cloud {
            ("Artisan account", "setup-artisan", "Sign In", Action::Next)
        } else {
            ("Local account", "setup-local", "Continue", Action::Local)
        };
        let identity = TextRole::Heading
            .text(theme, title)
            .build()
            .role(aqua_core::Role::Heading(2));
        let control = ui::button(
            theme,
            id,
            label,
            ButtonTone::Neutral,
            false,
            self.choose(action),
        )
        .aria_label(format!("{label} with {title}"));
        let rows = [
            (Icon::Terminal, "Run engines locally", true),
            if cloud {
                (Icon::World, "Sign in from anywhere", true)
            } else {
                (
                    Icon::Laptop,
                    if compact {
                        "One computer"
                    } else {
                        "Use one Forge on this computer"
                    },
                    true,
                )
            },
            if cloud {
                (
                    Icon::Refresh,
                    if compact {
                        "Sync settings"
                    } else {
                        "Sync engines and settings"
                    },
                    true,
                )
            } else {
                (
                    Icon::Gear,
                    if compact {
                        "Local settings"
                    } else {
                        "Keep settings on this computer"
                    },
                    true,
                )
            },
            (
                Icon::Laptop,
                if compact {
                    "Automatic PC setup"
                } else {
                    "Set up new computers automatically"
                },
                cloud,
            ),
            (Icon::Plug, "Use your computer anywhere, anytime", cloud),
        ];
        let list = Container::column()
            .children(rows.map(|(icon, label, available)| {
                let row = ui::inline(Row::Key.gap().px())
                    .style(Style::new().min_height(Length::Px(Row::Key.height(theme))))
                    .child(glyph(icon, 16.0, carve.ink_dim).aria_hidden())
                    .child(ui::text(theme, TextRole::Label, ui::Ink::Plain, label))
                    .build();
                if available {
                    row
                } else {
                    row.style(Style::new().opacity(0.0))
                        .aria_hidden()
                        .exclude_from_hit_testing()
                }
            }))
            .build();
        let body = card::body(vec![list, control])
            .spaced(if compact { Space::S20 } else { Space::S32 })
            .build();
        Container::column()
            .width(width)
            .child(account_frame(theme, cloud, compact, identity, body))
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
            .build()
    }

    fn saving(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let error = match &self.setup.save {
            Progress::Failed(_, problem) | Progress::CompletionFailed(_, problem) => Some(problem),
            Progress::Syncing(_) => core.account().fleet_error(),
            Progress::Applying { .. } | Progress::Idle => None,
        };
        match error {
            None => heading(
                theme,
                "Preparing your workspace",
                "Saving your preferences…",
                true,
            ),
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
        window_width: f32,
        height: f32,
    ) -> Element {
        let choice = matches!(self.setup.page, Page::Choice);
        let width = page_width(theme, window_width, choice);
        let roomy =
            theme.form == Form::Desktop && (width - Space::S16.px()) / 2.0 >= FULL_CARD_WIDTH;
        let header_offset = account_heading_offset(roomy, height);
        let body = match self.setup.page {
            Page::Welcome => self.welcome(theme, window_width),
            Page::Choice => present(self.comparison(theme, width), self.setup.scene.choice),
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
            .padded(if choice { Space::S6 } else { Space::S24 })
            .child(Container::column().width(width).child(body).build())
            .children((choice && width >= 400.0).then(|| {
                let (_, top) = crate::frame::view::wordmark_origin();
                let (_, height) = crate::frame::view::wordmark_size();
                Container::new()
                    .height(top + height + header_offset)
                    .build()
            }))
            .build();
        let banded = !matches!(self.setup.page, Page::Welcome | Page::Choice | Page::Saving)
            && covers_mark(window_width, width);
        let viewport =
            crate::settings::view::scroll_page(format!("setup-{:?}", self.setup.page), page);
        Container::column()
            .style(
                crate::ui::kit::surface::frame(theme)
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .child(titlebar)
            .children(choice.then(|| {
                let (_, height) = crate::frame::view::wordmark_size();
                let band = height + crate::frame::view::WORDMARK_INK_RISE;
                let mut title_theme = *theme;
                if roomy {
                    title_theme.typography.scale *= 1.4;
                }
                let title = TextRole::Heading
                    .text(&title_theme, "How do you want to use Artisan Editor?")
                    .wrap(true)
                    .build()
                    .role(aqua_core::Role::Heading(1));
                let header = Container::column().style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER)
                        .flex_shrink(0.0),
                );
                let header = if width < 400.0 {
                    header
                        .padded(Space::S12)
                        .child(Container::new().height(band).build())
                        .child(title)
                        .build()
                } else {
                    header
                        .height(band + header_offset)
                        .child(Container::new().height(header_offset).build())
                        .child(title)
                        .build()
                };
                present(header, self.setup.scene.choice).style(Style::new().flex_shrink(0.0))
            }))
            .children(banded.then(|| {
                let (_, height) = crate::frame::view::wordmark_size();
                Container::new()
                    .height(height + crate::frame::view::WORDMARK_INK_RISE)
                    .style(Style::new().flex_shrink(0.0))
                    .build()
            }))
            .child(viewport)
            .children(
                matches!(self.setup.page, Page::Computer).then(|| self.computer_exit(core, theme)),
            )
            .child(mark(core, theme))
            .build()
    }
}
