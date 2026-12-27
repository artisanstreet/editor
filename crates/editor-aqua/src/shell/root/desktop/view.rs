use super::{
    Action, INSTALL, INSTALL_OLDER, Phase, SCREEN, State, Viewer, computers,
    keys::Convention,
    menus,
    typing::Typing,
    viewing::{Line, Menu, Viewing},
    words::{self, Hold},
};
use crate::core::{ForgePath, HostData};
use crate::measure::narrow;
use crate::shell::host::Shell;
use crate::ui::{
    carved::{
        button::{CarvedButton, Content, Tone},
        glyph::Icon,
    },
    kit::{
        Button, ButtonSize, ButtonTone, IconSize, Label, ProblemNotice, Space, Spaced, Surface,
        TextRole,
    },
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use aqua::prelude::ObservedWindowState;
use aqua_core::{BackgroundPaint, CursorIcon, Point, Role};
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_account::network::RelayQuota;
use artisan_api::desktop::{
    Support,
    shared::{Access, ControlCommand, Modifiers, Place, Setup},
};
use editor_assets::AssetId;
use editor_core::desktop::Link;
use std::{cell::Cell, rc::Rc};

type Actions = Rc<Cell<Option<Action>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AdrAccess {
    Included,
    ExtensionNeeded,
    Unknown,
}

impl AdrAccess {
    pub(super) fn of(quota: Option<&RelayQuota>) -> Self {
        match quota {
            Some(quota) if quota.subscription.includes_remote_desktop() => Self::Included,
            Some(_) => Self::ExtensionNeeded,
            None => Self::Unknown,
        }
    }
}

pub(super) fn install_command(host: &HostData) -> &'static str {
    if host.desktop_place.unreported() {
        INSTALL_OLDER
    } else {
        INSTALL
    }
}

fn guidance(host: &HostData) -> Option<Guidance> {
    let install = |words: &'static str| Guidance::Install {
        words,
        command: install_command(host),
    };
    match &host.desktop_place {
        Place::OnWindows { computer } => Some(Guidance::Elsewhere(words::on_windows(computer))),
        Place::Here(there) => match &there.setup {
            Setup::Ready { access } => (*access == Access::AskSomeone).then(|| {
                Guidance::Ask(
                    "Someone at the computer must approve each connection before its screen appears."
                        .into(),
                )
            }),
            Setup::ServiceMissing => Some(install(words::setup(there.platform))),
            Setup::ServiceOutdated => Some(install(
                "Remote desktop on this computer needs an update. Run this command on it, then connect again.",
            )),
            Setup::PermissionsMissing(missing) => Some(Guidance::Allow(
                missing
                    .iter()
                    .map(|permission| words::missing(*permission))
                    .collect(),
            )),
        },
        Place::Newer => Some(Guidance::Elsewhere(
            "This computer runs a newer Artisan. Update this Editor to use its remote desktop."
                .into(),
        )),
        Place::Unreported => match host.desktop {
            Support::Unsupported => Some(Guidance::Elsewhere(
                "Use a signed-in Windows or Wayland desktop, or an Apple silicon Mac with Artisan Screen."
                    .into(),
            )),
            Support::MacSetupRequired => Some(install(
                "Run this command in Terminal on the Mac, then allow Screen Recording and Accessibility. Requires macOS 14 or later and the Xcode Command Line Tools.",
            )),
            Support::Wayland => Some(Guidance::Ask(
                "On the other computer, choose a display and allow screen sharing, keyboard and pointer access."
                    .into(),
            )),
            Support::Windows => Some(Guidance::Ask(
                "Someone at the other computer must approve sharing its main display, keyboard and mouse."
                    .into(),
            )),
            Support::Mac | Support::Unreported => None,
        },
    }
}

const fn upkeep(host: &HostData) -> Option<&'static str> {
    match &host.desktop_place {
        Place::Here(there) => words::upkeep(there.upkeep),
        Place::Unreported | Place::OnWindows { .. } | Place::Newer => None,
    }
}

enum Guidance {
    Elsewhere(String),
    Install {
        words: &'static str,
        command: &'static str,
    },
    Allow(Vec<&'static str>),
    Ask(String),
}

pub(super) fn page(
    theme: &ArtisanTheme,
    host: &HostData,
    viewer: &Viewer,
    adr: AdrAccess,
    width: f32,
) -> Element {
    let back = Rc::clone(&viewer.action);
    let breadcrumb = Button::new(
        "desktop-back",
        *theme,
        ButtonTone::Quiet,
        ButtonSize::Sm,
        Label::IconText(AssetId::TABLER_CHEVRON_LEFT, "Computers".into()),
    )
    .on_activate(move |_| back.set(Some(Action::Back)))
    .build();
    let guidance = guidance(host);
    let open = !matches!(guidance, Some(Guidance::Elsewhere(_)));
    let mut body = computers::body(width)
        .spaced(Space::S16)
        .child(Container::row().child(breadcrumb).build())
        .child(header(theme, host, viewer, adr, open));
    if let State::Failed { problem, .. } = &viewer.state {
        body = body.child(ProblemNotice::new("desktop-problem", *theme, problem).build());
    }
    if host.is_live() {
        body = body.children(upkeep(host).map(|words| description(theme, words)));
        body = body.children(guidance.map(|guidance| match guidance {
            Guidance::Elsewhere(words) | Guidance::Ask(words) => description(theme, words),
            Guidance::Install { words, command } => {
                setup(theme, &viewer.action, words, command, width)
            }
            Guidance::Allow(missing) => allow(theme, &missing),
        }));
    } else {
        body = body.child(description(
            theme,
            "This computer is offline. You can connect when its Forge is back online.",
        ));
    }
    if open {
        body = body.child(shortcuts(theme, width));
    }
    computers::frame(format!("desktop-settings-{}", host.id), body.build())
}

fn header(
    theme: &ArtisanTheme,
    host: &HostData,
    viewer: &Viewer,
    adr: AdrAccess,
    open: bool,
) -> Element {
    let path = host.client.path();
    let connection = if !host.is_live() {
        "Offline"
    } else if path == ForgePath::Relay && adr == AdrAccess::ExtensionNeeded {
        "Requires the ADR extension"
    } else {
        computers::route(path)
    };
    let phase = match &viewer.state {
        State::Active(active) => Some(&active.phase),
        State::Ready | State::Failed { .. } => None,
    };
    let caption = match phase {
        Some(Phase::Connecting(_)) => format!("Connecting to {}…", host.name),
        Some(Phase::AwaitingApproval {
            seconds_left: Some(seconds),
            ..
        }) => format!(
            "Waiting for approval on {}. The request ends in {seconds} seconds.",
            host.name
        ),
        Some(Phase::AwaitingApproval { .. }) => {
            format!("Waiting for approval on {}…", host.name)
        }
        Some(Phase::Viewing(_)) => format!("Sharing the screen, {connection}"),
        None => format!("Remote desktop, {connection}"),
    };
    let text = Container::column()
        .spaced(Space::S4)
        .style(grow())
        .child(title(theme, &host.name).role(Role::Heading(1)))
        .child(description(theme, caption))
        .build();
    let (name, action) = match (&viewer.state, phase) {
        (State::Failed { .. }, _) => ("Reconnect", Action::Connect),
        (State::Active(_), _) => ("Cancel", Action::Cancel),
        (State::Ready, _) => ("Connect", Action::Connect),
    };
    let send = Rc::clone(&viewer.action);
    let button = CarvedButton::label("desktop-connect", *theme, Tone::Horizon, name)
        .disabled(!host.is_live() || !open)
        .on_activate(move |_| send.set(Some(action)))
        .build();
    Container::row()
        .spaced(Space::S16)
        .style(Style::new().align(AlignItems::CENTER))
        .child(text)
        .child(button)
        .build()
}

fn title(theme: &ArtisanTheme, words: &str) -> Element {
    TextRole::Heading
        .text(theme, words.to_owned())
        .overflow(OverflowMode::EndEllipsis)
        .style(Style::new().min_width(Length::Px(0.0)).text_wrap(false))
        .build()
}

fn grow() -> Style {
    Style::new()
        .flex_grow(1.0)
        .flex_shrink(1.0)
        .min_width(Length::Px(0.0))
}

fn description(theme: &ArtisanTheme, words: impl Into<String>) -> Element {
    TextRole::Label
        .text(theme, words.into())
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .wrap(true)
        .build()
}

fn setting(
    theme: &ArtisanTheme,
    label: &str,
    hint: impl Into<String>,
    controls: Element,
    width: f32,
) -> Element {
    let name = Container::column()
        .style(grow())
        .spaced(Space::S4)
        .child(TextRole::LabelStrong.text(theme, label.to_owned()).build())
        .child(description(theme, hint))
        .build();
    let row = if width < 660.0 {
        Container::column()
            .spaced(Space::S12)
            .style(Style::new().align(AlignItems::START))
    } else {
        Container::row()
            .spaced(Space::S24)
            .style(Style::new().align(AlignItems::CENTER))
    };
    let padding = if width < 430.0 { Space::S8 } else { Space::S12 };
    row.padded(padding).child(name).child(controls).build()
}

fn settings_card(theme: &ArtisanTheme, rows: Vec<Element>) -> Element {
    Surface::Card
        .build(theme, rows)
        .style(Style::new().flex_grow(0.0).flex_shrink(0.0))
}

fn setup(
    theme: &ArtisanTheme,
    actions: &Actions,
    words: &'static str,
    command: &'static str,
    width: f32,
) -> Element {
    let send = Rc::clone(actions);
    let copy = CarvedButton::label(
        "desktop-copy-install",
        *theme,
        Tone::Secondary,
        "Copy command",
    )
    .on_activate(move |_| send.set(Some(Action::CopyCommand)))
    .build();
    let row = if width < 430.0 {
        Container::column().style(Style::new().align(AlignItems::START))
    } else {
        Container::row().style(Style::new().align(AlignItems::CENTER))
    };
    let line = row
        .spaced(Space::S8)
        .child(TextRole::Code.text(theme, command).style(grow()).build())
        .child(copy)
        .build();
    let instructions = Container::column()
        .padded(Space::S12)
        .spaced(Space::S8)
        .child(
            TextRole::LabelStrong
                .text(theme, "Set up remote desktop")
                .build(),
        )
        .child(description(theme, words))
        .child(line)
        .build();
    settings_card(theme, vec![instructions])
}

fn allow(theme: &ArtisanTheme, missing: &[&'static str]) -> Element {
    let steps = Container::column()
        .padded(Space::S12)
        .spaced(Space::S8)
        .child(
            TextRole::LabelStrong
                .text(theme, "Permission needed on the computer")
                .build(),
        )
        .children(missing.iter().map(|words| description(theme, *words)))
        .build();
    settings_card(theme, vec![steps])
}

fn shortcuts(theme: &ArtisanTheme, width: f32) -> Element {
    let pair = |first: &str, second: &str| {
        Container::column()
            .spaced(Space::S4)
            .child(TextRole::Label.text(theme, first.to_owned()).build())
            .child(description(theme, second))
            .build()
    };
    setting(
        theme,
        "Clipboard",
        "Copying on the computer brings text and images here, and pasting there sends yours.",
        Container::row()
            .spaced(Space::S16)
            .children((!theme.form.phone()).then(|| pair("Open or leave", "Ctrl + Shift + D")))
            .build(),
        width,
    )
}

const PHONE: f32 = 600.0;
const LIGHTS: f32 = 78.0;
const BANNER: f32 = 460.0;
const KEY_BAR: f32 = 48.0;
pub(super) const TYPING: &str = "desktop-typing";

fn menu_button(
    theme: &ArtisanTheme,
    viewer: &Viewer,
    menu: Menu,
    icon: Icon,
    label: String,
    narrow: bool,
) -> CarvedButton {
    let send = Rc::clone(&viewer.action);
    let content = if narrow {
        Content::Icon(icon, label)
    } else {
        Content::IconLabel(icon, label)
    };
    CarvedButton::new(menus::anchor(menu), *theme, Tone::Secondary, content)
        .on_activate(move |_| send.set(Some(Action::Open(menu))))
}

fn display_button(
    theme: &ArtisanTheme,
    viewer: &Viewer,
    viewing: &Viewing,
    compact: bool,
) -> Option<CarvedButton> {
    if viewing.status.displays.as_ref()?.all().len() < 2 {
        return None;
    }
    Some(menu_button(
        theme,
        viewer,
        Menu::Displays,
        Icon::Laptop,
        viewing.display()?.name.clone(),
        compact,
    ))
}

#[expect(
    clippy::disallowed_methods,
    reason = "the window's own buttons decide where the toolbar starts, not a spacing token"
)]
fn toolbar(
    theme: &ArtisanTheme,
    name: &str,
    viewer: &Viewer,
    viewing: &Viewing,
    width: f32,
) -> Element {
    let leave = Rc::clone(&viewer.action);
    let lead = if cfg!(target_os = "macos") && !viewing.full {
        LIGHTS
    } else {
        0.0
    };
    let room = (width - lead).max(0.0);
    let narrow = room < PHONE;
    let compact = room < 900.0;
    let people = matches!(viewing.link, Link::Shared(_)).then(|| {
        menu_button(
            theme,
            viewer,
            Menu::People,
            Icon::User,
            words::holding(viewing.roster(), viewing.stage()),
            narrow,
        )
    });
    let (row, gap, longest) = if narrow {
        (Container::row().width(room), Space::S6, room)
    } else {
        (Container::row(), Space::S8, 240.0)
    };
    let cramped = room < 240.0;
    let tool = |button: CarvedButton| {
        if cramped {
            button.width(ButtonSize::Md.height()).build()
        } else {
            button.build()
        }
    };
    row.spaced(if cramped { Space::S2 } else { gap })
        .padded(Space::S6)
        .height(crate::shell::layout::TITLEBAR_HEIGHT)
        .style(
            Style::new()
                .max_width(Length::Px(room))
                .margin_insets(aqua_core::Insets {
                    left: lead,
                    right: 0.0,
                    top: 0.0,
                    bottom: 0.0,
                })
                .align(AlignItems::CENTER)
                .flex_shrink(0.0),
        )
        .children((!narrow).then(|| {
            IconSize::Lg.glyph(
                AssetId::TABLER_DEVICE_LAPTOP,
                theme.colors.text_muted.to_reference_paint(),
            )
        }))
        .children((!cramped).then(|| {
            TextRole::LabelStrong
                .text(theme, name.to_owned())
                .overflow(OverflowMode::EndEllipsis)
                .style(grow().text_wrap(false).max_width(Length::Px(longest)))
                .build()
        }))
        .children(people.map(tool))
        .children(display_button(theme, viewer, viewing, compact).map(tool))
        .child(tool(menu_button(
            theme,
            viewer,
            Menu::Keys,
            Icon::Terminal,
            "Keys".into(),
            compact,
        )))
        .child(tool(menu_button(
            theme,
            viewer,
            Menu::More,
            Icon::Menu,
            "View".into(),
            compact,
        )))
        .child(tool(
            CarvedButton::new(
                "desktop-disconnect",
                *theme,
                Tone::Secondary,
                if narrow {
                    Content::Icon(Icon::Close, "Disconnect".into())
                } else {
                    Content::Label("Disconnect".into())
                },
            )
            .on_activate(move |_| leave.set(Some(Action::Back))),
        ))
        .build()
}

fn screen(theme: &ArtisanTheme, viewing: &Viewing, name: &str) -> Element {
    let (width, height) = viewing.viewport.size;
    let picture = viewing
        .picture
        .as_ref()
        .filter(|_| !words::hidden(viewing.stage()));
    let tiles = picture.map_or_else(Vec::new, |picture| {
        picture.elements(&viewing.viewport.layout(picture.extent))
    });
    let dimmed = viewing.line != Line::Steady;
    let pointer = picture.and_then(|_| viewing.pointer());
    let icon = if viewing.draws_pointer() {
        CursorIcon::Hidden
    } else {
        CursorIcon::Default
    };
    Container::new()
        .width(width)
        .height(height)
        .clip(true)
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.frame.to_reference_paint(),
                ))
                .opacity(if dimmed { 0.5 } else { 1.0 }),
        )
        .children(tiles)
        .children(pointer)
        .build()
        .role(Role::Image)
        .aria_label(format!("Screen of {name}"))
        .cursor(icon)
        .debug_selector(SCREEN)
}

fn scene(theme: &ArtisanTheme, viewing: &Viewing) -> Option<Element> {
    let stage = viewing.stage();
    if !words::hidden(stage) {
        return None;
    }
    let message = words::stage(stage)?;
    let (width, height) = viewing.viewport.size;
    Some(
        Container::column()
            .width(width)
            .height(height)
            .padded(Space::S24)
            .spaced(Space::S8)
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), None, None)
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER),
            )
            .child(TextRole::Heading.text(theme, message.title).build())
            .children(message.detail.map(|detail| description(theme, detail)))
            .build()
            .aria_live(aqua_core::LiveRegion::Polite),
    )
}

impl Viewer {
    pub(super) fn present(
        &mut self,
        shell: &Shell,
        window: &ObservedWindowState,
    ) -> Option<Element> {
        let theme = shell.preferences.theme();
        let insets = shell.page_insets(window);
        let (width, height) = (
            narrow(window.inner_size.width),
            narrow(window.inner_size.height),
        );
        let (_, viewing) = self.viewing_mut()?;
        viewing.full = window.fullscreen;
        let bar = if viewing.full {
            0.0
        } else {
            crate::shell::titlebar::pinned_height(
                crate::shell::layout::TITLEBAR_HEIGHT,
                window.zoom,
            )
        };
        let keyboard = if viewing.typing.is_some() {
            KEY_BAR
        } else {
            0.0
        };
        viewing.viewport.origin = Point::new(insets.left, insets.top + bar);
        viewing.viewport.size = (width.max(1.0), (height - bar - keyboard).max(1.0));
        viewing.viewport.density = narrow(window.scale_factor);
        let viewing = self
            .viewing()
            .expect("invariant: the viewing session was just measured");
        let name = shell
            .core
            .host(&self.host)
            .map_or("Remote desktop", |host| host.name.as_str());
        let room = if viewing.full {
            width
        } else {
            narrow(window.inner_size.width * window.zoom)
                - crate::shell::layout::caption_controls(&theme).w
        };
        let tools = toolbar(&theme, name, self, viewing, room);
        let (titlebar, floating) = if viewing.full {
            (
                None,
                viewing.toolbar_shown.then(|| {
                    Container::row()
                        .width(width)
                        .style(
                            Style::new()
                                .absolute_at(Some(0.0), Some(0.0), None, None)
                                .background_paint(BackgroundPaint::Solid(
                                    theme.colors.frame.to_reference_paint(),
                                )),
                        )
                        .child(tools)
                        .build()
                }),
            )
        } else {
            (
                Some(shell.titlebar.with_tools(&theme, window, Some(tools))),
                None,
            )
        };
        let screen = Container::new()
            .width(width)
            .height(viewing.viewport.size.1)
            .clip(true)
            .child(screen(&theme, viewing, name))
            .children(scene(&theme, viewing))
            .children(self.banner(&theme, viewing, name))
            .children(floating)
            .build();
        Some(
            Container::column()
                .width(width)
                .height(height)
                .style(Style::new().background_paint(BackgroundPaint::Solid(
                    theme.colors.frame.to_reference_paint(),
                )))
                .children(titlebar)
                .child(screen)
                .children(
                    viewing
                        .typing
                        .as_ref()
                        .map(|typing| self.key_bar(&theme, viewing, typing, width)),
                )
                .build()
                .with_key("desktop-display"),
        )
    }

    fn banner(&self, theme: &ArtisanTheme, viewing: &Viewing, name: &str) -> Option<Element> {
        let roster = viewing.roster();
        let asking = (Hold::of(roster) == Hold::You)
            .then(|| roster.asking.first())
            .flatten()
            .and_then(|id| words::participant(roster, *id));
        let (words, buttons) = match viewing.line {
            Line::Interrupted => (format!("Reconnecting to {name}…"), Vec::new()),
            Line::AwaitingApproval => (format!("Waiting for approval on {name}…"), Vec::new()),
            Line::Steady => {
                if let Some(asking) = asking {
                    let answer = |key: &'static str, label: &str, tone, command| {
                        let send = Rc::clone(&self.action);
                        CarvedButton::label(key, *theme, tone, label)
                            .on_activate(move |_| send.set(Some(Action::Control(command))))
                            .build()
                    };
                    (
                        format!("{} asks for control.", words::name(roster, asking)),
                        vec![
                            answer(
                                "desktop-decline",
                                "Decline",
                                Tone::Secondary,
                                ControlCommand::Decline { asking: asking.id },
                            ),
                            answer(
                                "desktop-give",
                                "Give control",
                                Tone::Horizon,
                                ControlCommand::Give { to: asking.id },
                            ),
                        ],
                    )
                } else if let Some(note) = &viewing.note {
                    (note.words.clone(), Vec::new())
                } else if roster.asking.contains(&roster.you) {
                    ("Asking for control…".to_owned(), Vec::new())
                } else {
                    let stage = viewing.stage();
                    if words::hidden(stage) || stage.controllable() {
                        return None;
                    }
                    let message = words::stage(stage)?;
                    (
                        message.detail.map_or_else(
                            || format!("{}.", message.title),
                            |detail| format!("{}. {detail}", message.title),
                        ),
                        Vec::new(),
                    )
                }
            }
        };
        let room = viewing.viewport.size.0;
        let width = BANNER.min(Space::S24.px().mul_add(-1.0, room));
        let content = Container::row()
            .width(Length::Pct(100.0))
            .padded(Space::S12)
            .spaced(Space::S12)
            .style(Style::new().align(AlignItems::CENTER))
            .child(
                TextRole::Label
                    .text(theme, words)
                    .wrap(true)
                    .style(grow())
                    .build(),
            )
            .children(buttons)
            .build();
        Some(
            Surface::Menu
                .build(theme, vec![content])
                .style(Style::new().width(Length::Px(width)).absolute_at(
                    Some((room - width) / 2.0),
                    None,
                    None,
                    Some(Space::S16.px()),
                ))
                .aria_live(aqua_core::LiveRegion::Polite)
                .with_key("desktop-banner"),
        )
    }

    fn soft_keys(&self, theme: &ArtisanTheme, convention: Convention, typing: &Typing) -> Element {
        let meta = match convention {
            Convention::Apple => "Cmd",
            Convention::Other => "Win",
        };
        let sticky = [
            (Modifiers::CONTROL, "Ctrl"),
            (
                Modifiers::ALT,
                if convention == Convention::Apple {
                    "Opt"
                } else {
                    "Alt"
                },
            ),
            (Modifiers::SHIFT, "Shift"),
            (Modifiers::META, meta),
        ]
        .map(|(modifier, label)| {
            let tone = if typing.sticky.has(modifier) {
                Tone::Horizon
            } else {
                Tone::Secondary
            };
            self.soft(theme, label, tone, Action::Sticky(modifier))
        });
        let named = [
            ("Esc", 0x29),
            ("Tab", 0x2b),
            ("←", 0x50),
            ("↑", 0x52),
            ("↓", 0x51),
            ("→", 0x4f),
            ("Del", 0x4c),
            ("Home", 0x4a),
            ("End", 0x4d),
            ("PgUp", 0x4b),
            ("PgDn", 0x4e),
        ]
        .map(|(label, usage)| self.soft(theme, label, Tone::Secondary, Action::Soft(usage)));
        let functions = (1_u16..=12).map(|number| {
            self.soft(
                theme,
                &format!("F{number}"),
                Tone::Secondary,
                Action::Soft(0x39 + number),
            )
        });
        Scroll::new()
            .preserve_offset(true)
            .height(KEY_BAR)
            .style(grow().row())
            .child(
                Container::row()
                    .spaced(Space::S6)
                    .height(KEY_BAR)
                    .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
                    .children(sticky)
                    .children(named)
                    .children(functions)
                    .build(),
            )
            .build()
            .with_key("desktop-key-bar")
    }

    fn typing_field(&self, theme: &ArtisanTheme, typing: &Typing) -> Element {
        let changed = Rc::clone(&self.typed);
        let submitted = Rc::clone(&self.action);
        EditorController::from_shared(Rc::clone(&typing.field), move |event| match event {
            EditorEvent::Changed => changed.set(true),
            EditorEvent::Submitted => submitted.set(Some(Action::Submitted)),
            EditorEvent::PresentationChanged
            | EditorEvent::SelectionChanged { .. }
            | EditorEvent::List(_)
            | EditorEvent::PastedFiles { .. } => {}
        })
        .purpose(aqua_core::TextPurpose::Plain)
        .element_with_notice_keyed(
            TYPING,
            Mode::SingleLine,
            theme,
            "Type here",
            true,
            false,
        )
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the bar keeps its keys full height, so only its sides are padded"
    )]
    fn key_bar(
        &self,
        theme: &ArtisanTheme,
        viewing: &Viewing,
        typing: &Typing,
        width: f32,
    ) -> Element {
        let hide = {
            let send = Rc::clone(&self.action);
            CarvedButton::new(
                "desktop-hide-keyboard",
                *theme,
                Tone::Secondary,
                Content::Icon(Icon::ChevronDown, "Hide keyboard".into()),
            )
            .on_activate(move |_| send.set(Some(Action::Typing(false))))
            .build()
        };
        let keys = self.soft_keys(theme, viewing.there(), typing);
        let field = self.typing_field(theme, typing);
        Container::row()
            .width(width)
            .height(KEY_BAR)
            .spaced(Space::S6)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .padding_insets(aqua_core::Insets {
                        left: Space::S8.px(),
                        right: Space::S8.px(),
                        top: 0.0,
                        bottom: 0.0,
                    }),
            )
            .child(
                Container::new()
                    .width(1.0)
                    .height(1.0)
                    .clip(true)
                    .style(Style::new().opacity(0.0))
                    .child(field)
                    .build(),
            )
            .child(keys)
            .child(hide)
            .build()
    }

    fn soft(&self, theme: &ArtisanTheme, label: &str, tone: Tone, action: Action) -> Element {
        let send = Rc::clone(&self.action);
        CarvedButton::label(format!("desktop-key-{label}"), *theme, tone, label)
            .on_activate(move |_| send.set(Some(action)))
            .build()
    }
}
