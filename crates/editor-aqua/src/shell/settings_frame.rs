#![expect(
    clippy::disallowed_methods,
    reason = "the Settings frame follows the carved prototype's geometry, which has no kit tokens"
)]

use crate::shell::layout::{self, Size};
use crate::ui::carved::face::outline_layer;
use crate::ui::carved::glyph::{Icon, glyph};
use crate::ui::carved::{Carve, RADIUS_CARD, RADIUS_SHELL, RADIUS_SM, Type};
use crate::ui::form::Form;
use crate::ui::kit::surface::Depth;
use crate::ui::theme::ArtisanTheme;
use aqua_core::{
    BackgroundPaint, Point, Rect, Transform2D,
    vector::{FillRule, PathCommand, PathPaint, VectorPath},
};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element},
    style::{Length, Style},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pane {
    List,
    #[default]
    Page,
}

pub fn settings_dialog(
    theme: &ArtisanTheme,
    viewport: Size,
    sidebar: Element,
    page: Element,
    dismiss: std::rc::Rc<dyn Fn()>,
) -> crate::ui::dialog::Dialog {
    let panel = settings_panel(theme, viewport, sidebar, page, &dismiss);
    panel_dialog(theme, panel, dismiss)
}

pub(crate) fn panel_dialog(
    theme: &ArtisanTheme,
    panel: Element,
    dismiss: std::rc::Rc<dyn Fn()>,
) -> crate::ui::dialog::Dialog {
    crate::ui::dialog::Dialog::new("settings-dialog", *theme, "Settings", panel)
        .bare()
        .viewport_max_width(2.0 * layout::SETTINGS_MARGIN, layout::SETTINGS_MAX_WIDTH)
        .on_dismiss(move |_| dismiss())
}

pub fn settings_panel(
    theme: &ArtisanTheme,
    viewport: Size,
    sidebar: Element,
    page: Element,
    dismiss: &std::rc::Rc<dyn Fn()>,
) -> Element {
    settings_panel_with_title(
        theme,
        layout::SettingsSpace {
            window: viewport,
            rail: layout::SETTINGS_RAIL_WIDTH,
        },
        Pane::default(),
        sidebar,
        page,
        Container::new().build(),
        dismiss,
    )
}

pub(crate) fn settings_rail(
    theme: &ArtisanTheme,
    search: Element,
    navigation: Element,
    edges: Option<&crate::ui::scroll_edge::ScrollEdges>,
) -> Element {
    use crate::ui::scroll_edge::Edge;
    let carve = Carve::of(theme);
    let title = Type::sans(22.0, 26.4, 500)
        .text(theme, carve.ink, "Settings")
        .wrap(false)
        .build()
        .role(aqua_core::Role::Heading(1));
    let brand = Container::new()
        .style(Style::new().padding_insets(aqua_core::Insets {
            left: 10.0,
            right: 8.0,
            top: 8.0,
            bottom: 4.0,
        }))
        .child(title)
        .build();
    let field = Container::new()
        .width(Length::Pct(100.0))
        .height(36.0)
        .style(
            Depth::Recessed
                .style(theme, carve.bg)
                .align(AlignItems::CENTER)
                .radius(Length::Px(RADIUS_SM))
                .shadows(carve.rest())
                .padding_insets(aqua_core::Insets {
                    left: 28.0,
                    right: 6.0,
                    top: 0.0,
                    bottom: 1.0,
                }),
        )
        .child(outline_layer(&carve, RADIUS_SM))
        .child(
            Container::new()
                .style(Style::new().absolute_at(Some(11.0), Some(10.5), None, None))
                .child(glyph(Icon::Search, 15.0, carve.ink_dim))
                .build()
                .exclude_from_hit_testing(),
        )
        .child(
            Container::new()
                .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                .child(search)
                .build(),
        )
        .build();
    let head = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().gap(12.0).padding_insets(aqua_core::Insets {
            left: 16.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
        }))
        .child(brand)
        .child(field)
        .build();
    Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().gap(12.0).padding_insets(aqua_core::Insets {
            left: 0.0,
            right: 12.0,
            top: 6.0,
            bottom: 6.0,
        }))
        .child(head)
        .child(
            Container::new()
                .style(Style::new().flex_grow(1.0).min_height(Length::Pct(0.0)))
                .child(navigation)
                .children(edges.map(|edges| edges.band("settings-nav-top", Edge::Top, carve.frame)))
                .children(
                    edges.map(|edges| edges.band("settings-nav-bottom", Edge::Bottom, carve.frame)),
                )
                .build(),
        )
        .build()
}

const LIP_HEIGHT: f32 = 34.0;
const STRIP_HEIGHT: f32 = 38.0;
const FILLET: f32 = 10.0;
const TITLE: &str = "settings-title-lip";

fn page_layers(carve: &Carve) -> (Element, Element) {
    let title = std::rc::Rc::new(std::cell::Cell::new(None));
    let measured = std::rc::Rc::clone(&title);
    let trace = move |bounds: Rect, inset| {
        let lip = title
            .get()
            .map(|rect: Rect| (rect.right() - bounds.x, rect.y - bounds.y));
        trace_page(bounds.w, bounds.h, lip, inset)
    };
    let canvas = || {
        aqua_ui::element::Canvas::new().style(Style::new().absolute_at(
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.0),
        ))
    };
    let surface = trace.clone();
    let fill = BackgroundPaint::Solid(carve.bg.to_reference_paint());
    let background = canvas()
        .on_prepaint(move |tree, canvas| {
            measured.set(None);
            let Some(parent) = tree.get(canvas).and_then(|node| node.parent) else {
                return;
            };
            let mut nodes = vec![parent];
            while let Some(node) = nodes.pop() {
                let Some(record) = tree.get(node) else {
                    continue;
                };
                if record.debug_selector.as_deref() == Some(TITLE) {
                    measured.set(tree.rect(node));
                    break;
                }
                nodes.extend(record.children.iter().copied());
            }
        })
        .on_paint(move |bounds| {
            let Some(commands_local) = surface(bounds, 0.0) else {
                return Vec::new();
            };
            let path = std::sync::Arc::new(VectorPath {
                commands_local,
                origin_window_logical: bounds.origin(),
                element_transform: Transform2D::IDENTITY,
                style: PathPaint::Fill {
                    rule: FillRule::NonZero,
                },
                background: fill,
            });
            vec![aqua_core::DisplayItem::VectorPath {
                transformed_window_logical_bounds: bounds,
                path,
            }]
        })
        .build()
        .exclude_from_hit_testing();
    let outline = carve.outline();
    let rim = canvas()
        .on_paint(move |bounds| {
            outline
                .paths(bounds, |inset| trace(bounds, inset))
                .map(|path| aqua_core::DisplayItem::VectorPath {
                    transformed_window_logical_bounds: bounds,
                    path,
                })
                .collect()
        })
        .build()
        .exclude_from_hit_testing();
    (background, rim)
}

fn trace_page(
    width: f32,
    height: f32,
    lip: Option<(f32, f32)>,
    inset: f32,
) -> Option<Vec<PathCommand>> {
    use PathCommand::{Close, Line, Move};
    let left = inset;
    let right = width - inset;
    let bottom = height - inset;
    let top = STRIP_HEIGHT + inset;
    if right <= left || bottom <= top {
        return None;
    }
    let radius = (RADIUS_CARD - inset)
        .min((bottom - top) * 0.5)
        .min((right - left) * 0.5);
    let line = |x, y| Line(Point::new(x, y));
    let arc = |radius, sweep, x, y| {
        if radius <= 0.0 {
            return line(x, y);
        }
        PathCommand::Arc {
            radii: Point::new(radius, radius),
            rotation_radians: 0.0,
            large: false,
            sweep,
            to: Point::new(x, y),
        }
    };
    let lip = lip.and_then(|(edge, y)| {
        let lip_top = y + inset;
        let lip_right = (edge - inset).min(right - radius);
        let height = top - lip_top;
        let width = lip_right - left;
        (height > 0.0 && width > 0.0).then_some((lip_top, lip_right, height, width))
    });
    let mut path = if let Some((lip_top, lip_right, height, width)) = lip {
        let cap = (FILLET - inset).min(width * 0.5).min(height * 0.5);
        let shoulder = (FILLET + inset)
            .min(height - cap)
            .min(right - radius - lip_right);
        vec![
            Move(Point::new(left, lip_top + cap)),
            arc(cap, true, left + cap, lip_top),
            line(lip_right - cap, lip_top),
            arc(cap, true, lip_right, lip_top + cap),
            line(lip_right, top - shoulder),
            arc(shoulder, false, lip_right + shoulder, top),
        ]
    } else {
        vec![Move(Point::new(left, top))]
    };
    path.extend([
        line(right - radius, top),
        arc(radius, true, right, top + radius),
        line(right, bottom - radius),
        arc(radius, true, right - radius, bottom),
        line(left + radius, bottom),
        arc(radius, true, left, bottom - radius),
        Close,
    ]);
    Some(path)
}

pub(crate) fn settings_title(
    theme: &ArtisanTheme,
    page: &str,
    name: Option<&str>,
    account: Option<&crate::ui::chrome::account::Account>,
) -> Element {
    let carve = Carve::of(theme);
    let words = |text: &str, color| {
        Type::sans(14.0, 21.0, 400)
            .text(theme, color, text.to_owned())
            .wrap(false)
            .build()
    };
    let scope = name.map(|name| {
        let avatar = crate::ui::carved::avatar::avatar(
            theme,
            account,
            name,
            crate::ui::carved::avatar::Avatar {
                edge: 18.0,
                radius: 9.0,
                initial: Type::sans(10.0, 15.0, 600),
                ring: true,
            },
        );
        Container::new()
            .style(Style::new().gap(7.0).align(AlignItems::CENTER))
            .child(avatar)
            .child(words(name, carve.ink_dim))
            .build()
    });
    let separator = name.map(|_| words("/", carve.ink_faint));
    Container::new()
        .height(LIP_HEIGHT + 1.0)
        .style(
            Style::new()
                .gap(8.0)
                .align(AlignItems::CENTER)
                .flex_shrink(0.0)
                .padding_insets(aqua_core::Insets {
                    left: 14.0,
                    right: 16.0,
                    top: 0.0,
                    bottom: 1.0,
                }),
        )
        .children(scope)
        .children(separator)
        .child(words(page, carve.ink).role(aqua_core::Role::Heading(1)))
        .build()
        .debug_selector(TITLE)
}

pub(crate) fn browse_title(
    theme: &ArtisanTheme,
    page: &str,
    browse: impl Fn() + 'static,
) -> Element {
    let carve = Carve::of(theme);
    let words = Container::new()
        .height(LIP_HEIGHT + 1.0)
        .style(
            Style::new()
                .gap(6.0)
                .align(AlignItems::CENTER)
                .padding_insets(aqua_core::Insets {
                    left: 8.0,
                    right: 16.0,
                    top: 0.0,
                    bottom: 1.0,
                }),
        )
        .child(crate::ui::kit::IconSize::Md.glyph(
            editor_assets::AssetId::TABLER_CHEVRON_LEFT,
            carve.ink_dim.to_reference_paint(),
        ))
        .child(
            Type::sans(14.0, 21.0, 400)
                .text(theme, carve.ink, page.to_owned())
                .wrap(false)
                .build()
                .role(aqua_core::Role::Heading(1)),
        )
        .build();
    Container::new()
        .child(
            crate::ui::kit::HitArea::new(
                "settings-browse",
                theme,
                aqua_core::Role::Button,
                format!("All settings, showing {page}"),
            )
            .child(words)
            .on_activate(browse)
            .build(),
        )
        .build()
        .debug_selector(TITLE)
}

fn close_button(theme: &ArtisanTheme, dismiss: &std::rc::Rc<dyn Fn()>) -> Element {
    let close = std::rc::Rc::clone(dismiss);
    crate::ui::carved::button::CarvedButton::new(
        "settings-close",
        *theme,
        crate::ui::carved::button::Tone::Quiet,
        crate::ui::carved::button::Content::Icon(Icon::Close, "Close settings".to_owned()),
    )
    .size(34.0, 30.0)
    .on_activate(move |_| close())
    .build()
    .debug_selector("settings-close")
}

fn strip(theme: &ArtisanTheme, title: Element, dismiss: &std::rc::Rc<dyn Fn()>) -> Element {
    let close = close_button(theme, dismiss);
    Container::new()
        .width(Length::Pct(100.0))
        .height(STRIP_HEIGHT)
        .style(
            Style::new()
                .flex_shrink(0.0)
                .align(AlignItems::END)
                .justify(JustifyContent::SPACE_BETWEEN),
        )
        .child(
            Container::new()
                .style(Style::new().margin_insets(aqua_core::Insets {
                    left: 0.0,
                    right: 0.0,
                    top: 0.0,
                    bottom: -1.0,
                }))
                .child(title)
                .build(),
        )
        .child(
            Container::new()
                .style(Style::new().padding_insets(aqua_core::Insets {
                    left: 0.0,
                    right: 0.0,
                    top: 0.0,
                    bottom: 4.0,
                }))
                .child(close)
                .build(),
        )
        .build()
}

pub(crate) fn settings_panel_with_title(
    theme: &ArtisanTheme,
    space: layout::SettingsSpace,
    facing: Pane,
    sidebar: Element,
    page: Element,
    title: Element,
    dismiss: &std::rc::Rc<dyn Fn()>,
) -> Element {
    let carve = Carve::of(theme);
    let dimensions = layout::settings_layout(space);
    let narrow = space.window.form() == Form::Narrow;
    let frame = Container::row()
        .width(Length::Pct(100.0))
        .height(dimensions.size.height)
        .clip(true)
        .style(
            Depth::Frame
                .style(theme, carve.frame)
                .radius(Length::Px(RADIUS_SHELL))
                .border_of(1.0, aqua_core::Oklch::TRANSPARENT)
                .shadows(carve.overlay())
                .padding_insets(aqua_core::Insets {
                    left: if narrow { 6.0 } else { 0.0 },
                    right: if narrow { 6.0 } else { 10.0 },
                    top: 6.0,
                    bottom: if narrow { 6.0 } else { 10.0 },
                }),
        );
    if narrow && facing == Pane::List {
        return frame
            .child(sidebar)
            .child(
                Container::new()
                    .style(Style::new().absolute_at(None, Some(10.0), Some(10.0), None))
                    .child(close_button(theme, dismiss))
                    .build(),
            )
            .child(outline_layer(&carve, RADIUS_SHELL))
            .build();
    }
    let (background, rim) = page_layers(&carve);
    let card = Container::new()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(STRIP_HEIGHT), Some(0.0), Some(0.0))
                .corners(aqua_core::CornerRadii {
                    top_left: 0.0,
                    top_right: RADIUS_CARD,
                    bottom_right: RADIUS_CARD,
                    bottom_left: RADIUS_CARD,
                }),
        )
        .clip(true)
        .child(page)
        .build();
    let strip = strip(theme, title, dismiss);
    frame
        .children((!narrow).then(|| {
            Container::new()
                .width(dimensions.navigation_width)
                .height(Length::Pct(100.0))
                .style(Style::new().flex_shrink(0.0))
                .child(sidebar)
                .build()
        }))
        .child(
            Container::column()
                .height(Length::Pct(100.0))
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .min_width(Length::Pct(0.0))
                        .min_height(Length::Pct(0.0)),
                )
                .child(background)
                .child(card)
                .child(rim)
                .child(strip)
                .build(),
        )
        .child(outline_layer(&carve, RADIUS_SHELL))
        .build()
}
