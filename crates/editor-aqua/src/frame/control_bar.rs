use crate::core::Screen;
use crate::frame::sidebar::{Command, Event};
use crate::shell::duo::{Bar, Duo};
use crate::sidebar::rail::{Glyph, destination};
use crate::ui::kit::{HitArea, IconSize, Radius, Space, Spaced};
use crate::ui::theme::ArtisanTheme;
use aqua_core::Role;
use aqua_protocol::BarEdge;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;
use std::rc::Rc;

pub const CONTROL_BAR: &str = "artisan-control-bar";
const TARGET: f32 = 44.0;
const GROUP_GAP: f32 = Space::S24.px();
const CORNER: f32 = Space::S20.px();
const STATUS_INSET: f32 = Space::S12.px();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Threads,
    Home,
    New,
    Marketplace,
    Computers,
    Usage,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub daemon: bool,
    pub window_height: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPage {
    Docked,
    Shown,
    Hidden,
}

#[must_use]
pub fn controls(duo: Duo) -> (Vec<Control>, Vec<Control>) {
    let destinations = vec![
        Control::Marketplace,
        Control::Computers,
        Control::Usage,
        Control::Settings,
    ];
    match duo {
        Duo::Closed(_) => (vec![Control::Threads, Control::New], destinations),
        Duo::Book(..) => (vec![Control::New], destinations),
        Duo::Tall(..) => (Vec::new(), Vec::new()),
    }
}

#[must_use]
pub fn selected(control: Control, screen: &Screen, list: ListPage) -> bool {
    let page = match screen {
        Screen::NewThread { .. } => Some(Control::New),
        Screen::Marketplace => Some(Control::Marketplace),
        Screen::Computers | Screen::RemoteDesktop { .. } => Some(Control::Computers),
        Screen::Usage => Some(Control::Usage),
        Screen::Settings(_) => Some(Control::Settings),
        Screen::Home => Some(Control::Home),
        Screen::Thread { .. } => None,
    };
    match (screen, list) {
        (Screen::Settings(_), _) | (_, ListPage::Docked | ListPage::Hidden) => {
            page == Some(control)
        }
        (_, ListPage::Shown) => control == Control::Threads,
    }
}

impl Control {
    const fn label(self) -> &'static str {
        match self {
            Self::Threads => "Threads",
            Self::Home => "Home",
            Self::New => "New thread",
            Self::Marketplace => "Marketplace",
            Self::Computers => "Computers",
            Self::Usage => "Usage",
            Self::Settings => "Settings",
        }
    }

    const fn event(self, screen: &Screen) -> Event {
        match self {
            Self::Threads => match screen {
                Screen::Settings(_) => Event::Navigate(Command::Threads),
                Screen::Home
                | Screen::NewThread { .. }
                | Screen::Thread { .. }
                | Screen::Marketplace
                | Screen::Computers
                | Screen::RemoteDesktop { .. }
                | Screen::Usage => Event::Toggle,
            },
            Self::New | Self::Home => Event::Navigate(Command::New),
            Self::Marketplace => Event::Navigate(Command::Marketplace),
            Self::Computers => Event::Navigate(Command::Computers),
            Self::Usage => Event::Navigate(Command::Usage),
            Self::Settings => Event::Navigate(Command::Settings),
        }
    }

    fn glyph(self, theme: &ArtisanTheme, selected: bool) -> Element {
        let color = if selected {
            theme.colors.text
        } else {
            theme.colors.text_muted
        };
        let edge = IconSize::Lg.px();
        match self {
            Self::Threads => {
                IconSize::Lg.glyph(AssetId::TABLER_LIST_DETAILS, color.to_reference_paint())
            }
            Self::Settings => {
                IconSize::Lg.glyph(AssetId::TABLER_SETTINGS, color.to_reference_paint())
            }
            Self::Home => destination(Glyph::Home, color.to_reference_paint(), edge),
            Self::New => destination(Glyph::Pen, color.to_reference_paint(), edge),
            Self::Marketplace => destination(Glyph::Bag, color.to_reference_paint(), edge),
            Self::Computers => destination(Glyph::Laptop, color.to_reference_paint(), edge),
            Self::Usage => destination(Glyph::Bars, color.to_reference_paint(), edge),
        }
    }
}

fn button(
    theme: &ArtisanTheme,
    control: Control,
    screen: &Screen,
    list: ListPage,
    emit: &Rc<dyn Fn(Event)>,
) -> Element {
    let emit = Rc::clone(emit);
    let event = control.event(screen);
    let selected = selected(control, screen, list);
    let mut face = Style::new()
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER);
    if selected {
        face = face.background_paint(aqua_core::BackgroundPaint::Solid(
            theme.colors.text.fade(0.1).to_reference_paint(),
        ));
    }
    let glyph = Container::new()
        .width(TARGET)
        .height(TARGET)
        .radius(Radius::Field.px())
        .style(face)
        .child(control.glyph(theme, selected))
        .build();
    Container::new()
        .width(TARGET)
        .height(TARGET)
        .style(Style::new().flex_shrink(0.0))
        .child(
            HitArea::new(
                format!("artisan-control-{control:?}"),
                theme,
                Role::Button,
                control.label(),
            )
            .child(glyph)
            .on_activate(move || emit(event.clone()))
            .build()
            .aria_selected(selected),
        )
        .build()
}

#[must_use]
pub fn group_height(count: usize) -> f32 {
    let count =
        u16::try_from(count).expect("invariant: the control bar holds a handful of controls");
    let count = f32::from(count);
    count.mul_add(TARGET, (count - 1.0).max(0.0) * Space::S4.px())
}

#[must_use]
pub fn fitting(duo: Duo, height: f32) -> (Vec<Control>, Vec<Control>) {
    let (actions, destinations) = controls(duo);
    let needed = group_height(actions.len()) + GROUP_GAP + group_height(destinations.len());
    if needed <= height {
        (actions, destinations)
    } else {
        (actions, Vec::new())
    }
}

#[must_use]
pub(crate) fn view(
    theme: &ArtisanTheme,
    duo: Duo,
    bar: Bar,
    place: Place,
    screen: &Screen,
    list: ListPage,
    emit: &Rc<dyn Fn(Event)>,
) -> Element {
    let top = bar.clear.start.max(CORNER);
    let bottom = place.bottom.max(place.window_height - bar.clear.end);
    let (actions, destinations) = fitting(duo, place.window_height - top - bottom);
    let group = |items: Vec<Control>| {
        Container::column()
            .spaced(Space::S4)
            .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
            .children(
                items
                    .into_iter()
                    .filter(|item| !(place.daemon && *item == Control::Computers))
                    .map(|item| {
                        if place.daemon && item == Control::New {
                            Control::Home
                        } else {
                            item
                        }
                    })
                    .map(|item| button(theme, item, screen, list, emit)),
            )
            .build()
    };
    let (left, right) = match bar.edge {
        BarEdge::Left => (Some(STATUS_INSET), None),
        BarEdge::Right => (None, Some(STATUS_INSET)),
    };
    Container::column()
        .width(bar.width - STATUS_INSET)
        .style(
            Style::new()
                .absolute_at(left, Some(top), right, Some(bottom))
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN)
                .min_height(Length::Px(0.0)),
        )
        .child(group(actions))
        .child(group(destinations))
        .build()
        .debug_selector(CONTROL_BAR)
}
