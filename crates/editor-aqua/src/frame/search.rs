use crate::frame::sidebar::{Command, Event};
use crate::sidebar::rail::{Glyph, destination};
use crate::ui::carved::face::Outline;
use crate::ui::chrome::card::Surfaces;
use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};
use crate::ui::form::Form;
use crate::ui::kit::surface::floating_field;
use crate::ui::kit::{HitArea, Hover, IconSize, KeySize, Radius, Space, Spaced, TextRole, live};
use crate::ui::theme::ArtisanTheme;
use aqua_core::{
    CursorIcon, DisplayItem, InputEvent, Key as Pressed, NamedKey, PointerButton, Role, Transform2D,
};
use aqua_ui::element::{Canvas, Container, Element};
use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

pub(crate) const OVERLAY: &str = "artisan-frame-search-overlay";
pub const QUERY: &str = "sidebar-thread-search";
const SCOPE: &str = "artisan-frame-search-scope";
const BAR: KeySize = KeySize::Lg;
const RAIL_EDGE: f32 = BAR.edge() + Space::S8.px();
const TAB: f32 = 2.0f32.mul_add(Space::S4.px(), RAIL_EDGE);
const BAR_INSET: f32 = Space::S4.px();
pub(crate) const RESULTS_INSET: f32 = RAIL_EDGE + BAR_INSET + Space::S6.px();
const RESULT_ROWS: f32 = 12.0;
pub(crate) const INDICATOR: &str = "artisan-sidebar-search-indicator";
const ICON_SWAP: Transition = Transition {
    duration: Duration::from_millis(250),
    easing: CubicBezier::new(0.42, 0.0, 0.58, 1.0),
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Destinations {
    pub(crate) local: bool,
    pub(crate) daemon: bool,
}

impl Destinations {
    pub(crate) fn of(core: &crate::core::Core) -> Self {
        Self {
            local: core.account().is_local(),
            daemon: core.daemon_enabled(),
        }
    }
}

#[must_use]
pub(crate) fn bar(
    theme: &ArtisanTheme,
    editor: Element,
    indicator: Element,
    emit: Rc<dyn Fn(Event)>,
    dest: Destinations,
    form: Form,
    beside_control_bar: bool,
) -> Element {
    let destinations = if form == Form::Short {
        Container::row()
            .spaced(Space::S8)
            .children(destinations(theme, emit, Layout::Rail, dest))
    } else {
        Container::column().children(destinations(theme, emit, Layout::Expanded, dest))
    };
    Container::column()
        .style(Style::new().flex_shrink(0.0))
        .spaced(Space::S8)
        .child(input_row(editor, indicator, Layout::Expanded))
        .children((!beside_control_bar).then(|| destinations.build()))
        .build()
}

pub(crate) fn popout_input(editor: Element, indicator: Element) -> Element {
    input_row(editor, indicator, Layout::Rail)
}

fn input_row(editor: Element, indicator: Element, layout: Layout) -> Element {
    let slot = match layout {
        Layout::Expanded => Space::S32.px(),
        Layout::Rail => RAIL_EDGE,
    };
    Container::row()
        .height(BAR.edge())
        .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
        .child(
            Container::new()
                .width(slot)
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER)
                        .flex_shrink(0.0),
                )
                .child(indicator)
                .build(),
        )
        .child(
            Container::column()
                .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                .child(editor)
                .build(),
        )
        .build()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    Search,
    Spinner,
    Clear,
}

#[derive(Debug)]
pub(crate) struct SearchMotion {
    layers: [Glide; 3],
    spin_start: Option<Instant>,
}

impl Default for SearchMotion {
    fn default() -> Self {
        Self {
            layers: [
                Glide::Resting(1.0),
                Glide::Resting(0.0),
                Glide::Resting(0.0),
            ],
            spin_start: None,
        }
    }
}

impl SearchMotion {
    pub(crate) fn moving(&self) -> bool {
        self.spin_start.is_some() || self.layers.iter().any(Glide::running)
    }

    pub(crate) fn indicator(
        &mut self,
        theme: &ArtisanTheme,
        shown: Icon,
        now: Instant,
        reduced: bool,
        clear: Rc<dyn Fn()>,
    ) -> (Element, bool) {
        let was_moving = self.moving();
        let edge = IconSize::Md.px();
        let center = edge * 0.5;
        let spin = if shown == Icon::Spinner && !reduced {
            let start = *self.spin_start.get_or_insert(now);
            now.saturating_duration_since(start).as_secs_f32().fract() * std::f32::consts::TAU
        } else {
            self.spin_start = None;
            0.0
        };
        let assets = [
            (Icon::Search, AssetId::TABLER_SEARCH),
            (Icon::Spinner, AssetId::TABLER_LOADER_2),
            (Icon::Clear, AssetId::TABLER_X),
        ];
        let icons = assets
            .into_iter()
            .zip(&mut self.layers)
            .map(|((icon, asset), layer)| {
                let target = if shown == icon { 1.0 } else { 0.0 };
                *layer = layer.settle(now);
                if (layer.target() - target).abs() > f32::EPSILON || reduced {
                    *layer = layer.retarget(target, now, ICON_SWAP, reduced);
                }
                let opacity = layer.value(now, ICON_SWAP);
                let angle = if icon == Icon::Spinner { spin } else { 0.0 };
                let (sine, cosine) = angle.sin_cos();
                let scale = 0.75f32.mul_add(opacity, 0.25);
                let transform = Transform2D::translate(-center, -center)
                    .then(Transform2D {
                        a: cosine * scale,
                        b: sine * scale,
                        c: -sine * scale,
                        d: cosine * scale,
                        tx: 0.0,
                        ty: 0.0,
                    })
                    .then(Transform2D::translate(center, center));
                Container::new()
                    .style(
                        Style::new()
                            .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                            .opacity(opacity)
                            .content_blur(2.0 * (1.0 - opacity))
                            .transform(transform),
                    )
                    .child(IconSize::Md.glyph(asset, theme.colors.text_muted.to_reference_paint()))
                    .build()
                    .aria_hidden()
                    .exclude_from_hit_testing()
            })
            .collect::<Vec<_>>();
        let glyphs = Container::new()
            .width(edge)
            .height(edge)
            .children(icons)
            .build();
        let slot = if shown == Icon::Clear {
            HitArea::new("sidebar-search-clear", theme, Role::Button, "Clear search")
                .child(glyphs)
                .on_activate(move || clear())
                .build()
                .cursor(CursorIcon::Pointer)
        } else {
            glyphs.exclude_from_hit_testing()
        };
        let active = was_moving || self.moving();
        (
            Container::new()
                .width(edge)
                .height(edge)
                .style(Style::new().flex_shrink(0.0))
                .child(slot)
                .build()
                .with_key(INDICATOR)
                .debug_selector(INDICATOR),
            active,
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Layout {
    Expanded,
    Rail,
}

fn destinations(
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(Event)>,
    layout: Layout,
    dest: Destinations,
) -> impl Iterator<Item = Element> + '_ {
    [
        if dest.daemon {
            (Glyph::Home, "Home", Command::New)
        } else {
            (Glyph::Pen, "New thread", Command::New)
        },
        (Glyph::Bag, "Marketplace", Command::Marketplace),
        (Glyph::Laptop, "Computers", Command::Computers),
        (Glyph::Bars, "Usage", Command::Usage),
    ]
    .into_iter()
    .filter(move |(_, _, command)| {
        !(dest.local || dest.daemon) || !matches!(command, Command::Computers)
    })
    .map(move |(glyph, label, command)| {
        let key = match (layout, glyph) {
            (Layout::Expanded, Glyph::Home) => "artisan-sidebar-home",
            (Layout::Rail, Glyph::Home) => "artisan-sidebar-rail-home",
            (Layout::Expanded, Glyph::Pen) => "artisan-sidebar-new-thread",
            (Layout::Expanded, Glyph::Bag) => "artisan-sidebar-marketplace",
            (Layout::Expanded, Glyph::Laptop) => "artisan-sidebar-computers",
            (Layout::Expanded, Glyph::Bars) => "artisan-sidebar-usage",
            (Layout::Rail, Glyph::Pen) => "artisan-sidebar-rail-new-thread",
            (Layout::Rail, Glyph::Bag) => "artisan-sidebar-rail-marketplace",
            (Layout::Rail, Glyph::Laptop) => "artisan-sidebar-rail-computers",
            (Layout::Rail, Glyph::Bars) => "artisan-sidebar-rail-usage",
        };
        let tint = theme.colors.text_muted.to_reference_paint();
        let activate = Rc::clone(&emit);
        let action = HitArea::new(key, theme, Role::Button, label)
            .on_activate(move || activate(Event::Navigate(command.clone())));
        match layout {
            Layout::Expanded => {
                let row = Container::row()
                    .padded(Space::S8)
                    .spaced(Space::S12)
                    .style(Style::new().align(AlignItems::CENTER))
                    .child(destination(glyph, tint, IconSize::Md.px()))
                    .child(TextRole::Label.text(theme, label).build())
                    .build();
                Container::new()
                    .height(BAR.edge())
                    .child(live::track(
                        action
                            .child(live::layer(Hover::Neutral, theme, Radius::Row.px(), false))
                            .child(row)
                            .build(),
                    ))
                    .build()
            }
            Layout::Rail => rail_button(action, destination(glyph, tint, IconSize::Md.px())),
        }
    })
}

fn rail_button(action: HitArea, icon: Element) -> Element {
    let face = Container::new()
        .width(RAIL_EDGE)
        .height(RAIL_EDGE)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(icon)
        .build();
    Container::new()
        .width(RAIL_EDGE)
        .height(RAIL_EDGE)
        .child(action.child(face).build())
        .build()
}

#[must_use]
pub(crate) fn rail(theme: &ArtisanTheme, emit: &Rc<dyn Fn(Event)>, dest: Destinations) -> Element {
    let search = Rc::clone(emit);
    let action = HitArea::new("artisan-sidebar-rail-search", theme, Role::Button, "Search")
        .on_activate(move || search(Event::Search(true)));
    Container::column()
        .spaced(Space::S8)
        .child(rail_button(action, search_glyph(theme)))
        .children(destinations(theme, Rc::clone(emit), Layout::Rail, dest))
        .build()
}

fn search_glyph(theme: &ArtisanTheme) -> Element {
    IconSize::Md.glyph(
        AssetId::TABLER_SEARCH,
        theme.colors.text_muted.to_reference_paint(),
    )
}

#[must_use]
pub(crate) const fn rail_width() -> f32 {
    RAIL_EDGE
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub bottom: f32,
}

pub struct Overlay {
    pub progress: f32,
    pub anchor: Anchor,
    pub bar: Option<Element>,
    pub results: Option<Element>,
    pub emit: Rc<dyn Fn(Event)>,
}

impl std::fmt::Debug for Overlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Overlay").finish_non_exhaustive()
    }
}

#[must_use]
pub fn overlay(theme: &ArtisanTheme, overlay: Overlay) -> Element {
    let root = Container::column().style(Style::new().absolute_at(
        Some(0.0),
        Some(0.0),
        Some(0.0),
        Some(0.0),
    ));
    let Overlay {
        progress,
        anchor,
        bar,
        results,
        emit,
    } = overlay;
    if bar.is_none() {
        return root.build().with_key(OVERLAY).exclude_from_hit_testing();
    }
    let reveal = ((progress - 0.35) / 0.65).clamp(0.0, 1.0);
    let scale = 0.04_f32.mul_add(progress, 0.96);
    let pivot = TAB * 0.5;
    let expand = Transform2D::translate(-pivot, -pivot)
        .then(Transform2D::scale(scale, scale))
        .then(Transform2D::translate(pivot, pivot));
    let panel = Container::column()
        .width(anchor.width)
        .style(
            Style::new()
                .absolute_at(
                    Some(anchor.left - Space::S4.px()),
                    Some(anchor.top - Space::S4.px()),
                    None,
                    Some(anchor.bottom),
                )
                .max_height(Length::Px(BAR.edge().mul_add(RESULT_ROWS, TAB)))
                .transform(expand)
                .opacity(progress),
        )
        .child(popout(theme))
        .child(
            Container::column()
                .padded(Space::S6)
                .style(
                    Style::new()
                        .absolute_at(
                            Some(TAB),
                            Some(BAR_INSET - Space::S6.px()),
                            Some(0.0),
                            Some(0.0),
                        )
                        .opacity(reveal)
                        .transform(Transform2D::translate(
                            0.0,
                            -Space::S8.px() * (1.0 - reveal),
                        )),
                )
                .children(results)
                .build(),
        )
        .child(floating_bar(theme, bar))
        .build();
    let escape = Rc::clone(&emit);
    let scope = Container::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .child(scrim(emit))
        .child(panel)
        .build()
        .with_key(SCOPE)
        .modal_scope();
    root.child(scope).build().with_key(OVERLAY).on_input(
        InputKind::KeyDown,
        EventPhase::Bubble,
        move |event| {
            if let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input
                && key.key == Pressed::Named(NamedKey::Escape)
            {
                escape(Event::Search(false));
                return InputResponse::handled();
            }
            InputResponse::default()
        },
    )
}

fn floating_bar(theme: &ArtisanTheme, bar: Option<Element>) -> Element {
    let radius = Radius::Field.px();
    Container::column()
        .height(RAIL_EDGE)
        .radius(radius)
        .style(
            floating_field(theme)
                .absolute_at(Some(BAR_INSET), Some(BAR_INSET), Some(BAR_INSET), None)
                .justify(JustifyContent::CENTER),
        )
        .children(bar)
        .child(Outline::of(theme).layer(radius))
        .build()
}

fn popout(theme: &ArtisanTheme) -> Element {
    let tint = Surfaces::of(theme).bg.to_reference_paint();
    let line = theme.colors.line.to_reference_paint();
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let w = bounds.w;
            let h = bounds.h;
            let r = Radius::Panel.px();

            let path = format!(
                "M{r} 0 H{} q{r} 0 {r} {r} V{} q0 {r} -{r} {r} H{} q-{r} 0 -{r} -{r} V{} q0 -{r} -{r} -{r} H{r} q-{r} 0 -{r} -{r} V{r} Q0 0 {r} 0 Z",
                w-r, h-r, TAB+r, TAB+r
            );
            [("fill='white'", tint), ("fill='none' stroke='white' stroke-width='2'", line)]
                .map(|(paint, color)| DisplayItem::SvgMask {
                    bounds,
                    source: format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {w} {h}'><path {paint} d='{path}'/></svg>").into(),
                    tint: Some(color),
                    opacity: 1.0,
                })
                .into()
        })
        .build()
        .exclude_from_hit_testing()
}

fn scrim(emit: Rc<dyn Fn(Event)>) -> Element {
    Container::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .build()
        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
            if matches!(
                &event.input,
                RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Primary))
            ) {
                emit(Event::Search(false));
                return InputResponse::handled();
            }
            InputResponse::default()
        })
}
