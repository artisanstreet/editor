use super::{
    Action, Viewer,
    viewing::{Menu, Shortcuts, Viewing},
    viewport::Zoom,
    words::{self, Hold},
};
use crate::ui::{
    carved::{
        glyph::Icon,
        menu::{ActionMenu, Entry, MenuItem},
    },
    theme::ArtisanTheme,
};
use artisan_api::desktop::shared::{
    Capability, ControlCommand, DisplayId, HostPlatform, ParticipantId, Role,
};
use editor_core::desktop::Link;
use std::rc::Rc;

const CONTROL: u16 = 0xe0;
const ALT: u16 = 0xe2;
const META: u16 = 0xe3;
const TAB: u16 = 0x2b;
const SPACE: u16 = 0x2c;
const ESCAPE: u16 = 0x29;
const UP: u16 = 0x52;
const PRINT_SCREEN: u16 = 0x46;
const STEP: f32 = 1.25;

pub(super) const fn anchor(menu: Menu) -> &'static str {
    match menu {
        Menu::Displays => "desktop-menu-displays",
        Menu::People => "desktop-menu-people",
        Menu::Keys => "desktop-menu-keys",
        Menu::More => "desktop-menu-more",
    }
}

#[expect(
    clippy::large_types_passed_by_value,
    reason = "the menu stores this theme copy and paints from it when built"
)]
pub(super) fn build(
    menu: Menu,
    viewing: &Viewing,
    viewer: &Viewer,
    theme: ArtisanTheme,
) -> ActionMenu<Action> {
    let entries = match menu {
        Menu::Displays => displays(viewing),
        Menu::People => people(viewing),
        Menu::Keys => keys(viewing),
        Menu::More => more(viewing),
    };
    let action = Rc::clone(&viewer.action);
    let closed = Rc::clone(&viewer.closed);
    ActionMenu::new(
        theme,
        entries,
        move |picked| action.set(Some(picked)),
        move || closed.set(true),
    )
}

fn item(action: Action, label: impl Into<String>, icon: Icon) -> Entry<Action> {
    Entry::Item(MenuItem::new(action, label, icon))
}

fn chosen(
    action: Action,
    label: impl Into<String>,
    selected: bool,
    otherwise: Icon,
) -> Entry<Action> {
    item(
        action,
        label,
        if selected { Icon::Check } else { otherwise },
    )
}

fn displays(viewing: &Viewing) -> Vec<Entry<Action>> {
    let shown: Option<DisplayId> = viewing.display().map(|display| display.id);
    let Some(displays) = &viewing.displays else {
        return vec![Entry::Note(
            "The computer hasn’t listed its displays.".into(),
        )];
    };
    displays
        .all()
        .iter()
        .flat_map(|display| {
            let (width, height) = (display.pixels.width, display.pixels.height);
            let main = if display.id == displays.primary().id {
                ", main display"
            } else {
                ""
            };
            [
                chosen(
                    Action::Show(display.id),
                    display.name.clone(),
                    shown == Some(display.id),
                    Icon::Laptop,
                ),
                Entry::Note(format!("{width} × {height}{main}")),
            ]
        })
        .collect()
}

fn people(viewing: &Viewing) -> Vec<Entry<Action>> {
    let roster = viewing.roster();
    let hold = Hold::of(roster);
    let mut entries = roster
        .participants
        .iter()
        .map(|participant| {
            let named = words::name(roster, participant);
            let controls = match hold {
                Hold::You => participant.id == roster.you,
                Hold::Agent(id) | Hold::Person(id) => participant.id == id,
                Hold::Free | Hold::AtTheComputer => false,
            };
            Entry::Note(if controls {
                format!("{named}, in control")
            } else if roster.asking.contains(&participant.id) {
                format!("{named}, asking for control")
            } else {
                named
            })
        })
        .collect::<Vec<_>>();
    if hold == Hold::AtTheComputer {
        entries.push(Entry::Note("Someone is using the computer itself.".into()));
    }
    let actions = commands(viewing, hold);
    if !actions.is_empty() {
        entries.push(Entry::Separator);
        entries.extend(actions);
    }
    entries
}

fn commands(viewing: &Viewing, hold: Hold) -> Vec<Entry<Action>> {
    let roster = viewing.roster();
    if !viewing.stage().controllable() {
        return vec![Entry::Note(
            "This screen can be seen but not controlled.".into(),
        )];
    }
    let take = || {
        item(
            Action::Control(ControlCommand::Take),
            "Take control",
            Icon::Key,
        )
    };
    match hold {
        Hold::Free | Hold::AtTheComputer | Hold::Agent(_) => vec![take()],
        Hold::Person(_) if roster.asking.contains(&roster.you) => vec![
            item(
                Action::Control(ControlCommand::Release),
                "Stop asking",
                Icon::Close,
            ),
            take(),
        ],
        Hold::Person(_) => vec![
            item(
                Action::Control(ControlCommand::Request),
                "Ask for control",
                Icon::Messages,
            ),
            take(),
        ],
        Hold::You => {
            let give = |id: ParticipantId, label: String| {
                item(
                    Action::Control(ControlCommand::Give { to: id }),
                    label,
                    Icon::Exchange,
                )
            };
            let mut entries = roster
                .participants
                .iter()
                .filter(|participant| participant.id != roster.you)
                .filter(|participant| {
                    participant.role == Role::Person || viewing.stage().open_to_agents()
                })
                .map(|participant| {
                    give(
                        participant.id,
                        format!("Give control to {}", participant.name),
                    )
                })
                .collect::<Vec<_>>();
            entries.push(item(
                Action::Control(ControlCommand::Release),
                "Release control",
                Icon::Close,
            ));
            entries
        }
    }
}

fn keys(viewing: &Viewing) -> Vec<Entry<Action>> {
    let press = |usages: &'static [u16], label: &str| {
        item(Action::Combination(usages), label, Icon::Terminal)
    };
    let mut entries = Vec::new();
    if viewing.can(Capability::SecureAttention) {
        entries.push(item(
            Action::SecureAttention,
            "Ctrl + Alt + Del",
            Icon::ShieldLock,
        ));
    }
    let platform = match &viewing.link {
        Link::Shared(host) => host.platform,
        Link::Legacy => HostPlatform::Macos,
    };
    entries.extend(match platform {
        HostPlatform::Windows => vec![
            press(&[META], "Windows key"),
            press(&[ALT, TAB], "Alt + Tab"),
            press(&[META, TAB], "Task View"),
            press(&[PRINT_SCREEN], "Print Screen"),
        ],
        HostPlatform::Macos => vec![
            press(&[META, TAB], "Command + Tab"),
            press(&[META, SPACE], "Spotlight"),
            press(&[CONTROL, UP], "Mission Control"),
            press(&[META, ALT, ESCAPE], "Force Quit"),
        ],
        HostPlatform::Linux => vec![
            press(&[META], "Super key"),
            press(&[ALT, TAB], "Alt + Tab"),
            press(&[PRINT_SCREEN], "Print Screen"),
        ],
    });
    entries.push(press(&[ESCAPE], "Escape"));
    entries.push(Entry::Separator);
    entries.push(item(
        Action::Typing(viewing.typing.is_none()),
        if viewing.typing.is_some() {
            "Hide keyboard"
        } else {
            "On-screen keyboard"
        },
        Icon::Pencil,
    ));
    if cfg!(not(target_os = "ios")) {
        let there = viewing.shortcuts == Shortcuts::There;
        entries.push(chosen(
            Action::Shortcuts(if there {
                Shortcuts::Here
            } else {
                Shortcuts::There
            }),
            "Send system shortcuts",
            there,
            Icon::Close,
        ));
    }
    entries
}

fn more(viewing: &Viewing) -> Vec<Entry<Action>> {
    let zoom = viewing.viewport.zoom;
    let mut entries = vec![
        chosen(
            Action::Zoom(Zoom::Fit),
            "Fit to window",
            zoom == Zoom::Fit,
            Icon::Photo,
        ),
        chosen(
            Action::Zoom(Zoom::Actual),
            "Actual size",
            zoom == Zoom::Actual,
            Icon::Photo,
        ),
        item(Action::Magnify(STEP), "Zoom in", Icon::ZoomIn),
        item(Action::Magnify(STEP.recip()), "Zoom out", Icon::ZoomOut),
    ];
    if cfg!(not(target_os = "ios")) {
        entries.push(item(
            Action::Fullscreen(!viewing.full),
            if viewing.full {
                "Leave full screen"
            } else {
                "Full screen"
            },
            Icon::Eye,
        ));
    }
    if viewing.can(Capability::ClipboardText) {
        entries.push(Entry::Separator);
        entries.push(item(Action::Fetch, "Get clipboard", Icon::Download));
        entries.push(item(Action::Send, "Send clipboard", Icon::Copy));
    }
    entries.push(Entry::Separator);
    entries.push(item(Action::Settings, "Settings", Icon::Gear));
    if let Link::Shared(host) = &viewing.link
        && let Some(words) = words::upkeep(host.upkeep)
    {
        entries.push(Entry::Note(words.into()));
    }
    entries
}
