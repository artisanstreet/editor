use crate::frame::scramble::Rows;
use crate::frame::sidebar::{COLLAPSED_WIDTH, Event, OPEN_WIDTH};
use crate::frame::wordmark::LINE_HEIGHTS;
use crate::shell::layout::{CONTROL_INK_INSET, CONTROL_INSET_X, TITLEBAR_HEIGHT};
use crate::shell::titlebar::{LEAD, WORDMARK};
use crate::ui::chrome::account::{AVATAR_INSET, TRIGGER_HEIGHT};
use crate::ui::kit::{HitArea, Space, Spaced, TextRole};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::Role;
use aqua_ui::element::{Container, Element, Text};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use std::rc::Rc;

pub(crate) const SHEET_PADDING: f32 = Space::S12.px();
pub const SIDEBAR: &str = "artisan-frame-sidebar";
const TREE_GAP: f32 = Space::S24.px();
const WORDMARK_FAMILY: &str = "Sigurd";
const WORDMARK_SIZE: f32 = 32.8;
pub(crate) const WORDMARK_WIDTH: f32 = 1.45 * WORDMARK_SIZE;
const WORDMARK_TRACKING: f32 = -0.05;
const WORDMARK_HEIGHT: f32 = WORDMARK_SIZE * (LINE_HEIGHTS[0] + LINE_HEIGHTS[1] + LINE_HEIGHTS[2]);
pub(crate) const INK_X: f32 = CONTROL_INSET_X + CONTROL_INK_INSET;
pub(crate) const TREE_LEFT: f32 = INK_X - crate::sidebar::geometry::TOGGLE.pad().x.px();
pub(crate) const FOOTER_LEFT: f32 = INK_X - AVATAR_INSET;
const WORDMARK_ASCENT: f32 = 0.74;
const WORDMARK_CONTENT: f32 = 0.972;
const WORDMARK_APEX: f32 = 0.729;
pub(crate) const WORDMARK_INK_LEFT: f32 = 0.7;
pub(crate) const WORDMARK_INK_RISE: f32 =
    WORDMARK_SIZE * (WORDMARK_APEX - (LINE_HEIGHTS[0] - WORDMARK_CONTENT) / 2.0 - WORDMARK_ASCENT);

pub(crate) struct Sidebar {
    pub width: f32,
    pub open: bool,
    pub local: bool,
    pub wordmark: Rows,
    pub emit: Rc<dyn Fn(Event)>,
    pub footer: Option<Element>,
    pub search: Option<Element>,
    pub tree: Option<Element>,
}

#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the frame body places the titlebar, sidebar, overlay, content, seam and artwork the root built"
)]
pub(crate) fn body(
    theme: &ArtisanTheme,
    titlebar: Element,
    sidebar: Sidebar,
    overlay: Element,
    content: Vec<Element>,
    seam: crate::frame::seam::Seam,
    artwork: Option<&std::sync::Arc<aqua::images::ImageHandle>>,
    reduced: bool,
) -> Element {
    let edge = crate::frame::seam::drawer_edge(theme, Rc::clone(&seam.motion));
    let sheet = Container::column()
        .style(grow())
        .children(artwork.map(crate::frame::imprint::layer))
        .children(content)
        .build()
        .debug_selector(crate::frame::seam::SHEET);
    Container::row()
        .style(grow())
        .child(sidebar_view(theme, sidebar))
        .child(
            Container::column()
                .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                .child(crate::frame::seam::surface(theme, seam, reduced))
                .child(titlebar)
                .child(
                    Container::new()
                        .style(grow())
                        .child(placed(sheet, 0.0, 0.0, SHEET_PADDING, SHEET_PADDING))
                        .build(),
                )
                .child(edge)
                .build(),
        )
        .child(overlay)
        .build()
}

#[must_use]
pub(crate) fn search_anchor() -> crate::frame::search::Anchor {
    let rail = crate::frame::search::rail_width();
    let left = (COLLAPSED_WIDTH - rail) / 2.0;
    crate::frame::search::Anchor {
        left,
        top: TITLEBAR_HEIGHT + WORDMARK_INK_RISE + WORDMARK_HEIGHT + TREE_GAP,
        width: OPEN_WIDTH + rail,
        bottom: TRIGGER_HEIGHT + SHEET_PADDING,
    }
}

fn grow() -> Style {
    Style::new()
        .flex_grow(1.0)
        .min_width(Length::Pct(0.0))
        .min_height(Length::Pct(0.0))
}

fn placed(child: Element, left: f32, top: f32, right: f32, bottom: f32) -> Element {
    Container::column()
        .style(Style::new().absolute_at(Some(left), Some(top), Some(right), Some(bottom)))
        .child(child)
        .build()
}

pub(crate) fn sidebar_view(theme: &ArtisanTheme, sidebar: Sidebar) -> Element {
    let mark = wordmark(theme, &sidebar);
    let (_, mark_top) = wordmark_origin();
    let footer_height = match sidebar.footer {
        Some(_) => TRIGGER_HEIGHT + SHEET_PADDING,
        None => SHEET_PADDING,
    };
    Container::column()
        .width(sidebar.width)
        .style(
            Style::new()
                .height(Length::Pct(100.0))
                .flex_shrink(0.0)
                .clip(true),
        )
        .child(
            Container::new()
                .height(TITLEBAR_HEIGHT)
                .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), None))
                .build()
                .debug_selector(LEAD),
        )
        .child(
            Container::new()
                .height(mark_top + WORDMARK_HEIGHT)
                .style(Style::new().flex_shrink(0.0))
                .child(
                    Container::new()
                        .style(Style::new().absolute_at(
                            Some(INK_X - WORDMARK_INK_LEFT),
                            Some(mark_top),
                            None,
                            None,
                        ))
                        .child(mark)
                        .build(),
                )
                .build(),
        )
        .child(tree_view(sidebar.width, sidebar.search, sidebar.tree))
        .child(rail_view(
            theme,
            sidebar.width,
            &sidebar.emit,
            sidebar.local,
        ))
        .child(
            Container::new()
                .height(footer_height)
                .style(Style::new().flex_shrink(0.0))
                .children(sidebar.footer.map(|footer| {
                    let inset = (COLLAPSED_WIDTH - TRIGGER_HEIGHT) / 2.0;
                    let (left, right) = if sidebar.open {
                        (FOOTER_LEFT, SHEET_PADDING)
                    } else {
                        (inset, inset)
                    };
                    placed(footer, left, 0.0, right, SHEET_PADDING)
                }))
                .build(),
        )
        .build()
        .with_key(SIDEBAR)
}

fn tree_view(width: f32, search: Option<Element>, tree: Option<Element>) -> Element {
    let reveal = sidebar_blend(width).max(0.0);
    let column = Container::column()
        .style(grow().opacity(reveal))
        .children((search.is_some() || tree.is_some()).then(|| {
            placed(
                Container::column()
                    .spaced(Space::S16)
                    .style(grow())
                    .children(search)
                    .children(tree)
                    .build(),
                TREE_LEFT,
                TREE_GAP,
                SHEET_PADDING,
                TREE_GAP,
            )
        }))
        .build();
    if reveal > 0.0 {
        column
    } else {
        column.exclude_from_hit_testing().aria_hidden()
    }
}

fn rail_view(theme: &ArtisanTheme, width: f32, emit: &Rc<dyn Fn(Event)>, local: bool) -> Element {
    let shown = (-sidebar_blend(width)).max(0.0);
    let anchor = search_anchor();
    let rail = Container::new().style(
        Style::new()
            .absolute_at(Some(anchor.left), Some(anchor.top), None, None)
            .opacity(shown),
    );
    if shown > 0.0 {
        rail.child(crate::frame::search::rail(theme, emit, local))
            .build()
    } else {
        rail.build().exclude_from_hit_testing()
    }
}

fn sidebar_blend(width: f32) -> f32 {
    let progress = (width - COLLAPSED_WIDTH) / (OPEN_WIDTH - COLLAPSED_WIDTH);
    progress.mul_add(2.0, -1.0).clamp(-1.0, 1.0)
}

#[must_use]
pub(crate) const fn wordmark_origin() -> (f32, f32) {
    (
        INK_X - WORDMARK_INK_LEFT,
        TITLEBAR_HEIGHT + WORDMARK_INK_RISE,
    )
}

#[must_use]
pub(crate) const fn wordmark_size() -> (f32, f32) {
    (WORDMARK_WIDTH, WORDMARK_HEIGHT)
}

#[must_use]
pub(crate) fn wordmark_ink(theme: &ArtisanTheme, rows: &Rows, ink: Oklch) -> Element {
    Container::column()
        .style(Style::new().align(AlignItems::CENTER))
        .children(
            rows.iter().zip(LINE_HEIGHTS).map(|(row, line_height)| {
                wordmark_row(theme, row, line_height * WORDMARK_SIZE, ink)
            }),
        )
        .build()
        .aria_hidden()
}

fn wordmark(theme: &ArtisanTheme, sidebar: &Sidebar) -> Element {
    let hover = Rc::clone(&sidebar.emit);
    let focus = Rc::clone(&sidebar.emit);
    let toggle = Rc::clone(&sidebar.emit);
    let rows = wordmark_ink(theme, &sidebar.wordmark, theme.colors.text);
    let label = if sidebar.open {
        "Hide sidebar"
    } else {
        "Show sidebar"
    };
    Container::new()
        .width(WORDMARK_WIDTH)
        .height(WORDMARK_HEIGHT)
        .child(
            HitArea::new(WORDMARK, theme, Role::Button, label)
                .child(rows)
                .on_activate(move || toggle(Event::Toggle))
                .build()
                .debug_selector(WORDMARK)
                .tab_index(0)
                .on_hover_change(move |inside| hover(Event::Hover(inside)))
                .on_focus_change(move |focused| focus(Event::Hover(focused))),
        )
        .build()
}

#[expect(
    clippy::disallowed_methods,
    reason = "the wordmark is a logotype set in its own face, not UI text"
)]
fn wordmark_row(
    theme: &ArtisanTheme,
    row: &[Option<char>],
    line_height: f32,
    ink: Oklch,
) -> Element {
    let mut style = TextRole::Heading.style(theme);
    style.families = vec![aqua_text::FontFamily::Named(WORDMARK_FAMILY.to_owned())];
    style.size_px = WORDMARK_SIZE;
    style.line_height_px = line_height;
    style.letter_spacing_em = Some(WORDMARK_TRACKING);
    let color = ink.to_reference_text_color();
    Container::row()
        .height(line_height)
        .style(Style::new().justify(JustifyContent::CENTER))
        .children(row.iter().flatten().map(|glyph| {
            Text::new(glyph.to_string())
                .text_style(style.clone())
                .hsl_color(color)
                .build()
        }))
        .build()
}
