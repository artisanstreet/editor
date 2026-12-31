#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "this module is the Settings layout layer; its geometry is the carved prototype's, which has no kit tokens"
)]

use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element},
    style::{Length, Style},
};
use editor_ui::kit::bare_button;

use editor_core::Problem;
use editor_ui::{
    carved::{
        Carve, RADIUS_MD, RADIUS_SM, Type,
        button::{CarvedButton, Content, Tone as CarvedTone},
        face::{bevel, outline_layer},
        glyph::Icon,
    },
    form::Form,
    kit::{
        ButtonTone, ProblemNotice, Space, Spaced, Surface, TextRole, Tone, live,
        surface::{Depth, tint},
    },
    theme::ArtisanTheme,
};

pub(crate) const CONTROL_WIDTH: f32 = 148.0;
pub(crate) const COMPACT_CONTROL_WIDTH: f32 = 96.0;
#[cfg(not(target_arch = "wasm32"))]
const INPUT_WIDTH: f32 = 200.0;
const ROW_HEIGHT: f32 = 64.0;
pub(crate) use editor_ui::carved::tokens::{DESC, LABEL};
use editor_ui::carved::tokens::{META, PAGE_PAD_X, ROW_PAD_X as PAD_X, SECTION_TITLE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ink {
    Plain,
    Muted,
    Success,
    Danger,
}

fn ink_color(theme: &ArtisanTheme, ink: Ink) -> editor_ui::theme::Oklch {
    let carve = Carve::of(theme);
    match ink {
        Ink::Plain => carve.ink,
        Ink::Muted => carve.ink_dim,
        Ink::Success => carve.ok,
        Ink::Danger => carve.err,
    }
}

fn styled(theme: &ArtisanTheme, role: TextRole, ink: Ink, value: String, wraps: bool) -> Element {
    let color = ink_color(theme, ink);
    role.text(theme, value)
        .hsl_color(color.to_reference_text_color())
        .wrap(wraps)
        .build()
}

pub fn text(theme: &ArtisanTheme, role: TextRole, ink: Ink, value: impl Into<String>) -> Element {
    styled(theme, role, ink, value.into(), true)
}

pub(crate) fn line(
    theme: &ArtisanTheme,
    role: TextRole,
    ink: Ink,
    value: impl Into<String>,
) -> Element {
    styled(theme, role, ink, value.into(), false)
}

pub(crate) fn typed(
    theme: &ArtisanTheme,
    kind: Type,
    ink: Ink,
    value: impl Into<String>,
) -> Element {
    kind.text(theme, ink_color(theme, ink), value.into())
        .wrap(true)
        .build()
}

pub fn label(theme: &ArtisanTheme, value: impl Into<String>) -> Element {
    LABEL
        .text(theme, ink_color(theme, Ink::Plain), value.into())
        .wrap(theme.form == Form::Narrow)
        .build()
}

pub fn desc(theme: &ArtisanTheme, value: impl Into<String>) -> Element {
    Container::new()
        .style(Style::new().max_width(Length::Px(560.0)))
        .child(typed(theme, DESC, Ink::Muted, value))
        .build()
}

fn meta(theme: &ArtisanTheme, value: impl Into<String>) -> Element {
    META.text(theme, ink_color(theme, Ink::Muted), value.into())
        .wrap(false)
        .build()
}

pub(crate) fn column() -> Container {
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().gap(28.0))
}

const PHONE_PAD_X: f32 = 10.0;
const LINK_PAD: f32 = 6.0;
const PROMPT_WINDOW: f32 = 440.0;
const PAGE_WIDTH: f32 = 2.0f32.mul_add(PAGE_PAD_X, 880.0);

pub const PROMPT_EDGE_TOP: &str = "global-prompt-edge-top";
pub const PROMPT_EDGE_BOTTOM: &str = "global-prompt-edge-bottom";

pub(crate) fn prompt_body(
    theme: &ArtisanTheme,
    above: Element,
    editor: Element,
    edges: &editor_ui::scroll_edge::ScrollEdges,
) -> Element {
    use editor_ui::scroll_edge::Edge;
    let carve = Carve::of(theme);
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().gap(12.0).padding_insets(aqua_core::Insets {
            left: PAD_X,
            right: PAD_X,
            top: 16.0,
            bottom: 16.0,
        }))
        .style(Style::new().flex_grow(1.0))
        .child(above)
        .child(
            Container::column()
                .width(Length::Pct(100.0))
                .style(
                    Depth::Recessed
                        .style(theme, carve.well)
                        .flex_grow(1.0)
                        .min_height(Length::Px(160.0))
                        .radius(Length::Px(RADIUS_MD))
                        .shadows(carve.inset()),
                )
                .clip(true)
                .child(editor)
                .child(edges.band(PROMPT_EDGE_TOP, Edge::Top, carve.well))
                .child(edges.band(PROMPT_EDGE_BOTTOM, Edge::Bottom, carve.well))
                .child(outline_layer(&carve, RADIUS_MD))
                .build(),
        )
        .build()
}

pub fn inline(gap: f32) -> Container {
    Container::new().style(Style::new().gap(gap).align(AlignItems::CENTER))
}

pub(crate) fn page_body(theme: &ArtisanTheme) -> Container {
    let pad = if theme.form == Form::Narrow {
        PHONE_PAD_X
    } else {
        PAGE_PAD_X
    };
    Container::column().width(Length::Pct(100.0)).style(
        Style::new()
            .max_width(Length::Px(PAGE_WIDTH))
            .padding_insets(aqua_core::Insets {
                left: pad,
                right: pad,
                top: if theme.form.phone() { 18.0 } else { 28.0 },
                bottom: 40.0,
            }),
    )
}

pub fn stack(space: Space) -> Container {
    Container::column().spaced(space)
}

pub fn actions() -> Container {
    Container::new().style(
        Style::new()
            .gap(8.0)
            .align(AlignItems::CENTER)
            .justify(JustifyContent::END)
            .flex_shrink(0.0),
    )
}

pub(crate) fn halves(gap: f32, left: Element, right: Element) -> Element {
    let half = |side: Element| {
        side.style(
            Style::new()
                .width(Length::Pct(50.0))
                .min_width(Length::Px(0.0))
                .flex_shrink(1.0),
        )
    };
    inline(gap)
        .width(Length::Pct(100.0))
        .child(half(left))
        .child(half(right))
        .build()
}

pub(crate) fn footer(start: Option<Element>, end: Element) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .gap(8.0)
                .align(AlignItems::CENTER)
                .justify(if start.is_some() {
                    JustifyContent::SPACE_BETWEEN
                } else {
                    JustifyContent::END
                }),
        )
        .children(start)
        .child(end)
        .build()
}

pub(crate) fn fixed(child: Element) -> Element {
    fixed_to(CONTROL_WIDTH, child)
}

pub(crate) fn fixed_to(width: f32, child: Element) -> Element {
    Container::new()
        .width(width)
        .style(Style::new().flex_shrink(0.0))
        .child(child)
        .build()
}

const fn carved_tone(tone: ButtonTone) -> CarvedTone {
    match tone {
        ButtonTone::Primary | ButtonTone::Special => CarvedTone::Horizon,
        ButtonTone::Neutral => CarvedTone::Secondary,
        ButtonTone::Quiet => CarvedTone::Quiet,
    }
}

pub fn button(
    theme: &ArtisanTheme,
    id: impl Into<String>,
    label: impl Into<String>,
    tone: ButtonTone,
    disabled: bool,
    on_activate: impl Fn() + 'static,
) -> Element {
    CarvedButton::label(id.into(), *theme, carved_tone(tone), label)
        .disabled(disabled)
        .on_activate(move |_| on_activate())
        .build()
}

pub(crate) fn sized_button(
    theme: &ArtisanTheme,
    id: impl Into<String>,
    label: &str,
    width: f32,
    on_activate: impl Fn() + 'static,
) -> Element {
    CarvedButton::label(id.into(), *theme, CarvedTone::Secondary, label)
        .width(width)
        .on_activate(move |_| on_activate())
        .build()
}

pub fn carved(
    theme: &ArtisanTheme,
    id: impl Into<String>,
    tone: CarvedTone,
    content: Content,
    disabled: bool,
    on_activate: impl Fn() + 'static,
) -> Element {
    CarvedButton::new(id.into(), *theme, tone, content)
        .disabled(disabled)
        .on_activate(move |_| on_activate())
        .build()
}

pub(crate) fn gear(
    theme: &ArtisanTheme,
    id: impl Into<String>,
    name: impl Into<String>,
    expanded: bool,
    on_activate: impl Fn() + 'static,
) -> Element {
    let open = std::rc::Rc::new(on_activate);
    let arrows = std::rc::Rc::clone(&open);
    editor_ui::menu_keys::trigger(
        carved(
            theme,
            id,
            CarvedTone::Secondary,
            Content::Icon(Icon::Gear, name.into()),
            false,
            move || open(),
        ),
        expanded,
        move || arrows(),
    )
}

pub(crate) fn section(
    theme: &ArtisanTheme,
    title: &str,
    action: Option<Element>,
    body: Element,
) -> Element {
    section_box(theme, title, action, body).build()
}

pub(crate) fn filled_section(theme: &ArtisanTheme, title: &str, body: Element) -> Element {
    section_box(theme, title, None, body)
        .style(Style::new().flex_grow(1.0))
        .build()
}

fn section_box(
    theme: &ArtisanTheme,
    title: &str,
    action: Option<Element>,
    body: Element,
) -> Container {
    headed_box(
        heading_text(theme, Ink::Plain, title).role(aqua_core::Role::Heading(2)),
        action,
        body,
    )
}

fn heading_text(theme: &ArtisanTheme, ink: Ink, title: &str) -> Element {
    SECTION_TITLE
        .text(theme, ink_color(theme, ink), title.to_owned())
        .wrap(false)
        .build()
}

pub(crate) fn headed_section(heading: Element, action: Option<Element>, body: Element) -> Element {
    headed_box(heading, action, body).build()
}

pub(crate) fn found_heading(
    theme: &ArtisanTheme,
    page: &str,
    title: Option<&str>,
    open: impl Fn() + 'static,
) -> Element {
    let name = format!("Open {page}");
    let page_ink = if title.is_some() {
        Ink::Muted
    } else {
        Ink::Plain
    };
    let opener = live::track(
        bare_button()
            .height(24.0)
            .radius(RADIUS_SM)
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .margin_insets(aqua_core::Insets {
                        left: -LINK_PAD,
                        right: -LINK_PAD,
                        top: 0.0,
                        bottom: 0.0,
                    })
                    .padding_insets(aqua_core::Insets {
                        left: LINK_PAD,
                        right: LINK_PAD,
                        top: 0.0,
                        bottom: 0.0,
                    }),
            )
            .child(live::layer(theme, RADIUS_SM, false))
            .child(heading_text(theme, page_ink, page))
            .on_activate(open)
            .build()
            .with_key(format!("settings-search-open-{page}-{title:?}"))
            .role(aqua_core::Role::Button)
            .aria_label(name)
            .cursor(aqua_core::CursorIcon::Pointer)
            .focus_visible_style(editor_ui::carved::button::focus(theme)),
    );
    inline(8.0)
        .child(opener)
        .children(title.map(|_| heading_text(theme, Ink::Muted, "›")))
        .children(
            title.map(|title| {
                heading_text(theme, Ink::Plain, title).role(aqua_core::Role::Heading(2))
            }),
        )
        .build()
}

fn headed_box(heading: Element, action: Option<Element>, body: Element) -> Container {
    let head = Container::new()
        .style(
            Style::new()
                .gap(12.0)
                .padding_insets(aqua_core::Insets {
                    left: 2.0,
                    right: 2.0,
                    top: 0.0,
                    bottom: 0.0,
                })
                .align(AlignItems::END)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .child(heading)
        .children(action);
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().gap(10.0).flex_shrink(0.0))
        .child(head.build())
        .child(body)
}

pub(crate) fn prompt_window(card: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .height(PROMPT_WINDOW)
        .child(card)
        .build()
}

pub(crate) fn bare_section(body: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().flex_shrink(0.0))
        .child(body)
        .build()
}

pub fn card(theme: &ArtisanTheme, blocks: Vec<Element>) -> Element {
    card_box(theme, blocks).build()
}

pub(crate) fn centered_card(theme: &ArtisanTheme, body: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().align(AlignItems::CENTER))
        .child(
            card_box(theme, vec![body])
                .style(Style::new().max_width(Length::Px(440.0)))
                .build(),
        )
        .build()
}

pub(crate) fn filled_card(theme: &ArtisanTheme, body: Element, footer: Element) -> Element {
    card_box(theme, vec![body, footer])
        .style(Style::new().flex_grow(1.0))
        .build()
}

pub(crate) fn ruled(theme: &ArtisanTheme, block: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .child(block)
        .child(bevel(&Carve::of(theme)))
        .build()
}

fn card_box(theme: &ArtisanTheme, blocks: Vec<Element>) -> Container {
    let carve = Carve::of(theme);
    let rows = blocks.into_iter().enumerate().map(|(index, block)| {
        if index == 0 {
            block
        } else {
            ruled(theme, block)
        }
    });
    Container::column()
        .width(Length::Pct(100.0))
        .style(
            Depth::Raised
                .style(theme, carve.card)
                .radius(Length::Px(RADIUS_MD))
                .shadows(carve.rest())
                .flex_shrink(0.0),
        )
        .child(outline_layer(&carve, RADIUS_MD))
        .children(rows)
}

pub fn row(
    theme: &ArtisanTheme,
    title: impl Into<String>,
    description: impl Into<String>,
    control: Option<Element>,
) -> Element {
    let description = description.into();
    let text = if description.is_empty() {
        label(theme, title)
    } else {
        stack_gap(3.0)
            .child(label(theme, title))
            .child(desc(theme, description.clone()))
            .build()
    };
    row_of(theme, text, control, !description.is_empty())
}

pub(crate) enum Value {
    Empty,
    Loading,
    Text(String),
    Shown(Element),
}

impl Value {
    pub(crate) fn text(value: &str) -> Self {
        Self::Text(value.to_owned())
    }

    fn build(self, theme: &ArtisanTheme) -> Option<Element> {
        match self {
            Self::Empty => None,
            Self::Loading => Some(
                Container::new()
                    .width(72.0)
                    .height(8.0)
                    .style(
                        Style::new()
                            .flex_shrink(0.0)
                            .radius(Length::Px(4.0))
                            .background(Carve::of(theme).ink.with_alpha(0.08).to_paint()),
                    )
                    .build()
                    .aria_label("Loading"),
            ),
            Self::Text(value) => Some(
                LABEL
                    .text(theme, ink_color(theme, Ink::Muted), value)
                    .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                    .style(Style::new().min_width(Length::Px(0.0)).flex_shrink(1.0))
                    .build(),
            ),
            Self::Shown(element) => Some(element),
        }
    }
}

pub(crate) fn value_row(
    theme: &ArtisanTheme,
    title: &str,
    value: Value,
    control: Option<Element>,
) -> Element {
    value_row_inset(theme, PAD_X, title, value, control)
}

fn value_row_inset(
    theme: &ArtisanTheme,
    inset: f32,
    title: &str,
    value: Value,
    control: Option<Element>,
) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .height(ROW_HEIGHT)
        .style(
            Style::new()
                .gap(24.0)
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN)
                .flex_shrink(0.0)
                .padding_insets(aqua_core::Insets {
                    left: inset,
                    right: inset,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(
            LABEL
                .text(theme, ink_color(theme, Ink::Plain), title.to_owned())
                .wrap(false)
                .build(),
        )
        .child(
            Container::new()
                .style(
                    Style::new()
                        .gap(16.0)
                        .flex_grow(1.0)
                        .min_width(Length::Px(0.0))
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::END),
                )
                .children(value.build(theme))
                .children(control)
                .build(),
        )
        .build()
}

const LIST_ROWS: f32 = 5.5;

pub const LIST: &str = "settings-dialog-list";
pub const LIST_EDGE_TOP: &str = "settings-dialog-list-edge-top";
pub const LIST_EDGE_BOTTOM: &str = "settings-dialog-list-edge-bottom";

#[must_use]
pub fn list_edge_color(theme: &ArtisanTheme) -> editor_ui::theme::Oklch {
    editor_ui::chrome::card::Surfaces::of(theme).inner
}

pub(crate) struct Entry {
    pub(crate) title: String,
    pub(crate) value: Value,
    pub(crate) control: Option<Element>,
}

pub(crate) fn list(
    theme: &ArtisanTheme,
    edges: &editor_ui::scroll_edge::ScrollEdges,
    entries: Vec<Entry>,
) -> Element {
    use editor_ui::scroll_edge::Edge;
    let rows = entries.into_iter().enumerate().map(|(index, entry)| {
        let row = value_row_inset(theme, 0.0, &entry.title, entry.value, entry.control);
        if index == 0 { row } else { ruled(theme, row) }
    });
    let color = list_edge_color(theme);
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().flex_shrink(0.0))
        .child(
            aqua_ui::element::Scroll::new()
                .preserve_offset(true)
                .width(Length::Pct(100.0))
                .style(
                    Style::new()
                        .axis(aqua_ui::style::Axis::Column)
                        .max_height(Length::Px(LIST_ROWS * ROW_HEIGHT)),
                )
                .children(rows)
                .build()
                .with_key(LIST),
        )
        .child(edges.band(LIST_EDGE_TOP, Edge::Top, color))
        .child(edges.band(LIST_EDGE_BOTTOM, Edge::Bottom, color))
        .build()
}

pub(crate) fn centered(child: Element) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .style(Style::new().justify(JustifyContent::CENTER))
        .child(child)
        .build()
}

pub(crate) fn stack_gap(pixels: f32) -> Container {
    Container::column().style(Style::new().gap(pixels).min_width(Length::Px(0.0)))
}

pub(crate) fn row_of(
    theme: &ArtisanTheme,
    text: Element,
    control: Option<Element>,
    auto: bool,
) -> Element {
    let narrow = theme.form == Form::Narrow;
    let vertical = if auto {
        16.0
    } else if narrow {
        12.0
    } else {
        0.0
    };
    let mut row = Container::new().width(Length::Pct(100.0)).style(
        Style::new()
            .wrap(narrow)
            .column_gap(if narrow { 12.0 } else { 24.0 })
            .row_gap(8.0)
            .align(AlignItems::CENTER)
            .justify(JustifyContent::SPACE_BETWEEN)
            .padding_insets(aqua_core::Insets::hv(PAD_X, vertical)),
    );
    if !auto {
        row = row.style(Style::new().min_height(Length::Px(ROW_HEIGHT)));
    }
    let mut label = Style::new().flex_shrink(1.0).min_width(Length::Px(0.0));
    if narrow && !auto && control.is_some() {
        label = label.max_width(Length::Pct(66.0));
    }
    row.child(Container::new().style(label).child(text).build())
        .children(control.map(|control| {
            Container::new()
                .style(
                    Style::new()
                        .gap(8.0)
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::END)
                        .flex_grow(if narrow { 1.0 } else { 0.0 })
                        .flex_shrink(0.0),
                )
                .child(control)
                .build()
        }))
        .build()
}

pub fn block(content: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().padding_insets(aqua_core::Insets {
            left: PAD_X,
            right: PAD_X,
            top: 16.0,
            bottom: 16.0,
        }))
        .child(content)
        .build()
}

pub(crate) fn note(theme: &ArtisanTheme, value: &str) -> Element {
    row_of(theme, desc(theme, value), None, false)
}

pub fn problem(
    theme: &ArtisanTheme,
    key: impl Into<aqua_ui::element::Key>,
    problem: &Problem,
) -> ProblemNotice {
    ProblemNotice::new(key, *theme, problem)
}

pub(crate) fn callout(theme: &ArtisanTheme, tone: Tone, value: impl Into<String>) -> Element {
    let words = TextRole::Label
        .text(theme, value.into())
        .hsl_color(tint(theme, tone).to_reference_text_color())
        .wrap(true)
        .build();
    Surface::Callout(tone).build(theme, vec![words])
}

pub(crate) fn otp(theme: &ArtisanTheme, code: &str, name: &str) -> Element {
    const DIGIT: Type = Type::mono(20.0, 24.0, 500);
    let carve = Carve::of(theme);
    let width = if code.len() > 9 { 25.0 } else { 38.0 };
    let cells = code.chars().map(|character| {
        let text = DIGIT.text(theme, carve.ink, character.to_string()).build();
        let cell = Container::new().height(44.0);
        if character == '-' {
            cell.width(12.0)
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER),
                )
                .child(text)
                .build()
        } else {
            cell.width(width)
                .style(
                    editor_ui::carved::well::sunken(&carve, RADIUS_MD)
                        .min_width(Length::Px(0.0))
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER),
                )
                .child(text)
                .child(outline_layer(&carve, RADIUS_MD))
                .build()
        }
    });
    inline(4.0)
        .style(Style::new().justify(JustifyContent::CENTER))
        .children(cells)
        .build()
        .aria_label(format!("{name} {code}"))
}

pub(crate) fn input(theme: &ArtisanTheme, field: Element) -> Element {
    let carve = Carve::of(theme);
    Container::new()
        .height(36.0)
        .style(
            editor_ui::carved::well::sunken(&carve, RADIUS_MD)
                .flex_grow(1.0)
                .min_width(Length::Px(0.0))
                .align(AlignItems::CENTER)
                .padding_insets(aqua_core::Insets {
                    left: 6.0,
                    right: 6.0,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(
            Container::column()
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .child(field)
                .build(),
        )
        .child(outline_layer(&carve, RADIUS_MD))
        .build()
}

pub(crate) fn text_area(theme: &ArtisanTheme, field: Element) -> Element {
    let carve = Carve::of(theme);
    Container::new()
        .height(180.0)
        .style(
            editor_ui::carved::well::sunken(&carve, RADIUS_MD)
                .flex_grow(1.0)
                .min_width(Length::Px(0.0))
                .padding_insets(aqua_core::Insets {
                    left: 6.0,
                    right: 6.0,
                    top: 6.0,
                    bottom: 6.0,
                }),
        )
        .child(
            Container::column()
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .child(field)
                .build(),
        )
        .child(outline_layer(&carve, RADIUS_MD))
        .build()
}

pub(crate) fn form_block(theme: &ArtisanTheme, children: Vec<Element>) -> Element {
    let carve = Carve::of(theme);
    Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .gap(14.0)
                .background(carve.bg.to_paint())
                .padding_insets(aqua_core::Insets {
                    left: PAD_X,
                    right: PAD_X,
                    top: 18.0,
                    bottom: 18.0,
                }),
        )
        .children(children)
        .build()
}

pub(crate) fn field(theme: &ArtisanTheme, name: &str, input: Element) -> Element {
    stack_gap(6.0)
        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
        .child(typed(theme, Type::sans(13.12, 20.0, 500), Ink::Muted, name))
        .child(input)
        .build()
}

pub fn inset_tag(theme: &ArtisanTheme, value: &str) -> Element {
    let carve = Carve::of(theme);
    Container::new()
        .height(22.0)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .flex_shrink(0.0)
                .radius(Length::Px(RADIUS_SM))
                .background(carve.bg.to_paint())
                .shadows(carve.inset())
                .padding_insets(aqua_core::Insets {
                    left: 8.0,
                    right: 8.0,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(
            Type::sans(11.52, 11.52, 500)
                .text(theme, carve.ink_dim, value.to_owned())
                .wrap(false)
                .build(),
        )
        .child(outline_layer(&carve, RADIUS_SM))
        .build()
}

pub fn tile(mark: Element) -> Element {
    Container::new()
        .width(24.0)
        .height(24.0)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .flex_shrink(0.0),
        )
        .child(mark)
        .build()
}

pub(crate) fn titled(theme: &ArtisanTheme, title: Element, sub: Option<&str>) -> Element {
    stack_gap(3.0)
        .child(title)
        .children(sub.map(|sub| meta(theme, sub)))
        .build()
}

pub(crate) fn raised(content: Element, radius: f32, theme: &ArtisanTheme) -> Element {
    Container::new()
        .style(
            Style::new()
                .radius(Length::Px(radius))
                .flex_shrink(0.0)
                .shadows(Carve::of(theme).rest()),
        )
        .child(content)
        .build()
}

pub(crate) fn about_hero(identity: Element, description: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .gap(14.0)
                .align(AlignItems::START)
                .padding(Length::Px(PAD_X)),
        )
        .child(identity)
        .child(description)
        .build()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edges {
    pub(crate) first: bool,
    pub(crate) last: bool,
}

pub(crate) fn licence(
    theme: &ArtisanTheme,
    key: String,
    name: &str,
    body: Option<&str>,
    edges: Edges,
    on_toggle: impl Fn() + 'static,
) -> Element {
    let carve = Carve::of(theme);
    let open = body.is_some();
    let rim = 1.0;
    let top = if edges.first { RADIUS_MD - rim } else { 0.0 };
    let bottom = if edges.last { RADIUS_MD - rim } else { 0.0 };
    let fill = live::layer(theme, 0.0, false).style(
        Style::new()
            .absolute_at(
                Some(rim),
                Some(if edges.first { rim } else { 0.0 }),
                Some(rim),
                Some(if edges.last { rim } else { 0.0 }),
            )
            .corners(aqua_core::CornerRadii {
                top_left: top,
                top_right: top,
                bottom_right: bottom,
                bottom_left: bottom,
            }),
    );
    let trigger = bare_button()
        .width(Length::Pct(100.0))
        .height(56.0)
        .gap(16.0)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::SPACE_BETWEEN)
                .padding_insets(aqua_core::Insets {
                    left: PAD_X,
                    right: PAD_X,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(label(theme, name))
        .child(editor_ui::carved::glyph::glyph(
            if open {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            15.0,
            if open { carve.ink } else { carve.ink_dim },
        ))
        .on_activate(on_toggle)
        .build()
        .with_key(key)
        .role(aqua_core::Role::Button)
        .aria_label(format!("{name} licence"))
        .aria_expanded(open)
        .cursor(aqua_core::CursorIcon::Pointer)
        .focus_visible_style(editor_ui::carved::button::focus(theme));
    let well = body.map(|body| licence_well(theme, &carve, body));
    live::track(
        Container::column()
            .width(Length::Pct(100.0))
            .child(fill)
            .child(trigger)
            .children(well)
            .build(),
    )
}

fn licence_well(theme: &ArtisanTheme, carve: &Carve, body: &str) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .style(Style::new().padding_insets(aqua_core::Insets {
            left: PAD_X,
            right: PAD_X,
            top: 0.0,
            bottom: 16.0,
        }))
        .child(
            Container::column()
                .width(Length::Pct(100.0))
                .child(
                    aqua_ui::element::Scroll::new()
                        .width(Length::Pct(100.0))
                        .style(
                            Depth::Recessed
                                .style(theme, carve.well)
                                .max_height(Length::Px(220.0))
                                .radius(Length::Px(RADIUS_MD))
                                .shadows(carve.inset())
                                .padding_insets(aqua_core::Insets {
                                    left: 16.0,
                                    right: 16.0,
                                    top: 14.0,
                                    bottom: 14.0,
                                }),
                        )
                        .child(
                            Type::mono(12.48, 19.0, 400)
                                .text(theme, carve.ink_dim, body.to_owned())
                                .wrap(true)
                                .build(),
                        )
                        .build(),
                )
                .child(outline_layer(carve, RADIUS_MD))
                .build(),
        )
        .build()
}

pub fn machine_row(
    tile: Option<Element>,
    text: Element,
    control: Option<Element>,
    padded: bool,
) -> Element {
    let left = Container::new()
        .style(
            Style::new()
                .gap(14.0)
                .align(AlignItems::CENTER)
                .min_width(Length::Px(0.0))
                .flex_shrink(1.0),
        )
        .children(tile)
        .child(text)
        .build();
    let row = Container::new().width(Length::Pct(100.0)).style(
        Style::new()
            .wrap(!padded)
            .column_gap(16.0)
            .row_gap(8.0)
            .min_height(Length::Px(ROW_HEIGHT))
            .align(AlignItems::CENTER)
            .justify(JustifyContent::SPACE_BETWEEN)
            .padding_insets(aqua_core::Insets::hv(
                PAD_X,
                if padded { 14.0 } else { 10.0 },
            )),
    );
    row.child(left)
        .children(control.map(|control| {
            Container::new()
                .style(
                    Style::new()
                        .gap(8.0)
                        .align(AlignItems::CENTER)
                        .flex_shrink(0.0),
                )
                .child(control)
                .build()
        }))
        .build()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pressable_text(
    theme: &ArtisanTheme,
    key: String,
    label: String,
    text: Element,
    on_activate: impl Fn() + 'static,
) -> Element {
    bare_button()
        .style(Style::new().min_width(Length::Px(0.0)))
        .child(text)
        .on_activate(on_activate)
        .build()
        .with_key(key)
        .role(aqua_core::Role::Button)
        .aria_label(label)
        .keyboard_activation()
        .focusable(true)
        .cursor(aqua_core::CursorIcon::Pointer)
        .focus_visible_style(editor_ui::carved::button::focus(theme))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn language_button(theme: &ArtisanTheme, name: &str) -> aqua_ui::element::Button {
    let carve = Carve::of(theme);
    bare_button()
        .child(
            Type::sans(15.0, 20.0, 500)
                .text(theme, carve.ink, name.to_owned())
                .build(),
        )
        .child(
            Container::new()
                .height(1.0)
                .fill(carve.ink.with_alpha(0.45).to_paint())
                .style(Style::new().absolute_at(Some(0.0), None, Some(0.0), Some(0.0)))
                .build(),
        )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn language_card(
    theme: &ArtisanTheme,
    select: Element,
    spoken: bool,
    body: &'static str,
    input: Option<Element>,
) -> Element {
    let carve = Carve::of(theme);
    let muted = |text: &'static str| LABEL.text(theme, carve.ink_dim, text).build();
    let title = Container::new().style(Style::new().align(AlignItems::CENTER));
    let title = if spoken {
        title
            .child(muted("You speak"))
            .child(Container::new().width(4.0).build())
            .child(select)
            .child(muted("."))
    } else {
        title.child(select)
    };
    let language = stack_gap(3.0)
        .child(title.build())
        .child(desc(theme, body))
        .build();
    card(
        theme,
        vec![
            machine_row(
                None,
                language,
                input.map(|input| Container::new().width(INPUT_WIDTH).child(input).build()),
                true,
            )
            .style(Style::new().wrap(true)),
        ],
    )
}
