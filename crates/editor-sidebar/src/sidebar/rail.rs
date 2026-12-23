use std::{
    f32::consts::{PI, TAU},
    time::Duration,
};
use web_time::Instant;

use aqua::style::Hsla;
use aqua_ui::{
    element::{Container, Element},
    style::{Absolute, Length, Style},
};
use editor_assets::AssetId;

use editor_ui::picker_motion::smooth_out;

const ICON_SIZE: f32 = editor_ui::kit::IconSize::Lg.px();
const UNIT: f32 = ICON_SIZE / 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Home,
    Pen,
    Bag,
    Laptop,
    Bars,
}

impl Glyph {
    const fn animation(self) -> Option<(usize, Duration)> {
        match self {
            Self::Pen => Some((0, Duration::from_millis(1000))),
            Self::Bag => Some((1, Duration::from_millis(950))),
            Self::Bars => Some((2, Duration::from_millis(1200))),
            Self::Home | Self::Laptop => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct RailMotion {
    started: [Option<Instant>; 3],
}

impl RailMotion {
    pub fn play(&mut self, glyph: Glyph, now: Instant) -> bool {
        let Some((index, duration)) = glyph.animation() else {
            return false;
        };
        let slot = &mut self.started[index];
        if slot.is_some_and(|started| now.saturating_duration_since(started) < duration) {
            return false;
        }
        *slot = Some(now);
        true
    }

    pub fn progress(&self, glyph: Glyph, now: Instant) -> Option<f32> {
        let (index, duration) = glyph.animation()?;
        self.started[index].map(|started| {
            (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32()).min(1.0)
        })
    }

    pub fn animating(&self, now: Instant) -> bool {
        [Glyph::Pen, Glyph::Bag, Glyph::Bars]
            .into_iter()
            .any(|glyph| self.progress(glyph, now).is_some_and(|p| p < 1.0))
    }
}

#[derive(Clone, Copy)]
struct Layer {
    asset: AssetId,
    dx: f32,
    dy: f32,
    sx: f32,
    sy: f32,
    angle: f32,
    opacity: f32,
}
impl Layer {
    fn new(asset: AssetId) -> Self {
        Self {
            asset,
            dx: 0.0,
            dy: 0.0,
            sx: 1.0,
            sy: 1.0,
            angle: 0.0,
            opacity: 1.0,
        }
    }
}

const CELLS: [[AssetId; 5]; 3] = [
    [
        AssetId::ARTISAN_RAIL_BARS_C1R1,
        AssetId::ARTISAN_RAIL_BARS_C1R2,
        AssetId::ARTISAN_RAIL_BARS_C1R3,
        AssetId::ARTISAN_RAIL_BARS_C1R4,
        AssetId::ARTISAN_RAIL_BARS_C1R5,
    ],
    [
        AssetId::ARTISAN_RAIL_BARS_C2R1,
        AssetId::ARTISAN_RAIL_BARS_C2R2,
        AssetId::ARTISAN_RAIL_BARS_C2R3,
        AssetId::ARTISAN_RAIL_BARS_C2R4,
        AssetId::ARTISAN_RAIL_BARS_C2R5,
    ],
    [
        AssetId::ARTISAN_RAIL_BARS_C3R1,
        AssetId::ARTISAN_RAIL_BARS_C3R2,
        AssetId::ARTISAN_RAIL_BARS_C3R3,
        AssetId::ARTISAN_RAIL_BARS_C3R4,
        AssetId::ARTISAN_RAIL_BARS_C3R5,
    ],
];

fn layers(glyph: Glyph, progress: Option<f32>) -> Vec<Layer> {
    let p = progress.unwrap_or(1.0);
    match glyph {
        Glyph::Home => vec![Layer::new(AssetId::TABLER_FILE_SPARK)],
        Glyph::Pen => {
            let strokes = (3.0 * TAU * p).sin() * (PI * p).sin();
            let mut nib = Layer::new(AssetId::ARTISAN_RAIL_PEN_NIB);
            nib.dx = 2.2 * (TAU * p).sin() * UNIT;
            nib.dy = -1.5 * strokes * UNIT;
            nib.angle = -0.12 * strokes;
            vec![Layer::new(AssetId::ARTISAN_RAIL_PEN_PAGE), nib]
        }
        Glyph::Bag => {
            let squash = (PI * (p / 0.5).min(1.0)).sin();
            let mut body = Layer::new(AssetId::ARTISAN_RAIL_BAG_BODY);
            body.sx = 0.05_f32.mul_add(squash, 1.0);
            body.sy = 0.07_f32.mul_add(-squash, 1.0);
            let mut handle = body;
            handle.asset = AssetId::ARTISAN_RAIL_BAG_HANDLE;
            let mut result = vec![body, handle];
            if progress.is_some() {
                for (asset, leaves, x, y) in [
                    (AssetId::ARTISAN_RAIL_BAG_ITEM_SPARK, 0.0, 0.0, -11.0),
                    (AssetId::ARTISAN_RAIL_BAG_ITEM_DOT, 0.15, -9.0, -7.5),
                    (AssetId::ARTISAN_RAIL_BAG_ITEM_GEM, 0.3, 9.0, -7.0),
                ] {
                    let flight = ((p - leaves) / 0.6).clamp(0.0, 1.0);
                    let opacity = (flight / 0.15).min((1.0 - flight) / 0.4).clamp(0.0, 1.0);
                    if opacity <= 0.0 {
                        continue;
                    }
                    let mut layer = Layer::new(asset);
                    layer.dx = x * smooth_out(flight) * UNIT;
                    layer.dy = y * smooth_out(flight) * UNIT;
                    layer.sx = 0.6_f32.mul_add((flight / 0.3).min(1.0), 0.4);
                    layer.sy = layer.sx;
                    layer.opacity = opacity;
                    result.push(layer);
                }
            }
            result
        }
        Glyph::Laptop => vec![Layer::new(AssetId::TABLER_DEVICE_LAPTOP)],
        Glyph::Bars => {
            let envelope = (p * 4.0).min((1.0 - p) * 4.0).clamp(0.0, 1.0);
            let mut result = Vec::new();
            for ((cells, rest), (beats, phase)) in
                CELLS
                    .iter()
                    .zip([5.0_f32, 3.0, 4.0])
                    .zip([(2.0_f32, 0.0), (2.7, 2.1), (2.3, 4.2)])
            {
                let angle = (TAU * beats).mul_add(p, phase);
                let wave = 0.5_f32.mul_add((2.7 * angle).sin(), angle.sin()) / 1.5;
                let level = (2.4 * envelope).mul_add(wave, rest).round().clamp(1.0, 5.0);
                for (rank, cell) in (1_u8..).zip(cells.iter()) {
                    if f32::from(rank) <= level {
                        result.push(Layer::new(*cell));
                    }
                }
            }
            result
        }
    }
}

fn icon(glyph: Glyph, progress: Option<f32>, color: Hsla) -> Element {
    sized_icon(glyph, progress, color, ICON_SIZE)
}

#[must_use]
pub fn destination(glyph: Glyph, color: Hsla, edge: f32) -> Element {
    sized_icon(glyph, None, color, edge)
}

fn sized_icon(glyph: Glyph, progress: Option<f32>, color: Hsla, edge: f32) -> Element {
    let mut root = Container::new().width(edge).height(edge);
    for layer in layers(glyph, progress) {
        let source: std::sync::Arc<str> = editor_assets::get(layer.asset).source.into();
        root = root.child(
            aqua_ui::element::Canvas::new()
                .width(edge)
                .height(edge)
                .style(Style::new().absolute(Absolute {
                    left: aqua_ui::style::Offset::ZERO,
                    top: aqua_ui::style::Offset::ZERO,
                    right: aqua_ui::style::Offset::Auto,
                    bottom: aqua_ui::style::Offset::Auto,
                }))
                .on_paint(move |bounds| {
                    vec![aqua_core::DisplayItem::TransformedSvg {
                        bounds,
                        source: std::sync::Arc::clone(&source),
                        tint: color,
                        opacity: layer.opacity,
                        transform: aqua_core::scene::SvgTransform {
                            scale: aqua_core::Point::new(layer.sx, layer.sy),
                            translation: aqua_core::Point::new(layer.dx, layer.dy),
                            rotation_radians: layer.angle,
                        },
                    }]
                })
                .build(),
        );
    }
    root.style(
        Style::new()
            .width(Length::Px(edge))
            .height(Length::Px(edge)),
    )
    .build()
}

fn destinations(screen: &editor_core::Screen) -> [(Glyph, &'static str, &'static str, bool); 4] {
    use editor_core::Screen;
    [
        (
            Glyph::Pen,
            "sidebar-new-thread",
            "New thread",
            matches!(screen, Screen::NewThread { .. }),
        ),
        (
            Glyph::Bag,
            "sidebar-marketplace",
            "Marketplace",
            matches!(screen, Screen::Marketplace),
        ),
        (
            Glyph::Laptop,
            "sidebar-computers",
            "Computers",
            matches!(screen, Screen::Computers | Screen::RemoteDesktop { .. }),
        ),
        (
            Glyph::Bars,
            "sidebar-usage",
            "Usage",
            matches!(screen, Screen::Usage),
        ),
    ]
}

pub(crate) fn build(
    sidebar: &super::controller::Sidebar,
    core: &editor_core::Core,
    theme: &editor_ui::theme::ArtisanTheme,
    now: Instant,
    emit: &std::rc::Rc<dyn Fn(super::view::ViewAction)>,
) -> Element {
    use super::view::ViewAction;
    use aqua_core::Role;
    use aqua_ui::{AlignItems, JustifyContent};
    use editor_core::Screen;
    use editor_ui::kit::{HitArea, Hover, IconButtonSize, Radius, Space, Spaced, live};

    let items = destinations(core.workspace_screen());
    let edge = IconButtonSize::Md.edge();
    let mut destinations = Container::column()
        .spaced(Space::S4)
        .style(Style::new().align(AlignItems::CENTER));
    for (glyph, id, label, selected) in items {
        if core.account().is_local() && matches!(glyph, Glyph::Laptop) {
            continue;
        }
        let action = std::rc::Rc::clone(emit);
        let hover = std::rc::Rc::clone(emit);
        let color = if selected {
            theme.colors.text
        } else {
            theme.colors.text_muted
        };
        let face = Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER),
            )
            .child(icon(
                glyph,
                sidebar.rail_motion.progress(glyph, now),
                color.to_reference_paint(),
            ))
            .build();
        let button = HitArea::new(id, theme, Role::Button, label)
            .child(live::layer(
                Hover::Neutral,
                theme,
                Radius::Field.px(),
                false,
            ))
            .child(face)
            .on_activate(move || match glyph {
                Glyph::Home | Glyph::Pen => action(ViewAction::NewThread(None)),
                Glyph::Bag => action(ViewAction::Navigate(Screen::Marketplace)),
                Glyph::Laptop => action(ViewAction::Navigate(Screen::Computers)),
                Glyph::Bars => action(ViewAction::Navigate(Screen::Usage)),
            })
            .build()
            .style(Radius::Field.style())
            .aria_selected(selected)
            .on_hover_change(move |hovered| {
                if hovered {
                    hover(ViewAction::RailHover(glyph));
                }
            });
        destinations = destinations.child(
            Container::new()
                .width(edge)
                .height(edge)
                .style(Style::new().flex_shrink(0.0))
                .child(button)
                .build(),
        );
    }
    Container::new()
        .width(super::geometry::RAIL_WIDTH)
        .height(Length::Pct(100.0))
        .layout("column")
        .padded(Space::S4)
        .style(Style::new().flex_shrink(0.0).align(AlignItems::CENTER))
        .child(destinations.build())
        .build()
        .with_key("artisan-desktop-rail")
}
