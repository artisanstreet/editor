use super::{Action, Core, Entry, Page, Rc, intro::Presence, save::Progress};
use crate::frame::sign_in::card;
use crate::settings::ui;
use crate::ui::{
    carved::{
        Carve,
        button::{CarvedButton, Content, Tone},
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

mod connecting;
mod engines;
mod pages;

const FULL_CARD_WIDTH: f32 = 310.0;
const PROCEED_WIDTH: f32 = 280.0;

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

fn centered(content: Element) -> Element {
    Container::column()
        .style(Style::new().align(AlignItems::CENTER))
        .child(content)
        .build()
}

impl Page {
    const fn title(self) -> Option<&'static str> {
        match self {
            Self::Choice => Some("How do you want to use Artisan Editor?"),
            Self::Engines => Some("Choose your engines"),
            Self::Features => Some("Make Artisan Editor yours"),
            Self::Speech => Some("Let’s hear your voice"),
            Self::Defaults => Some("How should Artisan Editor feel?"),
            Self::Start | Self::Welcome | Self::SignIn | Self::Connecting | Self::Workspace => None,
        }
    }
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

fn title_band(theme: &ArtisanTheme, title: &str, width: f32, roomy: bool, offset: f32) -> Element {
    let (_, height) = crate::frame::view::wordmark_size();
    let band = height + crate::frame::view::WORDMARK_INK_RISE;
    let mut title_theme = *theme;
    if roomy {
        title_theme.typography.scale *= 1.4;
    }
    let title = TextRole::Heading
        .text(&title_theme, title.to_owned())
        .wrap(true)
        .build()
        .role(aqua_core::Role::Heading(1));
    let header = Container::column().style(
        Style::new()
            .align(AlignItems::CENTER)
            .justify(JustifyContent::CENTER)
            .flex_shrink(0.0),
    );
    if width < 400.0 {
        header
            .padded(Space::S12)
            .child(Container::new().height(band).build())
            .child(title)
            .build()
    } else {
        header
            .height(band + offset)
            .child(Container::new().height(offset).build())
            .child(title)
            .build()
    }
}

impl Entry {
    fn choose(&self, action: Action) -> impl Fn() + 'static {
        let target = Rc::clone(&self.setup.action);
        move || {
            target.replace(Some(action.clone()));
        }
    }

    fn primary(&self, theme: &ArtisanTheme, label: &str, action: Action) -> Element {
        self.proceed(theme, label, action, false)
    }

    fn proceed(
        &self,
        theme: &ArtisanTheme,
        label: &str,
        action: Action,
        disabled: bool,
    ) -> Element {
        let choose = self.choose(action);
        CarvedButton::label(format!("setup-{label}"), *theme, Tone::Horizon, label)
            .width(PROCEED_WIDTH)
            .disabled(disabled)
            .on_activate(move |_| choose())
            .build()
    }

    fn step(content: Element, proceed: Element) -> Element {
        ui::stack(Space::S32)
            .child(content)
            .child(centered(proceed))
            .build()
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
        Some(self.exit_back(theme, "Back"))
    }

    fn page_exit(&self, core: &Core, theme: &ArtisanTheme) -> Option<Element> {
        match self.setup.page {
            Page::Connecting if core.account().is_local() && core.account().setup_complete() => {
                Some(self.exit_onward(theme, "Sign in instead"))
            }
            Page::Connecting | Page::Engines | Page::Features | Page::Speech | Page::Defaults => {
                Some(self.exit_back(theme, "Back"))
            }
            Page::Start | Page::Welcome | Page::Choice | Page::SignIn | Page::Workspace => None,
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
            Page::Connecting => self.connecting(core, theme),
            Page::Engines => self.engines(core, theme, width),
            Page::Features => self.features(core, theme),
            Page::Speech => self.speech(core, theme),
            Page::Defaults => self.personalize(core, theme),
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
        let viewport =
            crate::settings::view::scroll_page(format!("setup-{:?}", self.setup.page), page);
        Container::column()
            .style(
                crate::ui::kit::surface::frame(theme)
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .child(titlebar)
            .children(self.setup.page.title().map(|title| {
                let header = title_band(theme, title, width, roomy, header_offset);
                if choice {
                    present(header, self.setup.scene.choice).style(Style::new().flex_shrink(0.0))
                } else {
                    header
                }
            }))
            .child(viewport)
            .children(self.page_exit(core, theme))
            .child(mark(core, theme))
            .build()
    }
}
