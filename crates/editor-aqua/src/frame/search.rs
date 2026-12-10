use crate::frame::sidebar::{Command, Event};
use crate::frame::sign_in::card::{field_key, key_lip, keyed_field};
use crate::ui::chrome::card::POLAR_INK;
use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};
use crate::ui::kit::{HitArea, IconSize, KeySize, Radius, Space, Spaced, Surface};
use crate::ui::theme::{ArtisanTheme, Opacity};
use aqua_core::{
    CursorIcon, DisplayItem, InputEvent, Key as Pressed, NamedKey, Oklch, PointerButton, Role,
    Transform2D,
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
const RAIL_KEY: KeySize = KeySize::Md;
const BAR: KeySize = KeySize::Lg;
const BLUR: f32 = 4.0;
const RISE: f32 = 8.0;
const RESULTS_BLUR: f32 = 2.0;
const RESULTS_DELAY: f32 = 0.3;
const BAR_FADE: f32 = 0.4;
pub(crate) const INDICATOR: &str = "artisan-sidebar-search-indicator";
const ICON_SWAP: Transition = Transition {
    duration: Duration::from_millis(250),
    easing: CubicBezier::new(0.42, 0.0, 0.58, 1.0),
};

#[must_use]
pub(crate) fn bar(
    theme: &ArtisanTheme,
    editor: Element,
    indicator: Element,
    emit: Rc<dyn Fn(Event)>,
) -> Element {
    let content = Container::row()
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(indicator)
        .child(
            Container::column()
                .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                .child(editor)
                .build(),
        )
        .build();
    keyed_field(theme, content, new_thread_key(theme, emit))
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

fn new_thread_key(theme: &ArtisanTheme, emit: Rc<dyn Fn(Event)>) -> Element {
    field_key(
        theme,
        "artisan-sidebar-new-thread",
        "New thread",
        BAR,
        CursorIcon::Pointer,
        IconSize::Md.glyph(AssetId::TABLER_PENCIL_PLUS, POLAR_INK.to_reference_paint()),
        Rc::new(move || emit(Event::Navigate(Command::New))),
    )
}

#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "the search glyph pads only its right side, by the key's lip, so it centres on the key face"
)]
pub(crate) fn rail(theme: &ArtisanTheme, emit: &Rc<dyn Fn(Event)>) -> Element {
    let edge = RAIL_KEY.edge();
    let lip = key_lip(RAIL_KEY);
    let search = Rc::clone(emit);
    let create = Rc::clone(emit);
    let glyph = Container::new()
        .style(
            Style::new()
                .flex_grow(1.0)
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .padding_insets(aqua_core::Insets {
                    left: 0.0,
                    right: lip,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .child(IconSize::Md.glyph(
            AssetId::TABLER_SEARCH,
            theme.colors.text_muted.to_reference_paint(),
        ))
        .build()
        .exclude_from_hit_testing();
    let field = Container::new()
        .width(edge + lip)
        .height(edge)
        .style(Style::new().flex_shrink(0.0))
        .child(
            HitArea::new(
                "artisan-sidebar-rail-search",
                theme,
                Role::Button,
                "Search threads",
            )
            .child(Surface::Field.build(theme, vec![glyph]))
            .on_activate(move || search(Event::Search(true)))
            .build()
            .cursor(CursorIcon::Pointer),
        )
        .build();
    Container::row()
        .child(field)
        .child(field_key(
            theme,
            "artisan-sidebar-rail-new-thread",
            "New thread",
            RAIL_KEY,
            CursorIcon::Pointer,
            IconSize::Md.glyph(AssetId::TABLER_PENCIL_PLUS, POLAR_INK.to_reference_paint()),
            Rc::new(move || create(Event::Navigate(Command::New))),
        ))
        .build()
}

#[must_use]
pub(crate) const fn rail_width() -> f32 {
    2.0 * RAIL_KEY.edge() + key_lip(RAIL_KEY)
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
#[expect(
    clippy::disallowed_methods,
    reason = "the field grows out of the rail key, so its radius sits on the absolutely placed box that animates"
)]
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
    let height = BAR.edge();
    let top = (RAIL_KEY.edge() - height).mul_add(0.5, anchor.top);
    let reveal = ((progress - RESULTS_DELAY) / (1.0 - RESULTS_DELAY)).clamp(0.0, 1.0);
    let fill = (progress / BAR_FADE).min(1.0);
    let field = Container::new()
        .width((anchor.width - rail_width()).mul_add(progress, rail_width()))
        .height(height)
        .style(
            Style::new()
                .absolute_at(Some(anchor.left), Some(top), None, None)
                .radius(Length::Px(Radius::Field.px()))
                .clip(true),
        )
        .child(
            Container::column()
                .width(anchor.width)
                .style(
                    Style::new()
                        .absolute_at(Some(0.0), Some(0.0), None, None)
                        .opacity(fill),
                )
                .children(bar)
                .build(),
        )
        .build();
    let mut list = Style::new()
        .absolute_at(
            Some(anchor.left),
            Some(top + height + Space::S16.px()),
            None,
            Some(anchor.bottom),
        )
        .opacity(reveal)
        .transform(Transform2D::translate(0.0, RISE * (1.0 - reveal)));
    if reveal < 0.99 {
        list = list.content_blur(RESULTS_BLUR * (1.0 - reveal));
    }
    let list = Container::column()
        .width(anchor.width)
        .style(list)
        .child(
            Surface::Card
                .build(
                    theme,
                    vec![
                        Container::column()
                            .style(Style::new().flex_grow(1.0).min_height(Length::Pct(0.0)))
                            .children(results)
                            .build(),
                    ],
                )
                .style(Style::new().flex_grow(1.0).min_height(Length::Pct(0.0))),
        )
        .build();
    let escape = Rc::clone(&emit);
    let scope = Container::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .child(scrim(theme, progress, emit))
        .child(list)
        .child(field)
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

fn scrim(theme: &ArtisanTheme, progress: f32, emit: Rc<dyn Fn(Event)>) -> Element {
    let shade = theme.colors.black.at(Opacity::SettingsBackdrop).to_paint();
    let shade = Oklch {
        alpha: shade.alpha * progress,
        ..shade
    };
    let radius = BLUR * progress;
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            vec![
                DisplayItem::BackdropBlur { bounds, radius },
                DisplayItem::Rect {
                    bounds,
                    radius: 0.0,
                    fill: shade,
                    border_width: 0.0,
                    border_color: Oklch::TRANSPARENT,
                    shadow: None,
                },
            ]
        })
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
