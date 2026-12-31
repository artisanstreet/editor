use super::{Action, Core, Entry, Page, Rc, Setup, intro::Presence, save::Progress};
use crate::frame::sign_in::card;
use crate::settings::ui;
use crate::ui::{
    carved::{
        Carve,
        button::{CarvedButton, Content, Tone},
        glyph::{Icon, glyph},
    },
    form::Form,
    kit::{
        ButtonTone, Row, Space, Spaced, Surface, TextRole,
        surface::{self, Depth},
    },
    theme::{ArtisanTheme, Contrast, ThemeMode},
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::EngineId;

mod connecting;
mod engines;
mod pages;
mod polar_sky;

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

fn account_frame(
    theme: &ArtisanTheme,
    panel_theme: &ArtisanTheme,
    starlit: bool,
    compact: bool,
    identity: Element,
    body: Element,
) -> Element {
    let height = theme.typography.scale
        * if compact || theme.form == Form::Short {
            90.0
        } else {
            152.0
        };
    let header = Container::column()
        .height(height)
        .style(Style::new().justify(JustifyContent::END).flex_shrink(0.0))
        .child(card::header(AlignItems::START, vec![identity]))
        .build();
    if !starlit {
        return surface::framed(theme, header, vec![body]);
    }
    let panel = Surface::Inset
        .build(panel_theme, vec![body])
        .style(Depth::Recessed.style(panel_theme, panel_theme.colors.white));
    let stack = ui::stack(Space::S8).child(header).child(panel).build();
    Surface::Card
        .build(
            theme,
            vec![polar_sky::backdrop(height + Space::S16.px()), stack],
        )
        .style(Style::new().clip(true))
}

enum Body {
    Whole(Element),
    Step { content: Element, proceed: Element },
}

fn step_page(
    key: String,
    width: f32,
    form: Form,
    content: Element,
    proceed: Element,
    bands: [Element; 2],
) -> Element {
    let (outer, inner) = if form == Form::Short {
        (Space::S8, Space::S8)
    } else {
        (Space::S24, Space::S16)
    };
    let page = Container::column()
        .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
        .child(Container::new().height(outer.px()).build())
        .child(Container::column().width(width).child(content).build())
        .child(Container::new().height(inner.px()).build())
        .build();
    let scroll = Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .column()
                .flex_shrink(1.0)
                .min_height(Length::Px(0.0)),
        )
        .child(page)
        .build()
        .with_key("settings-main-scroll");
    Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(
            Style::new()
                .min_height(Length::Px(0.0))
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(
            Container::column()
                .width(Length::Pct(100.0))
                .style(Style::new().min_height(Length::Px(0.0)))
                .child(scroll)
                .children(bands)
                .build(),
        )
        .child(
            Container::column()
                .width(width)
                .style(Style::new().flex_shrink(0.0))
                .child(Container::new().height(inner.px()).build())
                .child(centered(proceed))
                .child(Container::new().height(outer.px()).build())
                .build(),
        )
        .build()
        .with_key(key)
}

fn centered(content: Element) -> Element {
    Container::column()
        .style(Style::new().align(AlignItems::CENTER))
        .child(content)
        .build()
}

fn account_title(theme: &ArtisanTheme, owner: &str, compact: bool) -> Element {
    let mut title_theme = *theme;
    title_theme.typography.scale *= if compact { 1.3 } else { 1.8 };
    let line_height = TextRole::Heading.line_px(&title_theme) * 0.8;
    Container::column()
        .children([owner, "Account"].map(|words| {
            Container::column()
                .height(line_height)
                .style(Style::new().justify(JustifyContent::CENTER))
                .child(
                    TextRole::Heading
                        .text(&title_theme, words.to_owned())
                        .build(),
                )
                .build()
        }))
        .build()
        .role(aqua_core::Role::Heading(2))
        .aria_label(format!("{owner} Account"))
}

fn feature_list(theme: &ArtisanTheme, rows: [(Icon, &str, bool); 5]) -> Element {
    let ink = Carve::of(theme).ink_dim;
    Container::column()
        .children(rows.map(|(icon, label, available)| {
            let row = ui::inline(Row::Key.gap().px())
                .style(Style::new().min_height(Length::Px(Row::Key.height(theme))))
                .child(glyph(icon, 16.0, ink).aria_hidden())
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
        .build()
}

impl Setup {
    fn title(&self) -> Option<&'static str> {
        match self.page {
            Page::Choice => Some("How do you want to use Artisan Editor?"),
            Page::Engines => Some("Choose your engines"),
            Page::Accounts => {
                let mut engines = self.signing_in_here();
                Some(match (engines.next(), engines.next()) {
                    (Some(EngineId::Claude), None) => "Sign in to Claude",
                    (Some(EngineId::Antigravity), None) => "Sign in to Antigravity",
                    (Some(_) | None, _) => "Sign in on this computer",
                })
            }
            Page::Features => Some("Make Artisan Editor yours"),
            Page::Speech => Some("Let’s hear your voice"),
            Page::Desktop => Some("Use this computer from anywhere"),
            Page::Defaults => Some("How should Artisan Editor feel?"),
            Page::Start | Page::Welcome | Page::SignIn | Page::Connecting | Page::Workspace => None,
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

    fn exit(&self, theme: &ArtisanTheme, label: &str, content: Content) -> Element {
        let margin = if theme.form == Form::Short {
            Space::S4
        } else {
            Space::S24
        };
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
            .child(Container::new().height(margin.px()).build())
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
            Page::Connecting
            | Page::Engines
            | Page::Features
            | Page::Speech
            | Page::Desktop
            | Page::Defaults => Some(self.exit_back(theme, "Back")),
            Page::Start
            | Page::Welcome
            | Page::Accounts
            | Page::Choice
            | Page::SignIn
            | Page::Workspace => None,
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
        let starlit = cloud && theme.colors.contrast != Contrast::High;
        let in_mode = |mode| ArtisanTheme {
            typography: theme.typography,
            form: theme.form,
            ..*ArtisanTheme::for_mode(mode)
        };
        let (frame_theme, theme) = if starlit {
            (&in_mode(ThemeMode::Dark), &in_mode(ThemeMode::Light))
        } else {
            (theme, theme)
        };
        let compact = width < FULL_CARD_WIDTH || theme.form == Form::Short;
        let (owner, id, label, action) = if cloud {
            ("Artisan", "setup-artisan", "Sign In", Action::Next)
        } else {
            ("Local", "setup-local", "Continue", Action::Local)
        };
        let identity = account_title(frame_theme, owner, compact);
        let control = ui::button(
            theme,
            id,
            label,
            ButtonTone::Primary,
            false,
            self.choose(action),
        )
        .aria_label(format!("{label} with {owner} Account"));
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
        let list = feature_list(theme, rows);
        let body = card::body(vec![list, control])
            .spaced(if compact { Space::S20 } else { Space::S32 })
            .build();
        Container::column()
            .width(width)
            .child(account_frame(
                frame_theme,
                theme,
                starlit,
                compact,
                identity,
                body,
            ))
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
            Page::Welcome => Body::Whole(self.welcome(theme, window_width)),
            Page::Choice => Body::Whole(present(
                self.comparison(theme, width),
                self.setup.scene.choice,
            )),
            Page::Connecting => Body::Whole(self.connecting(core, theme)),
            Page::Engines => self.engines(core, theme, width),
            Page::Accounts => self.accounts(core, theme, width),
            Page::Features => self.features(core, theme),
            #[cfg(not(target_arch = "wasm32"))]
            Page::Speech => self.speech(core, theme),
            #[cfg(target_arch = "wasm32")]
            Page::Speech => unreachable!("invariant: setup in the browser skips Speech"),
            #[cfg(not(target_arch = "wasm32"))]
            Page::Desktop => self.desktop(theme),
            #[cfg(target_arch = "wasm32")]
            Page::Desktop => unreachable!("invariant: setup in the browser skips Desktop"),
            Page::Defaults => self.personalize(core, theme),
            Page::SignIn | Page::Start | Page::Workspace => {
                unreachable!("invariant: setup screens are shown only within the wizard")
            }
        };
        let key = format!("setup-{:?}", self.setup.page);
        let edges = &self.controller.scroll_edges;
        let color = theme.colors.frame;
        let bands = [
            edges.band(
                "settings-edge-top",
                crate::ui::scroll_edge::Edge::Top,
                color,
            ),
            edges.band(
                "settings-edge-bottom",
                crate::ui::scroll_edge::Edge::Bottom,
                color,
            ),
        ];
        let viewport = match body {
            Body::Step { content, proceed } => {
                step_page(key, width, theme.form, content, proceed, bands)
            }
            Body::Whole(content) => {
                let page = Container::column()
                    .style(
                        Style::new()
                            .align(AlignItems::CENTER)
                            .justify(JustifyContent::CENTER)
                            .min_height(Length::Pct(100.0))
                            .flex_shrink(0.0),
                    )
                    .padded(if choice { Space::S6 } else { Space::S24 })
                    .child(Container::column().width(width).child(content).build())
                    .children(
                        (choice && width >= 400.0 && theme.form != Form::Short).then(|| {
                            let (_, top) = crate::frame::view::wordmark_origin();
                            let (_, height) = crate::frame::view::wordmark_size();
                            Container::new()
                                .height(top + height + header_offset)
                                .build()
                        }),
                    )
                    .build();
                Container::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0))
                    .style(Style::new().min_height(Length::Px(0.0)))
                    .child(crate::settings::view::scroll_page(key, page))
                    .children(bands)
                    .build()
            }
        };
        Container::column()
            .style(
                surface::frame(theme)
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .child(titlebar)
            .children(self.setup.title().map(|title| {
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
