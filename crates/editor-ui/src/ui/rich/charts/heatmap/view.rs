use super::{Heatmap, HeatmapData, Ramp};
use crate::ui::carved::face::Outline;
use crate::ui::chrome::card;
use crate::ui::kit::Space;
use crate::ui::rich::charts::keyboard::navigation_group;
use crate::ui::rich::charts::scale::{f32_of, f32_of_count, f64_of, reading};
use crate::ui::rich::charts::scene::{self, Probe, Shape};
use crate::ui::theme::{ArtisanTheme, Oklch, RadiusStep, RadiusTokens};
use aqua_core::{BackgroundPaint, InputEvent, Insets, NamedKey};
use aqua_text::FontWeight;
use aqua_ui::collection::List;
use aqua_ui::element::{Element, ui};
use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
use aqua_ui::style::{Length, Style};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TextRole {
    RowLabel,
    Value,
    Tick,
    Ramp,
}
pub(crate) type TextFactory = Rc<dyn Fn(TextRole, &str, f32, f32, FontWeight, Oklch) -> Element>;
pub(crate) type EmptyFactory = Rc<dyn Fn(&str) -> Element>;
pub(crate) type ReadoutFactory = Rc<dyn Fn(f32, &str, &str) -> Element>;
pub(crate) type NavigationFrame = Rc<dyn Fn(Element, aqua::style::Hsla) -> Element>;
pub(crate) type EnvelopeTextFactory = Rc<dyn Fn(&str, crate::ui::kit::TextRole, Oklch) -> Element>;

pub(crate) fn envelope(
    theme: &ArtisanTheme,
    title: Option<&str>,
    subtitle: Option<&str>,
    caption: Option<&str>,
    content: Element,
    text: &EnvelopeTextFactory,
) -> Element {
    use crate::ui::kit::{Spaced, TextRole as Type};
    let mut body = ui::Container::column().spaced(Space::S12).style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Px(0.0)),
    );
    if title.is_some() || subtitle.is_some() {
        let mut heading = ui::Container::column().spaced(Space::S2);
        if let Some(title) = title {
            heading = heading.child(text(title, Type::Title, theme.colors.text));
        }
        if let Some(subtitle) = subtitle {
            heading = heading.child(text(subtitle, Type::Label, theme.colors.text_muted));
        }
        body = body.child(heading.build());
    }
    body = body.child(content);
    if let Some(caption) = caption {
        body = body.child(text(caption, Type::Caption, theme.colors.text_muted));
    }
    body.build()
}

struct Entry {
    model: Arc<HeatmapData>,
    selected: Option<(usize, usize)>,
    plot: Probe,
    reveal: Option<usize>,
    reset: u64,
}

#[derive(Clone, Default)]
pub(crate) struct HeatmapState(Rc<RefCell<HashMap<String, Entry>>>);

impl HeatmapState {
    fn sync(&self, id: &str, model: &Heatmap) -> (Option<(usize, usize)>, Probe, u64) {
        let mut entries = self.0.borrow_mut();
        let entry = entries.entry(id.to_owned()).or_insert_with(|| Entry {
            model: Arc::clone(&model.0),
            selected: None,
            plot: Rc::new(Cell::new(None)),
            reveal: None,
            reset: 0,
        });
        if !Arc::ptr_eq(&entry.model, &model.0) {
            if *entry.model != *model.0 {
                entry.selected = None;
                entry.reveal = None;
                entry.reset = entry.reset.wrapping_add(1);
            }
            entry.model = Arc::clone(&model.0);
        }
        (entry.selected, Rc::clone(&entry.plot), entry.reset)
    }

    fn hover(&self, id: &str, row: usize, columns: usize, x: f32, y: f32) -> bool {
        let selected =
            (columns > 0 && (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)).then(|| {
                (
                    row,
                    super::super::scale::index_of(f64::from(x) * f64_of(columns)).min(columns - 1),
                )
            });
        let mut entries = self.0.borrow_mut();
        let Some(entry) = entries.get_mut(id) else {
            return false;
        };
        let changed = entry.selected != selected;
        entry.selected = selected;
        changed
    }

    fn leave(&self, id: &str, row: usize) -> bool {
        let mut entries = self.0.borrow_mut();
        let Some(entry) = entries.get_mut(id) else {
            return false;
        };
        if entry.selected.is_none_or(|(selected, _)| selected != row) {
            return false;
        }
        entry.selected = None;
        true
    }

    fn key(&self, id: &str, rows: usize, columns: usize, code: NamedKey, alt: bool) -> bool {
        let mut entries = self.0.borrow_mut();
        let Some(entry) = entries.get_mut(id) else {
            return false;
        };
        let count = rows.saturating_mul(columns);
        if count == 0 {
            return false;
        }
        let current = entry.selected.map(|(row, column)| row * columns + column);
        let next = match code {
            NamedKey::Escape | NamedKey::Backspace => None,
            NamedKey::Left if alt => None,
            NamedKey::Home => Some(0),
            NamedKey::End => Some(count - 1),
            NamedKey::Left | NamedKey::Up => {
                Some(current.map_or(0, |index| index.saturating_sub(1)))
            }
            NamedKey::Right | NamedKey::Down => {
                Some(current.map_or(0, |index| index.saturating_add(1).min(count - 1)))
            }
            NamedKey::Enter => Some(current.unwrap_or(0)),
            NamedKey::Tab
            | NamedKey::Delete
            | NamedKey::Insert
            | NamedKey::ContextMenu
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Function(_)
            | NamedKey::Unidentified => return false,
        };
        entry.selected = next.map(|index| (index / columns, index % columns));
        entry.reveal = next.map(|index| index / columns);
        true
    }
    pub(crate) fn pending_reveal(&self, id: &str) -> Option<(String, usize)> {
        let states = self.0.borrow();
        let entry = states.get(id)?;
        let index = entry.reveal?;
        Some((format!("{id}-rows-{}", entry.reset), index))
    }

    pub(crate) fn revealed(&self, id: &str, key: &str, index: usize) {
        if let Some(entry) = self.0.borrow_mut().get_mut(id)
            && key == format!("{id}-rows-{}", entry.reset)
            && entry.reveal == Some(index)
        {
            entry.reveal = None;
        }
    }

    pub(crate) fn remove(&self, id: &str) {
        self.0.borrow_mut().remove(id);
    }
}

impl Heatmap {
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "the heatmap view takes its text, empty, readout and navigation factories with its state"
    )]
    pub(crate) fn view(
        &self,
        id: &str,
        theme: &ArtisanTheme,
        states: HeatmapState,
        text: &TextFactory,
        empty: &EmptyFactory,
        readout: &ReadoutFactory,
        navigation_frame: &NavigationFrame,
        invalidate: &Rc<dyn Fn()>,
    ) -> Element {
        let (rows, columns) = (self.rows(), self.columns());
        let Some(ramp) = self.ramp else {
            return empty("No data to map");
        };
        let (selected, plot, reset) = states.sync(id, self);
        let theme = *theme;
        let model = self.clone();
        let row_states = states.clone();
        let row_id = id.to_owned();
        let row_text = Rc::clone(text);
        let row_invalidate = Rc::clone(invalidate);
        let height = theme.density.control_sm.max(theme.typography.size(36.0));
        let width = plot.get().map_or(480.0, |rect| rect.w);
        let cell_width = width / f32_of_count(columns);
        let list = List::new()
            .items(0..rows)
            .key(|row| *row)
            .virtualize()
            .estimated_row_height(Length::Px(height))
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Px(height * f32_of_count(rows.min(10)))),
            )
            .row(move |row| {
                let row = *row;
                let probe: Probe = Rc::new(Cell::new(None));
                let moving = Rc::clone(&probe);
                let state = row_states.clone();
                let key = row_id.clone();
                let invalidate = Rc::clone(&row_invalidate);
                let leaving = row_states.clone();
                let leave_key = row_id.clone();
                let leave_invalidate = Rc::clone(&row_invalidate);
                let selection = selected.filter(|(y, _)| *y == row).map(|(_, x)| x);
                let content = if columns <= 24 && cell_width >= theme.typography.size(28.0) {
                    ui::Canvas::new()
                        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
                        .on_paint(move |bounds| {
                            probe.set(Some(bounds));
                            Vec::new()
                        })
                        .child(
                            ramp.labeled_row(&model, &theme, &row_text, row, selection, cell_width),
                        )
                        .build()
                } else {
                    row_canvas(&model, &theme, ramp, row, selection, probe)
                };
                let plot = ui::Container::new()
                    .style(
                        Style::new()
                            .flex_grow(1.0)
                            .min_width(Length::Px(0.0))
                            .height(Length::Pct(100.0)),
                    )
                    .child(content)
                    .build()
                    .on_input(InputKind::PointerMove, EventPhase::Bubble, move |event| {
                        let RoutedInput::Native(InputEvent::PointerMove(pointer)) = &event.input
                        else {
                            return InputResponse::default();
                        };
                        let (x, y) = scene::fractions(&moving, pointer.position)
                            .unwrap_or((f32::NAN, f32::NAN));
                        let changed = state.hover(&key, row, columns, x, y);
                        if changed {
                            invalidate();
                        }
                        InputResponse::default()
                    })
                    .on_hover_change(move |hovered| {
                        if !hovered && leaving.leave(&leave_key, row) {
                            leave_invalidate();
                        }
                    });
                ui::Container::row()
                    .style(
                        Style::new()
                            .width(Length::Pct(100.0))
                            .height(Length::Px(height)),
                    )
                    .child(
                        ui::Container::new()
                            .style(
                                Style::new()
                                    .width(Length::Px(96.0))
                                    .min_width(Length::Px(0.0))
                                    .padding_insets(Insets {
                                        right: 8.0,
                                        ..Insets::default()
                                    }),
                            )
                            .child(row_text(
                                TextRole::RowLabel,
                                &model.y_label(row),
                                theme.typography.control_text,
                                height,
                                FontWeight::NORMAL,
                                theme.colors.text_muted,
                            ))
                            .build(),
                    )
                    .child(plot)
                    .build()
                    .with_key(format!("{row_id}-row-{row}"))
            })
            .build()
            .with_key(format!("{id}-rows-{reset}"));
        let budget = super::super::scale::index_of(f64::from(
            (width / theme.typography.size(46.0)).clamp(1.0, 24.0),
        ));
        let stride = columns.div_ceil(budget) | 1;
        let mut ticks = ui::Container::row().style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Px(theme.typography.size(26.0))),
        );
        for start in (0..columns).step_by(stride) {
            let span = stride.min(columns - start);
            let centered = span - usize::from(span.is_multiple_of(2));
            let column = start + (span - 1) / 2;
            ticks = ticks.child(
                ui::Container::new()
                    .style(
                        Style::new()
                            .width(Length::Pct(
                                100.0 * f32_of_count(centered) / f32_of_count(columns),
                            ))
                            .min_width(Length::Px(0.0))
                            .clip(true)
                            .align(aqua_ui::AlignItems::CENTER)
                            .justify(aqua_ui::JustifyContent::CENTER),
                    )
                    .child(text(
                        TextRole::Tick,
                        &self.x_label(column),
                        theme.typography.size(12.0),
                        theme.typography.size(18.0),
                        FontWeight::MEDIUM,
                        theme.colors.text_muted,
                    ))
                    .build(),
            );
        }
        let plot_probe = plot;
        let resize = Rc::clone(invalidate);
        let mut content = ui::Container::column()
            .width(Length::Pct(100.0))
            .child(
                ui::Container::new()
                    .style(Style::new().padding_insets(Insets {
                        left: 96.0,
                        ..Insets::default()
                    }))
                    .child(ticks.build())
                    .build(),
            )
            .child(list)
            .child(
                ui::Canvas::new()
                    .style(
                        Style::new()
                            .absolute_at(Some(96.0), Some(0.0), Some(0.0), None)
                            .height(Length::Px(1.0)),
                    )
                    .on_paint(move |bounds| {
                        scene::record_plot(&plot_probe, bounds, width, resize.as_ref());
                        Vec::new()
                    })
                    .build(),
            );
        let mut selection_label = None;
        if let Some((row, column)) = selected {
            let value = self.cell(row, column).map_or_else(
                || "–".to_owned(),
                |value| reading(value, self.unit.as_deref()),
            );
            let heading = format!("{} · {}", self.y_label(row), self.x_label(column));
            selection_label = Some(format!("{heading}: {value}"));
            content = content.child(readout(
                f32_of((f64_of(column) + 0.5) / f64_of(columns)),
                &heading,
                &value,
            ));
        }
        let mut label = "Heatmap. Arrows explore cells; Home and End select endpoints; Escape clears the reading.".to_owned();
        if let Some(selection) = &selection_label {
            label.push(' ');
            label.push_str(selection);
        }
        let keyboard = states;
        let key = id.to_owned();
        let keyboard_invalidate = Rc::clone(invalidate);
        let navigation = navigation_group(
            content.build(),
            id,
            label,
            selection_label,
            move |code, alt| {
                let handled = keyboard.key(&key, rows, columns, code, alt);
                if handled {
                    keyboard_invalidate();
                }
                handled
            },
        );
        let navigation = navigation_frame(navigation, theme.colors.ring.to_reference_paint());
        let (lo, hi) = match ramp {
            Ramp::Sequential { lo, hi } => (lo, hi),
            Ramp::Diverging { reach } => (-reach, reach),
        };
        let constant = hi <= lo;
        let low = if constant {
            reading(hi, self.unit.as_deref())
        } else {
            reading(lo, None)
        };
        let high = if constant {
            String::new()
        } else {
            reading(hi, self.unit.as_deref())
        };
        let count = if constant { 1 } else { 9 };
        let mut stops = ui::Container::row().style(Style::new().gap(Space::S2.px()));
        for step in 0..count {
            let t = f32_of_count(step) / 8.0;
            let position = if constant {
                ramp.position(hi)
            } else {
                match ramp {
                    Ramp::Sequential { .. } => t,
                    Ramp::Diverging { .. } => t.mul_add(2.0, -1.0),
                }
            };
            let (color, _) = ramp.colors(&theme, position);
            stops = stops.child(
                ui::Container::new()
                    .style(
                        Style::new()
                            .width(Length::Px(16.0))
                            .height(Length::Px(8.0))
                            .background_paint(color),
                    )
                    .radius(RadiusTokens::value(RadiusStep::X2s))
                    .build(),
            );
        }
        let ramp = ui::Container::row()
            .style(
                Style::new()
                    .gap(Space::S8.px())
                    .align(aqua_ui::AlignItems::CENTER)
                    .padding_insets(Insets {
                        left: 96.0,
                        ..Insets::default()
                    }),
            )
            .child(text(
                TextRole::Ramp,
                &low,
                12.0,
                16.0,
                FontWeight::MEDIUM,
                theme.colors.text_muted,
            ))
            .child(stops.build())
            .child(text(
                TextRole::Ramp,
                &high,
                12.0,
                16.0,
                FontWeight::MEDIUM,
                theme.colors.text_muted,
            ))
            .build();
        ui::Container::column()
            .style(Style::new().width(Length::Pct(100.0)).gap(Space::S8.px()))
            .child(navigation)
            .child(ramp)
            .build()
    }
}

fn row_canvas(
    model: &Heatmap,
    theme: &ArtisanTheme,
    ramp: Ramp,
    row: usize,
    selected: Option<usize>,
    probe: Probe,
) -> Element {
    let columns = f64_of(model.columns());
    let mut shapes = Vec::new();
    if let Some(cells) = model.values.get(row) {
        for column in 0..cells.len() {
            let Some(value) = model.cell(row, column) else {
                continue;
            };
            let x0 = f32_of(f64_of(column) / columns);
            let x1 = f32_of(f64_of(column + 1) / columns);
            let inset = (x1 - x0) * 0.05;
            let (color, _) = ramp.colors(theme, ramp.position(value));
            shapes.push(Shape::Tile {
                x0: x0 + inset,
                x1: x1 - inset,
                y0: 0.05,
                y1: 0.95,
                fill: color,
                rim: None,
            });
        }
    }
    if let Some(column) = selected {
        let x0 = f32_of(f64_of(column) / columns);
        let x1 = f32_of(f64_of(column + 1) / columns);
        shapes.push(Shape::Line {
            points: vec![(x0, 0.0), (x1, 0.0), (x1, 1.0), (x0, 1.0), (x0, 0.0)],
            width: 2.0,
            color: theme.colors.text.to_reference_paint(),
            dash: false,
        });
    }
    let scene = scene::Scene::of_shapes(shapes, scene::Clip::Bounds);
    ui::Canvas::new()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
        .on_paint(move |bounds| {
            probe.set(Some(bounds));
            scene.paint(bounds)
        })
        .build()
}

impl Ramp {
    fn labeled_row(
        self,
        model: &Heatmap,
        theme: &ArtisanTheme,
        text: &TextFactory,
        row: usize,
        selection: Option<usize>,
        cell_width: f32,
    ) -> Element {
        let columns = model.columns();
        let mut cells = ui::Container::row().style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        );
        for column in 0..columns {
            let value = model.cell(row, column);
            let (fill, ink) = value.map_or_else(
                || {
                    (
                        BackgroundPaint::Solid(theme.colors.raised.to_reference_paint()),
                        theme.colors.text_muted,
                    )
                },
                |v| self.colors(theme, self.position(v)),
            );
            let label = value.map_or_else(|| "–".to_owned(), |v| reading(v, None));
            let mut tile = ui::Container::new()
                .style(
                    Style::new()
                        .width(Length::Pct(100.0))
                        .height(Length::Pct(100.0))
                        .align(aqua_ui::AlignItems::CENTER)
                        .justify(aqua_ui::JustifyContent::CENTER)
                        .clip(true)
                        .background_paint(fill),
                )
                .radius(5.0)
                .child(Outline::of(theme).layer(5.0));
            if cell_width
                >= theme
                    .typography
                    .size(8.0_f32.mul_add(f32_of_count(label.chars().count()), 10.0))
            {
                tile = tile.child(text(
                    TextRole::Value,
                    &label,
                    theme.typography.size(13.0),
                    theme.typography.size(18.0),
                    FontWeight::MEDIUM,
                    if value == Some(0.0) {
                        ink.with_alpha(0.64)
                    } else {
                        ink
                    },
                ));
            }
            let mut frame = Style::new()
                .flex_grow(1.0)
                .width(Length::Px(0.0))
                .min_width(Length::Px(0.0))
                .height(Length::Pct(100.0))
                .padding(Length::Px(2.0));
            if selection == Some(column) {
                frame = frame.background_paint(BackgroundPaint::Solid(
                    theme.colors.text.to_reference_paint(),
                ));
            }
            cells = cells.child(
                ui::Container::new()
                    .style(frame)
                    .radius(7.0)
                    .child(tile.build())
                    .build(),
            );
        }
        cells.build()
    }

    fn colors(self, theme: &ArtisanTheme, position: f32) -> (BackgroundPaint, Oklch) {
        let t = position.abs();
        let (lightness, chroma, hue, depth) = if theme.colors.mode.is_dark() {
            match self {
                Self::Sequential { lo, .. } if lo == 0.0 && t == 0.0 => {
                    (0.435, 0.112, 261.0, 0.045)
                }
                Self::Sequential { .. } => {
                    let level = t.sqrt();
                    (
                        level.mul_add(0.265, 0.64),
                        0.155,
                        level.mul_add(-175.0, 271.0),
                        0.048,
                    )
                }
                Self::Diverging { .. } => (
                    t.mul_add(0.18, 0.69),
                    t.sqrt() * 0.17,
                    if position < 0.0 { 345.0 } else { 247.0 },
                    0.046,
                ),
            }
        } else {
            let lightness = t.mul_add(-0.50, 0.92);
            let (chroma, hue) = match self {
                Self::Sequential { .. } => (t.mul_add(0.096, 0.074), t.mul_add(154.0, 261.0)),
                Self::Diverging { .. } => (t * 0.145, if position < 0.0 { 345.0 } else { 247.0 }),
            };
            (
                lightness,
                chroma,
                hue,
                (lightness - 0.56).abs().mul_add(0.22, 0.049),
            )
        };
        let ink = if lightness > 0.56 {
            Oklch::new(0.14, 0.018, 245.0)
        } else {
            Oklch::new(0.99, 0.005, 245.0)
        };
        let top = Oklch::new(lightness - depth, chroma, hue + 5.0);
        let bottom = Oklch::new(lightness + depth, chroma * 0.78, hue - 8.0);
        (card::vertical(top, bottom), ink)
    }
}
