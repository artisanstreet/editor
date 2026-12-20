use super::{
    Action, INSTALL_COMMAND, LayoutKeys, Limit, Mapping, Panel, Quality, State, View, Viewer,
    computers, input::Clipboard,
};
use crate::core::{ForgePath, HostData};
use crate::ui::{
    carved::{
        button::{CarvedButton, Content, Tone},
        glyph::Icon,
    },
    kit::{
        Button, ButtonSize, ButtonTone, Divider, IconSize, Label, ProblemNotice, Space, Spaced,
        Surface, TextRole,
    },
    segmented_control::{Segment, SegmentedControl},
    theme::ArtisanTheme,
};
use aqua_core::Role;
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems,
    element::{Container, Element},
    style::{Length, Style},
};
use artisan_api::desktop::Support;
use editor_assets::AssetId;
use std::{cell::Cell, rc::Rc};

type Actions = Rc<Cell<Option<Action>>>;

pub(super) fn page(theme: &ArtisanTheme, host: &HostData, viewer: &Viewer, width: f32) -> Element {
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
        .child(header(theme, host, viewer));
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
    if let Some(error) = &viewer.preferences_error {
        body = body.child(ProblemNotice::new("desktop-preferences-problem", *theme, error).build());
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
                "Remote desktop requires a Mac running Artisan Screen.",
            ));
        }
    } else {
        let needs_setup = host.desktop == Support::MacSetupRequired && !viewer.connected();
        if needs_setup {
            body = body.child(setup(theme, &viewer.action, width));
        }
        if !needs_setup {
            body = body.child(clipboard(theme, viewer, width));
        }
    }
    computers::frame(format!("desktop-settings-{}", host.id), body.build())
}

fn header(theme: &ArtisanTheme, host: &HostData, viewer: &Viewer) -> Element {
    let connection = if !host.is_live() {
        "Offline"
    } else if viewer.profile.path == ForgePath::Relay {
        "ADR requires Plus"
    } else {
        computers::route(viewer.profile.path)
    };
    let caption = match viewer.state {
        State::Active {
            view: View::Connecting,
            ..
        } => format!("Connecting to {}…", host.name),
        State::Active { .. } => format!("Sharing the screen  ·  {connection}"),
        State::Ready | State::Failed(_) => format!("Remote desktop  ·  {connection}"),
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
            view: View::Connecting,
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

fn choice<T: Copy + Eq + 'static>(
    theme: &ArtisanTheme,
    actions: &Actions,
    label: &'static str,
    current: T,
    options: &[(T, &'static str)],
    action: fn(T) -> Action,
) -> Element {
    let send = Rc::clone(actions);
    let (&(first, name), rest) = options
        .split_first()
        .expect("invariant: a desktop setting offers at least one choice");
    SegmentedControl::new(
        format!("desktop-{label}"),
        *theme,
        label,
        current,
        Segment::new(first, name),
    )
    .options(rest.iter().map(|(value, name)| Segment::new(*value, *name)))
    .carved()
    .on_change(move |value| send.set(Some(action(value))))
    .build()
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

pub(super) fn preferences(
    theme: &ArtisanTheme,
    core: &crate::core::Core,
    desktop: &super::Desktop,
    width: f32,
) -> Element {
    let Some(viewer) = &desktop.viewer else {
        return description(
            theme,
            "Pair a Mac in Computers to configure its remote desktop.",
        );
    };
    let mut body = Container::column().spaced(Space::S16);
    let computers = core
        .hosts()
        .map(|(_, host)| host)
        .filter(|host| host.desktop != Support::Unsupported)
        .collect::<Vec<_>>();
    let mut hosts = if computers.len() > 3 || width < 480.0 {
        Container::column().style(Style::new().align(AlignItems::START))
    } else {
        Container::row()
    }
    .spaced(Space::S8);
    for host in computers {
        let pick = Rc::clone(&desktop.pick);
        let id = host.id.clone();
        let tone = if viewer.current(host) {
            Tone::Horizon
        } else {
            Tone::Secondary
        };
        hosts = hosts.child(
            CarvedButton::label(
                format!("desktop-host-{id}"),
                *theme,
                tone,
                host.name.clone(),
            )
            .on_activate(move |_| pick.set(Some(id.clone())))
            .build(),
        );
    }
    body = body.child(hosts.build());
    if let Some(error) = &viewer.preferences_error {
        body = body.child(ProblemNotice::new("desktop-save-problem", *theme, error).build());
    }
    body = body.child(settings(theme, viewer, width));
    if viewer.settings.keyboard == LayoutKeys::Custom {
        body = body.child(shortcuts(theme, viewer));
    }
    body.build()
}

fn settings(theme: &ArtisanTheme, viewer: &Viewer, width: f32) -> Element {
    let prefs = &viewer.settings;
    let actions = &viewer.action;
    let quality = choice(
        theme,
        actions,
        "Picture quality",
        prefs.quality,
        &[
            (Quality::Clarity, "Clarity"),
            (Quality::Balanced, "Balanced"),
            (Quality::Competitive, "Competitive"),
            (Quality::Native, "Native"),
        ],
        Action::Quality,
    );
    let limit = choice(
        theme,
        actions,
        "Bandwidth limit",
        prefs.limit,
        &[
            (Limit::Ten, "10 Mbps"),
            (Limit::Fifty, "50 Mbps"),
            (Limit::Hundred, "100 Mbps"),
            (Limit::Unlimited, "Unlimited"),
        ],
        Action::Bandwidth,
    );
    let scale = choice(
        theme,
        actions,
        "Display size",
        prefs.actual,
        &[(false, "Fit to window"), (true, "Actual pixels")],
        Action::Actual,
    );
    let keys = choice(
        theme,
        actions,
        "Keyboard",
        prefs.keyboard,
        &[
            (LayoutKeys::Familiar, "Familiar"),
            (LayoutKeys::Native, "Native"),
            (LayoutKeys::Physical, "Physical"),
            (LayoutKeys::Custom, "Custom"),
        ],
        Action::Keyboard,
    );
    let picture = match prefs.quality {
        Quality::Clarity => "Lossless text and colour at up to 60 fps.",
        Quality::Balanced => "Up to 90 fps. Moving areas sharpen when they stop.",
        Quality::Competitive => "Stronger compression for fast motion at up to 240 fps.",
        Quality::Native => "Lossless updates at up to 120 fps on a fast connection.",
    };
    let keyboard = match prefs.keyboard {
        LayoutKeys::Familiar => "Type with your layout. Ctrl sends Command outside Mac terminals.",
        LayoutKeys::Native => "Type with your layout. The Windows key sends Command.",
        LayoutKeys::Physical => "Send key presses using the Mac’s keyboard layout.",
        LayoutKeys::Custom => "Use the shortcuts you define below. Other keys use Native mode.",
    };
    let size = if prefs.actual {
        "Show pixels one to one. Drag with the middle mouse button to pan."
    } else {
        "Show the whole screen at its original aspect ratio."
    };
    settings_card(
        theme,
        vec![
            setting(theme, "Picture quality", picture, quality, width),
            Divider::Rule.build(theme, 0.0),
            setting(
                theme,
                "Bandwidth limit",
                "Lower limits can reduce the frame rate.",
                limit,
                width,
            ),
            Divider::Rule.build(theme, 0.0),
            setting(theme, "Display size", size, scale, width),
            Divider::Rule.build(theme, 0.0),
            setting(theme, "Keyboard", keyboard, keys, width),
        ],
    )
}

fn shortcuts(theme: &ArtisanTheme, viewer: &Viewer) -> Element {
    let (label, prompt, action) = match viewer.mapping {
        Mapping::Idle => (
            "Add shortcut",
            "Custom shortcuts".to_owned(),
            Action::Record,
        ),
        Mapping::Source => (
            "Cancel",
            "Press the shortcut on this computer.".into(),
            Action::StopRecording,
        ),
        Mapping::Target(source) => (
            "Cancel",
            format!("Press the shortcut to send for {}.", source.label()),
            Action::StopRecording,
        ),
    };
    let send = Rc::clone(&viewer.action);
    let mut list = Container::column()
        .padded(Space::S12)
        .spaced(Space::S8)
        .child(
            Container::row()
                .style(Style::new().align(AlignItems::CENTER))
                .child(
                    TextRole::LabelStrong
                        .text(theme, prompt)
                        .wrap(true)
                        .style(grow())
                        .build(),
                )
                .child(
                    CarvedButton::label("desktop-record", *theme, Tone::Secondary, label)
                        .on_activate(move |_| send.set(Some(action)))
                        .build(),
                )
                .build(),
        );
    for (index, &(source, target)) in viewer.settings.bindings.iter().enumerate() {
        let send = Rc::clone(&viewer.action);
        let name = source.label();
        list = list.child(
            Container::row()
                .style(Style::new().align(AlignItems::CENTER))
                .spaced(Space::S12)
                .child(TextRole::Label.text(theme, name.clone()).build())
                .child(IconSize::Md.glyph(
                    AssetId::TABLER_ARROW_RIGHT,
                    theme.colors.text_muted.to_reference_paint(),
                ))
                .child(
                    TextRole::Label
                        .text(theme, target.label())
                        .style(grow())
                        .build(),
                )
                .child(
                    CarvedButton::new(
                        format!("desktop-remove-{index}"),
                        *theme,
                        Tone::Quiet,
                        Content::Icon(Icon::Trash, format!("Remove {name}")),
                    )
                    .on_activate(move |_| send.set(Some(Action::Remove(source))))
                    .build(),
                )
                .build(),
        );
    }
    settings_card(theme, vec![list.build()])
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
