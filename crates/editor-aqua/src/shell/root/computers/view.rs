use super::{Action, Computer, Connection, Destination, route};
use crate::ui::{
    carved::{
        Carve,
        button::{CarvedButton, Content, Tone},
        glyph::{Icon, glyph},
    },
    kit::{Radius, Space, Spaced, Surface, TextRole},
    page::CONTENT_MAX_WIDTH,
    theme::{ArtisanTheme, Oklch},
};
use aqua_core::{BackgroundPaint, ImageRef, Role, image::ImageFit};
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Key, Media, Scroll},
    style::{Length, Style},
};
use std::{cell::Cell, rc::Rc};

type Actions = Rc<Cell<Option<Action>>>;

const GAP: Space = Space::S16;
fn padding(width: f32) -> Space {
    if width < 430.0 {
        Space::S12
    } else {
        Space::S24
    }
}

pub(in crate::shell::root) fn body(width: f32) -> Container {
    Container::column()
        .width(Length::Pct(100.0))
        .padded(padding(width))
        .style(Style::new().max_width(Length::Px(CONTENT_MAX_WIDTH)))
}

pub(in crate::shell::root) fn frame(key: impl Into<Key>, content: Element) -> Element {
    Scroll::new()
        .preserve_offset(true)
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().column())
        .child(
            Container::row()
                .width(Length::Pct(100.0))
                .style(
                    Style::new()
                        .justify(JustifyContent::CENTER)
                        .align(AlignItems::START)
                        .flex_shrink(0.0),
                )
                .child(content)
                .build(),
        )
        .build()
        .with_key(key)
}

pub(super) fn page(
    theme: &ArtisanTheme,
    width: f32,
    cards: Vec<Element>,
    actions: &Actions,
    note: Option<&'static str>,
) -> Element {
    let manage = Rc::clone(actions);
    let header = Container::row()
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .child(
            TextRole::Heading
                .text(theme, "Computers")
                .build()
                .role(Role::Heading(1)),
        )
        .child(
            CarvedButton::new(
                "computers-manage",
                *theme,
                Tone::Secondary,
                Content::IconLabel(Icon::Gear, "Manage computers".into()),
            )
            .on_activate(move |_| manage.set(Some(Action::Manage)))
            .build(),
        )
        .build();
    let available = padding(width)
        .px()
        .mul_add(-2.0, width.min(CONTENT_MAX_WIDTH));
    let columns = if available >= 840.0 {
        3
    } else if available >= 552.0 {
        2
    } else {
        1
    };
    let mut content = body(width).spaced(Space::S24).child(header);
    if cards.is_empty() {
        content = content.child(message(
            theme,
            "Pair a computer in Manage computers to start a thread or open its desktop.",
        ));
    } else {
        content = content.child(rows(cards, columns));
        if let Some(note) = note {
            content = content.child(message(theme, note));
        }
    }
    frame("computers-grid", content.build())
}

fn message(theme: &ArtisanTheme, text: &'static str) -> Element {
    TextRole::Label
        .text(theme, text)
        .hsl_color(theme.colors.text_muted.to_reference_text_color())
        .wrap(true)
        .build()
}

fn rows(cards: Vec<Element>, columns: usize) -> Element {
    let mut grid = Container::column().spaced(GAP);
    let mut cards = cards.into_iter();
    while cards.len() > 0 {
        let mut row = Container::row().spaced(GAP);
        for _ in 0..columns {
            row = row.child(
                Container::column()
                    .width(0.0)
                    .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                    .children(cards.next())
                    .build(),
            );
        }
        grid = grid.child(row.build());
    }
    grid.build()
}

pub(super) fn card(
    theme: &ArtisanTheme,
    computer: &Computer,
    picture: Option<ImageRef>,
    actions: &Actions,
) -> Element {
    let carve = Carve::of(theme);
    let (status, tint) = match computer.connection {
        Connection::Online { path, desktop, .. } => {
            let label = if cfg!(not(target_arch = "wasm32"))
                && desktop == super::Support::MacSetupRequired
            {
                format!("{}  ·  Setup required", route(path))
            } else {
                route(path).to_owned()
            };
            (label, carve.ok)
        }
        Connection::Connecting => ("Connecting…".to_owned(), carve.warn),
        Connection::RelayDisabled => ("Relay is off".to_owned(), carve.ink_faint),
        Connection::Offline => ("Offline".to_owned(), carve.ink_faint),
    };
    let name = TextRole::Title
        .text(theme, computer.name.clone())
        .overflow(OverflowMode::EndEllipsis)
        .style(Style::new().max_width(Length::Pct(100.0)).text_wrap(false))
        .build()
        .role(Role::Heading(2));
    let label = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().align(AlignItems::CENTER))
        .spaced(Space::S4)
        .child(name)
        .child(
            Container::row()
                .spaced(Space::S6)
                .style(Style::new().align(AlignItems::CENTER))
                .child(mark(6.0, 6.0, tint))
                .child(
                    TextRole::Caption
                        .text(theme, status)
                        .hsl_color(carve.ink_dim.to_reference_text_color())
                        .build(),
                )
                .build(),
        )
        .build();
    let body = Container::column()
        .spaced(Space::S16)
        .padded(Space::S12)
        .style(Style::new().align(AlignItems::CENTER))
        .child(monitor(theme, &carve, picture))
        .child(label)
        .child(controls(theme, computer, actions))
        .build();
    Surface::Card
        .build(theme, vec![body])
        .with_key(format!("computer-{}", computer.id))
}

fn mark(width: f32, height: f32, color: Oklch) -> Element {
    Container::new()
        .width(width)
        .height(height)
        .style(
            Radius::Row
                .style()
                .background_paint(BackgroundPaint::Solid(color.to_reference_paint())),
        )
        .build()
        .aria_hidden()
}

fn monitor(theme: &ArtisanTheme, carve: &Carve, picture: Option<ImageRef>) -> Element {
    let image = picture.map_or_else(
        || glyph(Icon::Laptop, Space::S32.px(), carve.ink_dim),
        |picture| {
            Media::new(picture)
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .fit(ImageFit::Cover)
                .build()
        },
    );
    let picture = Container::new()
        .width(144.0)
        .height(81.0)
        .clip(true)
        .style(
            Radius::Field
                .style()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(image)
        .build();
    let screen = Container::new()
        .style(Radius::Field.style())
        .child(picture)
        .child(carve.outline().layer(Radius::Field.px()))
        .build();
    let bezel = Container::new()
        .padded(Space::S4)
        .style(
            Radius::Panel
                .style()
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.frame.to_reference_paint(),
                )),
        )
        .child(screen)
        .child(carve.outline().layer(Radius::Panel.px()))
        .build();
    Container::column()
        .style(Style::new().align(AlignItems::CENTER))
        .child(bezel)
        .child(
            Container::new()
                .width(16.0)
                .height(9.0)
                .style(
                    Style::new().background_paint(BackgroundPaint::Solid(
                        carve.ink_faint.to_reference_paint(),
                    )),
                )
                .build(),
        )
        .child(mark(48.0, 3.0, carve.ink_dim))
        .build()
        .aria_hidden()
}

fn controls(theme: &ArtisanTheme, computer: &Computer, actions: &Actions) -> Element {
    let id = &computer.id;
    match computer.connection {
        Connection::Online { instance, .. } => {
            let button =
                |target: Destination, label: &str, key: &str, tone: Tone, disabled: bool| {
                    let send = Rc::clone(actions);
                    let host = id.clone();
                    CarvedButton::label(format!("computer-{key}-{id}"), *theme, tone, label)
                        .disabled(disabled)
                        .on_activate(move |_| {
                            send.set(Some(Action::Open(host.clone(), instance, target)));
                        })
                        .build()
                        .aria_label(format!("{label} on {}", computer.name))
                };
            let controls = Container::row().spaced(Space::S8).child(button(
                Destination::Thread,
                "New thread",
                "thread",
                if cfg!(target_arch = "wasm32") || computer.connection.unsupported() {
                    Tone::Secondary
                } else {
                    Tone::Quiet
                },
                false,
            ));
            #[cfg(not(target_arch = "wasm32"))]
            let controls = controls.child(button(
                Destination::Desktop,
                "Remote desktop",
                "desktop",
                Tone::Secondary,
                computer.connection.unsupported(),
            ));
            controls.build()
        }
        Connection::RelayDisabled => {
            let manage = Rc::clone(actions);
            CarvedButton::new(
                format!("computer-relay-{id}"),
                *theme,
                Tone::Secondary,
                Content::IconLabel(Icon::Gear, "Relay settings".into()),
            )
            .on_activate(move |_| manage.set(Some(Action::Manage)))
            .build()
        }
        Connection::Offline | Connection::Connecting => {
            let send = Rc::clone(actions);
            let host = id.clone();
            let connecting = matches!(computer.connection, Connection::Connecting);
            CarvedButton::new(
                format!("computer-connect-{id}"),
                *theme,
                Tone::Secondary,
                Content::IconLabel(Icon::Refresh, "Connect to Forge".into()),
            )
            .disabled(connecting)
            .on_activate(move |_| send.set(Some(Action::Connect(host.clone()))))
            .build()
        }
    }
}
