use super::super::kit::{self, Tone};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::ui::kit::{IconSize, Space, TextRole};
use crate::ui::rich::charts::finish;
use aqua_core::Insets;
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};
use editor_assets::AssetId;

use crate::ui::rich::charts::scene::{self, Shape};
use crate::ui::rich::narrative::callout::{GlyphFactory, text};
use crate::ui::theme::ArtisanTheme;

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum Figure {
    Number(f64),
    Text(String),
}

impl Figure {
    fn text(&self, signed: bool) -> String {
        match self {
            Self::Number(value) if signed && *value > 0.0 => {
                format!("+{}", kit::format_number(*value))
            }
            Self::Number(value) if signed && *value < 0.0 => {
                format!("−{}", kit::format_number(value.abs()))
            }
            Self::Number(value) => kit::format_number(*value),
            Self::Text(text) => text.trim().to_owned(),
        }
    }

    fn direction(&self) -> Option<Trend> {
        match self {
            Self::Number(value) if *value > 0.0 => Some(Trend::Up),
            Self::Number(value) if *value < 0.0 => Some(Trend::Down),
            Self::Number(_) => Some(Trend::Flat),
            Self::Text(text) => match text.trim().chars().next()? {
                '+' | '↑' | '▲' => Some(Trend::Up),
                '-' | '−' | '↓' | '▼' => Some(Trend::Down),
                _ => None,
            },
        }
    }
}

fn tiles<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Arc<[Tile]>, D::Error> {
    let tiles = Vec::<Tile>::deserialize(deserializer)?;
    Ok(tiles.into())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Trend {
    Up,
    Down,
    Flat,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Stats {
    #[serde(deserialize_with = "tiles")]
    tiles: Arc<[Tile]>,
}

#[derive(Clone, Default)]
pub(crate) struct StatsState(Rc<RefCell<HashMap<String, usize>>>);

impl StatsState {
    pub(crate) fn remove(&self, id: &str) {
        self.0.borrow_mut().remove(id);
    }
}

pub(crate) type HintFactory = Rc<dyn Fn(&ArtisanTheme, &str, &str, f32) -> Element>;

impl Stats {
    pub(crate) fn resident_bytes(&self) -> usize {
        let figure = |value: &Figure| match value {
            Figure::Text(text) => text.capacity(),
            Figure::Number(_) => 0,
        };
        size_of::<Self>()
            + size_of_val(self.tiles.as_ref())
            + self
                .tiles
                .iter()
                .map(|tile| {
                    tile.label.capacity()
                        + figure(&tile.value)
                        + tile.delta.as_ref().map_or(0, figure)
                        + size_of_val(tile.sparkline.0.as_ref())
                        + kit::retained_optional(tile.hint.as_ref())
                })
                .sum::<usize>()
    }
    pub(crate) fn view(
        &self,
        id: String,
        theme: &ArtisanTheme,
        states: &StatsState,
        glyph: &GlyphFactory,
        hint: &HintFactory,
        invalidate: &Rc<dyn Fn()>,
    ) -> Element {
        let theme = *theme;
        let states = states.clone();
        let glyph = Rc::clone(glyph);
        let hint = Rc::clone(hint);
        let invalidate = Rc::clone(invalidate);
        let tiles = Arc::clone(&self.tiles);
        let count = self.tiles.len();
        let key = id.clone();
        let strip = move |range: std::ops::Range<usize>| {
            Strip {
                id: &id,
                tiles: &tiles,
                theme: &theme,
                states: &states,
                glyph: &glyph,
                hint: &hint,
                invalidate: &invalidate,
            }
            .view(range)
        };
        if count <= 12 {
            return strip(0..count).with_key(key);
        }
        let height = theme.typography.size(110.0);
        aqua_ui::collection::List::new()
            .items(0..count.div_ceil(3))
            .key(|row| *row)
            .virtualize()
            .estimated_row_height(Length::Px(height))
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Px(height * 4.0)),
            )
            .row(move |row| strip((*row * 3)..((*row + 1) * 3).min(count)))
            .build()
            .with_key(key)
    }
}

struct Strip<'a> {
    id: &'a str,
    tiles: &'a [Tile],
    theme: &'a ArtisanTheme,
    states: &'a StatsState,
    glyph: &'a GlyphFactory,
    hint: &'a HintFactory,
    invalidate: &'a Rc<dyn Fn()>,
}

impl Strip<'_> {
    #[expect(
        clippy::too_many_lines,
        reason = "one stats view laying out each visible tile"
    )]
    fn view(self, range: std::ops::Range<usize>) -> Element {
        let Self {
            id,
            tiles,
            theme,
            states,
            glyph,
            hint,
            invalidate,
        } = self;
        let hovered = states
            .0
            .borrow()
            .get(id)
            .copied()
            .filter(|index| range.contains(index));
        let mut strip = ui::Container::row().style(
            Style::new()
                .width(Length::Pct(100.0))
                .wrap(true)
                .gap(Space::S8.px()),
        );
        for index in range {
            let tile = &tiles[index];
            let tone = tile.tone();
            let color = match tone {
                Tone::Success => theme.colors.banner_success.text,
                Tone::Danger => theme.colors.banner_error.text,
                Tone::Neutral | Tone::Info | Tone::Warning | Tone::Accent => {
                    theme.colors.text_muted
                }
            };
            let face = *theme;
            let surface = scene::Scene::drawn(
                move |(w, h)| {
                    let mut items = Vec::with_capacity(2);
                    finish::tile(
                        &face,
                        aqua_core::Rect {
                            x: 0.0,
                            y: 0.0,
                            w,
                            h,
                        },
                        12.0,
                        finish::series(&face, index),
                        0.12,
                        &mut items,
                    );
                    items
                },
                scene::Clip::Bounds,
            );
            let mut cell = ui::Canvas::new()
                .layout("column")
                .gap(Space::S4.px())
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .width(Length::Px(136.0))
                        .min_width(Length::Px(136.0))
                        .padding_insets(Insets::uniform(Space::S16.px())),
                )
                .scroll_stable()
                .on_paint(move |bounds| surface.paint(bounds))
                .child(text(
                    theme,
                    &tile.value.text(false),
                    TextRole::Heading,
                    theme.colors.text,
                ))
                .child(text(
                    theme,
                    &tile.label,
                    TextRole::Label,
                    theme.colors.text.with_alpha(0.87),
                ));
            if tile.delta.is_some() || tile.sparkline.len() >= 2 {
                let mut row = ui::Container::row().gap(Space::S8.px()).style(
                    Style::new()
                        .align(aqua_ui::AlignItems::CENTER)
                        .width(Length::Pct(100.0)),
                );
                if let Some(delta) = &tile.delta {
                    let icon = match tile.trend() {
                        Some(Trend::Up) => AssetId::TABLER_CHEVRON_UP,
                        Some(Trend::Down) => AssetId::TABLER_CHEVRON_DOWN,
                        _ => AssetId::TABLER_MINUS,
                    };
                    row = row.child(
                        ui::Container::row()
                            .gap(Space::S2.px())
                            .style(
                                Style::new()
                                    .align(aqua_ui::AlignItems::CENTER)
                                    .padding_insets(Insets {
                                        left: 4.0,
                                        right: 6.0,
                                        top: 2.0,
                                        bottom: 2.0,
                                    })
                                    .background_paint(aqua_core::BackgroundPaint::Solid(
                                        theme
                                            .colors
                                            .background
                                            .with_alpha(0.83)
                                            .to_reference_paint(),
                                    )),
                            )
                            .radius(6.0)
                            .child(glyph(icon, IconSize::Sm.px(), color.to_reference_paint()))
                            .child(text(theme, &delta.text(true), TextRole::Caption, color))
                            .build(),
                    );
                }
                if tile.sparkline.len() >= 2 {
                    let data = Arc::clone(&tile.sparkline.0);
                    let color = theme.colors.text.with_alpha(0.96).to_reference_paint();
                    let spark_scene = scene::Scene::drawn(
                        move |size| {
                            let line = Shape::Line {
                                points: Sparkline::points(&data, size.0),
                                width: 1.5,
                                color,
                                dash: false,
                            };
                            scene::shape_items(size, &[line])
                        },
                        scene::Clip::Overflow,
                    );
                    let spark = ui::Canvas::new()
                        .height(22.0)
                        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                        .on_paint(move |bounds| spark_scene.paint(bounds))
                        .build();
                    row = row.child(spark);
                }
                cell = cell.child(row.build());
            }
            if hovered == Some(index)
                && let Some(content) = tile.hint()
            {
                cell = cell.child(hint(theme, tile.label.trim(), content, Space::S16.px()));
            }
            let mut cell = cell.build().with_key(format!("{id}-tile-{index}"));
            if tile.hint().is_some() {
                let state = states.clone();
                let key = id.to_owned();
                let invalidate = Rc::clone(invalidate);
                cell = cell.on_hover_change(move |over| {
                    let mut state = state.0.borrow_mut();
                    if over {
                        state.insert(key.clone(), index);
                    } else if state.get(&key) == Some(&index) {
                        state.remove(&key);
                    }
                    drop(state);
                    invalidate();
                });
            }
            strip = strip.child(cell);
        }
        strip.build()
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Tile {
    label: String,
    value: Figure,
    #[serde(default)]
    delta: Option<Figure>,
    #[serde(default)]
    trend: Option<Trend>,
    #[serde(default)]
    good: Option<Trend>,
    #[serde(default)]
    sparkline: Sparkline,
    #[serde(default)]
    hint: Option<String>,
}

impl Tile {
    fn trend(&self) -> Option<Trend> {
        self.trend
            .or_else(|| self.delta.as_ref().and_then(Figure::direction))
    }

    fn tone(&self) -> Tone {
        let good = match self.good {
            Some(Trend::Down) => Trend::Down,
            _ => Trend::Up,
        };
        match self.trend() {
            None | Some(Trend::Flat) => Tone::Neutral,
            Some(trend) if trend == good => Tone::Success,
            Some(_) => Tone::Danger,
        }
    }

    fn hint(&self) -> Option<&str> {
        self.hint
            .as_deref()
            .map(str::trim)
            .filter(|hint| !hint.is_empty())
    }
}

#[derive(Debug, Default)]
struct Sparkline(Arc<[f32]>);

impl Sparkline {
    fn points(values: &[f32], width: f32) -> Vec<(f32, f32)> {
        use crate::ui::rich::charts::scale::{extrema, f32_of, f64_of, index_of};
        let mut result = Vec::new();
        let fraction = |index: usize| f64_of(index) / f64_of(values.len() - 1);
        extrema(
            values.len(),
            |index| {
                let column = index_of(fraction(index) * f64::from(width));
                let value = f64::from(values[index]);
                (column, value, value)
            },
            |index| result.push((f32_of(fraction(index)), 1.0 - values[index])),
        );
        result
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "0..=1 fractions fit an f32"
    )]
    fn normalize(values: &[f64]) -> Self {
        let scale = values
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .fold(0.0_f64, |scale, value| scale.max(value.abs()))
            .max(f64::MIN_POSITIVE);
        let (low, high) = values
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .map(|value| value / scale)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                (low.min(value), high.max(value))
            });
        let span = high - low;
        Self(
            values
                .iter()
                .copied()
                .filter(|value| value.is_finite())
                .map(|value| {
                    if span > 0.0 {
                        ((value / scale - low) / span) as f32
                    } else {
                        0.0
                    }
                })
                .collect(),
        )
    }
}

impl<'de> Deserialize<'de> for Sparkline {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let values = Vec::<f64>::deserialize(deserializer)?;
        Ok(Self::normalize(&values))
    }
}

#[cfg(test)]
#[path = "../../../../tests/ui/rich/data/stats.rs"]
mod tests;
