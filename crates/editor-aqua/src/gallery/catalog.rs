use super::inventory;
use crate::ui::kit::{Button, ButtonSize, ButtonTone, Divider, Space, Spaced, Surface, TextRole};
use crate::ui::theme::ArtisanTheme;
use aqua_ui::element::{Container, Element, Scroll};
use aqua_ui::style::{Length, Style};

pub(crate) fn stage(
    theme: &ArtisanTheme,
    id: &str,
    ui: &aqua::UiApp,
    top: f32,
    launcher: Option<Element>,
) -> Element {
    let viewport = ui.viewport();
    let padding = if crate::ui::form::Form::of(viewport.w, viewport.h - top).phone() {
        Space::S16
    } else {
        Space::S32
    };
    let Some(entry) = inventory::find(id) else {
        unreachable!("invariant: the gallery only activates registered entries, got {id}");
    };
    let header = Container::column()
        .spaced(Space::S4)
        .child(
            Container::row()
                .spaced(Space::S8)
                .style(Style::new().align(aqua_ui::AlignItems::CENTER))
                .child(
                    TextRole::Heading
                        .text(theme, entry.label)
                        .wrap(true)
                        .style(Style::new().min_width(Length::Px(0.0)).flex_grow(1.0))
                        .build()
                        .role(aqua_core::Role::Heading(1)),
                )
                .children(launcher)
                .build(),
        )
        .child(
            TextRole::Caption
                .text(theme, entry.detail)
                .wrap(true)
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .build(),
        )
        .build();
    let content = Container::column()
        .spaced(Space::S16)
        .style(Style::new().flex_shrink(0.0))
        .child(Container::new().style(Divider::guide(theme)).build())
        .child(specimen(theme, id, super::shimmer::motion(ui)))
        .build();
    Container::new()
        .width(Length::Pct(100.0))
        .style(crate::ui::kit::surface::frame(theme).absolute_at(
            Some(0.0),
            Some(top),
            Some(0.0),
            Some(0.0),
        ))
        .child(
            Container::column()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .padded(padding)
                .spaced(Space::S16)
                .child(header)
                .child(
                    Scroll::new()
                        .width(Length::Pct(100.0))
                        .style(
                            Style::new()
                                .axis(aqua_ui::style::Axis::Column)
                                .flex_grow(1.0)
                                .min_height(Length::Px(0.0)),
                        )
                        .child(content)
                        .build(),
                )
                .build(),
        )
        .build()
        .with_key("gallery-stage")
        .debug_selector("gallery-stage")
}

fn specimen(theme: &ArtisanTheme, id: &str, motion: Option<f64>) -> Element {
    match id {
        "design-text-roles" => text_roles(theme),
        "design-buttons" => buttons(theme),
        "design-surfaces" => surfaces(theme),
        "design-switch" => switches(theme),
        "design-segmented" => segmented(theme),
        "design-trigger" => triggers(theme),
        "design-key" => keys(theme),
        "design-link" => links(theme),
        "content-inline-code" => inline_code(theme),
        "content-chat-bubble" => chat_bubbles(theme),
        "content-shimmer" => super::shimmer::comparison(theme, motion),
        "content-progress" => progress(theme),
        _ => pending(theme),
    }
}

fn switches(theme: &ArtisanTheme) -> Element {
    let column = Container::column()
        .spaced(Space::S8)
        .child(
            crate::ui::switch::Switch::new("specimen-switch-on", *theme, true, "Notify me")
                .on_change(|_| {})
                .build(),
        )
        .child(
            crate::ui::switch::Switch::new(
                "specimen-switch-off",
                *theme,
                false,
                "Lower refresh rate",
            )
            .build(),
        )
        .child(
            crate::ui::switch::Switch::new("specimen-switch-disabled", *theme, true, "Disabled")
                .disabled(true)
                .build(),
        );
    Surface::Card.build(theme, vec![column.build()])
}

fn segmented(theme: &ArtisanTheme) -> Element {
    use crate::ui::segmented_control::{Segment, SegmentedControl};
    let control = SegmentedControl::new(
        "specimen-segmented",
        *theme,
        "Streaming",
        0usize,
        Segment::new(0, "Smooth"),
    )
    .options([Segment::new(1, "Swift")])
    .on_change(|_| {})
    .build();
    Surface::Card.build(theme, vec![control])
}

fn triggers(theme: &ArtisanTheme) -> Element {
    use crate::ui::kit::{Trigger, TriggerSize};
    let column = Container::column()
        .spaced(Space::S8)
        .child(
            Trigger::new(
                "specimen-trigger-model",
                *theme,
                TriggerSize::Md,
                "Claude Opus 5",
            )
            .detail("Anthropic")
            .on_activate(|| {})
            .build(),
        )
        .child(
            Trigger::new("specimen-trigger-open", *theme, TriggerSize::Sm, "Model")
                .detail("Open")
                .open(true)
                .on_activate(|| {})
                .build(),
        );
    Surface::Card.build(theme, vec![column.build()])
}

fn keys(theme: &ArtisanTheme) -> Element {
    use crate::ui::kit::{Key as KeyCap, KeyFace, KeySize, surface::band::Sides};
    let key = |id: &'static str, label: &'static str| {
        KeyCap::new(
            id,
            *theme,
            label,
            KeySize::Lg,
            KeyFace::Content(TextRole::Label.text(theme, label).build()),
        )
    };
    let row = Container::row()
        .spaced(Space::S8)
        .child(
            key("specimen-key-enter", "Enter").build().style(
                Sides {
                    top: 0.0,
                    right: Space::S12.px(),
                    bottom: 0.0,
                    left: Space::S12.px(),
                }
                .apply_padding(Style::new().width(Length::Auto)),
            ),
        )
        .child(
            key("specimen-key-wide", "Shift")
                .wide()
                .build()
                .style(Style::new().flex_shrink(1.0)),
        );
    Surface::Card.build(theme, vec![row.build()])
}

fn links(theme: &ArtisanTheme) -> Element {
    use crate::ui::kit::{Link, LinkTone};
    let column = Container::column()
        .spaced(Space::S8)
        .child(
            Link::new(
                "specimen-link",
                *theme,
                LinkTone::Link,
                "Open documentation",
            )
            .on_activate(|| {})
            .build(),
        )
        .child(
            Link::new("specimen-crumb", *theme, LinkTone::Crumb, "Project")
                .current(true)
                .build(),
        )
        .child(Link::new("specimen-crumb-muted", *theme, LinkTone::Crumb, "Thread").build());
    Surface::Card.build(theme, vec![column.build()])
}

fn inline_code(theme: &ArtisanTheme) -> Element {
    let runs = crate::ui::inline_code_text::inline_runs(
        "Use `ship it` to **deploy**, then *roll back* and ~~retry~~.",
    );
    let base = TextRole::Prose.style(theme);
    let spans = runs.styled_spans(&base, theme.colors.text.to_reference_text_color(), theme);
    let text = TextRole::Prose
        .text(theme, runs.text)
        .spans(spans)
        .wrap(true)
        .build();
    Surface::Card.build(theme, vec![text])
}

fn chat_bubbles(theme: &ArtisanTheme) -> Element {
    use crate::ui::chat_bubble::{ChatBubbleSegment, SegmentPosition};
    let asked = ChatBubbleSegment::new(
        *theme,
        SegmentPosition::Single,
        Container::column()
            .child(
                TextRole::Prose
                    .text(theme, "Can you check the parser?")
                    .build(),
            )
            .build(),
    )
    .build();
    let answered = ChatBubbleSegment::new(
        *theme,
        SegmentPosition::Single,
        Container::column()
            .child(
                TextRole::Prose
                    .text(
                        theme,
                        "It turns text into tokens, and the tokens keep their spans.",
                    )
                    .build(),
            )
            .build(),
    )
    .answer()
    .build();
    let column = Container::column()
        .spaced(Space::S12)
        .child(asked)
        .child(answered);
    Surface::Card.build(theme, vec![column.build()])
}

fn progress(theme: &ArtisanTheme) -> Element {
    let column = Container::column()
        .spaced(Space::S12)
        .child(crate::ui::progress::bar(theme, 34.0, 8.0))
        .child(crate::ui::progress::bar(theme, 64.0, 8.0))
        .child(crate::ui::progress::bar(theme, 91.0, 8.0));
    Surface::Card.build(theme, vec![column.build()])
}

fn pending(theme: &ArtisanTheme) -> Element {
    Surface::Callout(crate::ui::kit::Tone::Warning).build(
        theme,
        vec![
            TextRole::LabelStrong.text(theme, "Not mounted yet").build(),
            TextRole::Caption
                .text(
                    theme,
                    "The production view for this entry still needs a fixture.",
                )
                .build(),
        ],
    )
}

fn text_roles(theme: &ArtisanTheme) -> Element {
    let mut column = Container::column().spaced(Space::S8);
    for (role, sample) in [
        (TextRole::Caption, "Caption · 12 px"),
        (TextRole::Label, "Label · 14 px"),
        (TextRole::LabelStrong, "Label strong · 14 px"),
        (TextRole::Title, "Title · 14 px"),
        (TextRole::Prose, "Prose · the body of a reply"),
        (TextRole::Code, "Code · fn main() {}"),
        (TextRole::Heading, "Heading · 20 px"),
    ] {
        column = column.child(
            Container::row()
                .spaced(Space::S12)
                .style(Style::new().align(aqua_ui::AlignItems::CENTER))
                .child(
                    Container::new()
                        .style(Style::new().width(Length::Px(96.0)))
                        .child(
                            TextRole::Caption
                                .inheriting_color(theme, format!("{role:?}"))
                                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                                .build(),
                        )
                        .build(),
                )
                .child(role.text(theme, sample).wrap(true).build())
                .build(),
        );
    }
    Surface::Card.build(theme, vec![column.build()])
}

fn buttons(theme: &ArtisanTheme) -> Element {
    let mut column = Container::column().spaced(Space::S12);
    for (tone, label) in [
        (ButtonTone::Primary, "Primary"),
        (ButtonTone::Special, "Special"),
        (ButtonTone::Neutral, "Neutral"),
        (ButtonTone::Quiet, "Quiet"),
    ] {
        column = column.child(
            Container::row()
                .spaced(Space::S8)
                .style(Style::new().align(aqua_ui::AlignItems::CENTER).wrap(true))
                .child(
                    Button::text(format!("design-button-{label}"), *theme, tone, label)
                        .on_activate(|_| {})
                        .build(),
                )
                .child(
                    Button::text(
                        format!("design-button-small-{label}"),
                        *theme,
                        tone,
                        format!("{label} small"),
                    )
                    .size(ButtonSize::Sm)
                    .on_activate(|_| {})
                    .build(),
                )
                .child(
                    Button::text(
                        format!("design-button-disabled-{label}"),
                        *theme,
                        tone,
                        format!("{label} disabled"),
                    )
                    .disabled(true)
                    .build(),
                )
                .build(),
        );
    }
    Surface::Card.build(theme, vec![column.build()])
}

fn surfaces(theme: &ArtisanTheme) -> Element {
    let mut column = Container::column().spaced(Space::S8);
    for (surface, label) in [
        (Surface::Menu, "Menu"),
        (Surface::Card, "Card"),
        (Surface::Inset, "Inset"),
        (Surface::Field, "Field"),
        (Surface::Bubble, "Bubble"),
        (
            Surface::Callout(crate::ui::kit::Tone::Info),
            "Callout · info",
        ),
        (
            Surface::Callout(crate::ui::kit::Tone::Warning),
            "Callout · warning",
        ),
    ] {
        column = column.child(
            Container::column()
                .spaced(Space::S4)
                .child(
                    TextRole::Caption
                        .text(theme, label)
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .build(),
                )
                .child(surface.build(theme, vec![TextRole::Label.text(theme, label).build()]))
                .build(),
        );
    }
    Surface::Card.build(theme, vec![column.build()])
}
