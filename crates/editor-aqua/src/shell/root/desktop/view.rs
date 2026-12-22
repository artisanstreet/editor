use super::{Action, INSTALL_COMMAND, Panel, State, View, Viewer, computers, input::Clipboard};
use crate::core::{ForgePath, HostData};
use crate::ui::{
    carved::{
        button::{CarvedButton, Content, Tone},
        glyph::Icon,
    },
    kit::{
        Button, ButtonSize, ButtonTone, IconSize, Label, ProblemNotice, Space, Spaced, Surface,
        TextRole,
    },
    theme::ArtisanTheme,
};
use aqua_core::Role;
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use artisan_account::network::RelayQuota;
use artisan_api::desktop::Support;
use editor_assets::AssetId;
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

pub(super) fn page(
    theme: &ArtisanTheme,
    host: &HostData,
    viewer: &Viewer,
    adr: AdrAccess,
    width: f32,
) -> Element {
    let action = &viewer.action;
    let back = Rc::clone(action);
    let back_label = if viewer.connected() {
        "Disconnect"
    } else {
        "Computers"
    };
    let breadcrumb = Button::new(
        "desktop-back",
        *theme,
        ButtonTone::Quiet,
        ButtonSize::Sm,
        Label::IconText(AssetId::TABLER_CHEVRON_LEFT, back_label.into()),
    )
    .on_activate(move |_| back.set(Some(Action::Back)))
    .build();
    let mut body = computers::body(width)
        .spaced(Space::S16)
        .child(Container::row().child(breadcrumb).build())
        .child(header(theme, host, viewer, adr));
    if let State::Failed(problem) = &viewer.state {
        body = body.child(ProblemNotice::new("desktop-problem", *theme, problem).build());
    }
    if let State::Active {
        view:
            View::Connected {
                panel:
                    Panel::Settings {
                        transfer_error: Some(problem),
                    },
                ..
            },
        ..
    } = &viewer.state
    {
        body = body.child(ProblemNotice::new("desktop-clipboard-problem", *theme, problem).build());
    }
    if !host.is_live() {
        body = body.child(description(
            theme,
            "This computer is offline. You can connect when its Forge is back online.",
        ));
    } else if host.desktop == Support::Unsupported {
        if !matches!(viewer.state, State::Failed(_)) {
            body = body.child(description(
                theme,
                "Use a signed-in Windows or Wayland desktop, or an Apple silicon Mac with Artisan Screen.",
            ));
        }
    } else if host.desktop == Support::MacSetupRequired && !viewer.connected() {
        body = body.child(setup(theme, &viewer.action, width));
    } else {
        let approval = match host.desktop {
            Support::Wayland => Some(
                "On the other computer, choose a display and allow screen sharing, keyboard and pointer access.",
            ),
            Support::Windows => Some(
                "Someone at the other computer must approve sharing its main display, keyboard and mouse.",
            ),
            Support::Mac
            | Support::MacSetupRequired
            | Support::Unsupported
            | Support::Unreported => None,
        };
        if let Some(message) = approval.filter(|_| !viewer.connected()) {
            body = body.child(description(theme, message));
        }
        body = body.child(clipboard(theme, viewer, width));
        if host.desktop == Support::Wayland {
            body = body.child(description(
                    theme,
                    "If the other computer’s keyboard layout can’t type a character, use Send text and paste it there.",
                ));
        }
    }
    computers::frame(format!("desktop-settings-{}", host.id), body.build())
}

fn header(theme: &ArtisanTheme, host: &HostData, viewer: &Viewer, adr: AdrAccess) -> Element {
    let connection = if !host.is_live() {
        "Offline"
    } else if viewer.path == ForgePath::Relay && adr == AdrAccess::ExtensionNeeded {
        "Requires the ADR extension"
    } else {
        computers::route(viewer.path)
    };
    let caption = match viewer.state {
        State::Active {
            view: View::Connecting,
            ..
        } => format!("Connecting to {}…", host.name),
        State::Active {
            view: View::AwaitingApproval,
            ..
        } => format!("Waiting for approval on {}…", host.name),
        State::Active { .. } => format!("Sharing the screen, {connection}"),
        State::Ready | State::Failed(_) => format!("Remote desktop, {connection}"),
    };
    let text = Container::column()
        .spaced(Space::S4)
        .style(grow())
        .child(title(theme, &host.name).role(Role::Heading(1)))
        .child(description(theme, caption))
        .build();
    let (name, action) = match viewer.state {
        State::Ready => ("Connect", Action::Connect),
        State::Failed(_) => ("Reconnect", Action::Connect),
        State::Active {
            view: View::Connecting | View::AwaitingApproval,
            ..
        } => ("Cancel", Action::Cancel),
        State::Active { .. } => ("Resume desktop", Action::Resume),
    };
    let send = Rc::clone(&viewer.action);
    let button = CarvedButton::label("desktop-connect", *theme, Tone::Horizon, name)
        .disabled(!host.is_live() || host.desktop == Support::Unsupported)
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

fn setup(theme: &ArtisanTheme, actions: &Actions, width: f32) -> Element {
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
    let command = row
        .spaced(Space::S8)
        .child(
            TextRole::Code
                .text(theme, INSTALL_COMMAND)
                .style(grow())
                .build(),
        )
        .child(copy)
        .build();
    let instructions = Container::column()
        .padded(Space::S12)
        .spaced(Space::S8)
        .child(TextRole::LabelStrong.text(theme, "Set up Artisan Screen").build())
        .child(description(theme, "Run this command in Terminal on the Mac, then allow Screen Recording and Accessibility. Requires macOS 14 or later and the Xcode Command Line Tools."))
        .child(command)
        .build();
    settings_card(theme, vec![instructions])
}

fn clipboard(theme: &ArtisanTheme, viewer: &Viewer, width: f32) -> Element {
    let controls = if viewer.connected() {
        transfers(theme, &viewer.action)
    } else {
        let pair = |first: &str, second: &str| {
            Container::column()
                .spaced(Space::S4)
                .child(TextRole::Label.text(theme, first.to_owned()).build())
                .child(TextRole::Label.text(theme, second.to_owned()).build())
                .build()
        };
        Container::row()
            .spaced(Space::S16)
            .child(pair("Fetch text", "Send text"))
            .child(pair("Ctrl + Shift + C", "Ctrl + Shift + V"))
            .build()
    };
    setting(
        theme,
        "Clipboard",
        "Text moves between computers only when you request it.",
        controls,
        width,
    )
}

fn transfers(theme: &ArtisanTheme, actions: &Actions) -> Element {
    let mut row = Container::row().spaced(Space::S8);
    for (key, label, direction) in [
        ("desktop-fetch", "Fetch text", Clipboard::Fetch),
        ("desktop-send", "Send text", Clipboard::Send),
    ] {
        let send = Rc::clone(actions);
        row = row.child(
            CarvedButton::label(key, *theme, Tone::Secondary, label)
                .on_activate(move |_| send.set(Some(Action::Clipboard(direction))))
                .build(),
        );
    }
    row.build()
}

pub(super) fn toolbar(theme: &ArtisanTheme, name: &str, width: f32, actions: &Actions) -> Element {
    let settings = Rc::clone(actions);
    let leave = Rc::clone(actions);
    Container::row()
        .spaced(Space::S8)
        .padded(Space::S6)
        .height(crate::shell::layout::TITLEBAR_HEIGHT)
        .style(Style::new().max_width(Length::Px((width - Space::S32.px()).max(0.0))))
        .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
        .child(IconSize::Lg.glyph(
            AssetId::TABLER_DEVICE_LAPTOP,
            theme.colors.text_muted.to_reference_paint(),
        ))
        .child(
            TextRole::LabelStrong
                .text(theme, name.to_owned())
                .overflow(OverflowMode::EndEllipsis)
                .style(grow().text_wrap(false).max_width(Length::Px(240.0)))
                .build(),
        )
        .children((width >= 688.0).then(|| transfers(theme, actions)))
        .child(
            CarvedButton::new(
                "desktop-options",
                *theme,
                Tone::Secondary,
                Content::IconLabel(Icon::Gear, "Settings".into()),
            )
            .on_activate(move |_| settings.set(Some(Action::Settings)))
            .build(),
        )
        .child(
            CarvedButton::label("desktop-disconnect", *theme, Tone::Secondary, "Disconnect")
                .on_activate(move |_| leave.set(Some(Action::Back)))
                .build(),
        )
        .build()
}
