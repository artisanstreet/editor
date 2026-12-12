use super::{GROUP_HEADER, Tree, treemap};
use crate::ui::chrome::card;
use crate::ui::kit::Space;
use crate::ui::rich::charts::finish;
use crate::ui::rich::charts::keyboard::navigation_group;
use crate::ui::rich::charts::scale::percent;
use crate::ui::rich::charts::scene::{self, Probe};
use crate::ui::rich::kit::{format_number, with_unit};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{
    BackgroundPaint, CornerRadii, DisplayItem, Hsla, InputEvent, Insets, NamedKey, Point, Rect,
};
use aqua_ui::element::{Element, ui};
use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
use aqua_ui::style::{Length, Style};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct PartLabel {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub stacked: bool,
    pub name: String,
    pub value: Option<String>,
}
pub(crate) type LabelFactory = Rc<dyn Fn(PartLabel) -> Element>;
pub(crate) type ReadoutFactory =
    Rc<dyn Fn(bool, f32, &str, Vec<(Option<Hsla>, String, String)>) -> Element>;
pub(crate) type TrailFactory = Rc<dyn Fn(Vec<(usize, String, bool)>, Rc<dyn Fn(usize)>) -> Element>;
pub(crate) type ClickFactory = Rc<dyn Fn(Element, Rc<dyn Fn(Point)>) -> Element>;
pub(crate) type NavigationFrame = Rc<dyn Fn(Element, Hsla) -> Element>;
pub(crate) struct Services {
    pub label: LabelFactory,
    pub readout: ReadoutFactory,
    pub trail: TrailFactory,
    pub click: ClickFactory,
    pub navigation: NavigationFrame,
}

#[derive(Clone, Debug)]
struct Part {
    node: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    group: bool,
    target: Option<usize>,
}
impl Part {
    fn contains(&self, x: f32, y: f32, height: f32) -> bool {
        let h = if self.group {
            self.h.min(GROUP_HEADER / height)
        } else {
            self.h
        };
        (self.x..=self.x + self.w).contains(&x) && (self.y..=self.y + h).contains(&y)
    }
}
struct Geometry {
    focus: usize,
    levels: usize,
    width: f32,
    height: f32,
    parts: Arc<[Part]>,
    nodes: Arc<[usize]>,
}
struct Entry {
    tree: Arc<Tree>,
    focus: usize,
    hover: Option<usize>,
    probe: Probe,
    geometry: Option<Arc<Geometry>>,
}
#[derive(Clone, Default)]
pub(crate) struct HierarchyState(Rc<RefCell<HashMap<String, Entry>>>);
impl HierarchyState {
    fn sync(&self, id: &str, tree: &Arc<Tree>) -> (usize, Option<usize>, Probe) {
        let mut states = self.0.borrow_mut();
        let entry = states.entry(id.to_owned()).or_insert_with(|| Entry {
            tree: Arc::clone(tree),
            focus: 0,
            hover: None,
            probe: Rc::new(Cell::new(None)),
            geometry: None,
        });
        if !Arc::ptr_eq(&entry.tree, tree) {
            if *entry.tree != **tree {
                entry.geometry = None;
                entry.focus = 0;
                entry.hover = None;
            }
            entry.tree = Arc::clone(tree);
        }
        (entry.focus, entry.hover, Rc::clone(&entry.probe))
    }
    fn geometry(&self, id: &str, tree: &Tree, levels: usize, width: f32) -> Arc<Geometry> {
        let mut states = self.0.borrow_mut();
        let entry = states
            .get_mut(id)
            .unwrap_or_else(|| panic!("invariant: hierarchy {id} is synced before its geometry"));
        if let Some(geometry) = &entry.geometry
            && geometry.focus == entry.focus
            && geometry.levels == levels
            && geometry.width.to_bits() == width.to_bits()
        {
            return Arc::clone(geometry);
        }
        let focus = entry.focus;
        let height = 340.0;
        let parts = treemap(tree, focus, levels, width, height)
            .into_iter()
            .map(|cell| Part {
                node: cell.node,
                x: cell.rect.x / width,
                y: cell.rect.y / height,
                w: cell.rect.w / width,
                h: cell.rect.h / height,
                group: cell.group,
                target: (!tree.node(cell.node).children.is_empty()).then_some(cell.node),
            })
            .collect::<Vec<_>>();
        let parts: Arc<[Part]> = parts.into();
        let mut seen = HashSet::new();
        let nodes = std::iter::once(focus)
            .chain(parts.iter().map(|part| part.node))
            .filter(|node| seen.insert(*node))
            .collect();
        let geometry = Arc::new(Geometry {
            focus,
            levels,
            width,
            height,
            parts,
            nodes,
        });
        entry.geometry = Some(Arc::clone(&geometry));
        geometry
    }
    fn hover(&self, id: &str, value: Option<usize>) -> bool {
        let mut states = self.0.borrow_mut();
        let Some(entry) = states.get_mut(id) else {
            return false;
        };
        let changed = entry.hover != value;
        entry.hover = value;
        changed
    }
    fn zoom(&self, id: &str, node: usize) -> bool {
        let mut states = self.0.borrow_mut();
        let Some(entry) = states.get_mut(id) else {
            return false;
        };
        if entry.focus == node {
            return false;
        }
        entry.focus = node;
        entry.hover = None;
        true
    }
    fn key(&self, id: &str, nodes: &[usize], code: NamedKey, alt: bool) -> bool {
        let mut states = self.0.borrow_mut();
        let Some(entry) = states.get_mut(id) else {
            return false;
        };
        let current = entry
            .hover
            .and_then(|node| nodes.iter().position(|candidate| *candidate == node));
        let target = match code {
            NamedKey::Escape => Some(0),
            NamedKey::Backspace => Some(entry.tree.node(entry.focus).parent.unwrap_or(0)),
            NamedKey::Left if alt => Some(entry.tree.node(entry.focus).parent.unwrap_or(0)),
            NamedKey::Enter if !nodes.is_empty() => {
                let node = nodes[current.unwrap_or(0)];
                Some(if node == entry.focus {
                    entry.tree.node(entry.focus).parent.unwrap_or(0)
                } else {
                    node
                })
            }
            NamedKey::Home if !nodes.is_empty() => {
                entry.hover = Some(nodes[0]);
                return true;
            }
            NamedKey::End if !nodes.is_empty() => {
                entry.hover = nodes.last().copied();
                return true;
            }
            NamedKey::Left | NamedKey::Up if !nodes.is_empty() => {
                entry.hover = Some(nodes[current.map_or(0, |n| n.saturating_sub(1))]);
                return true;
            }
            NamedKey::Right | NamedKey::Down if !nodes.is_empty() => {
                entry.hover = Some(nodes[current.map_or(0, |n| (n + 1).min(nodes.len() - 1))]);
                return true;
            }
            NamedKey::Enter
            | NamedKey::Tab
            | NamedKey::Delete
            | NamedKey::Insert
            | NamedKey::ContextMenu
            | NamedKey::Left
            | NamedKey::Right
            | NamedKey::Up
            | NamedKey::Down
            | NamedKey::Home
            | NamedKey::End
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Function(_)
            | NamedKey::Unidentified => return false,
        };
        if let Some(node) = target
            && entry.focus != node
        {
            entry.focus = node;
            entry.hover = None;
        }
        true
    }
    pub(crate) fn remove(&self, id: &str) {
        self.0.borrow_mut().remove(id);
    }
}

fn node_color(theme: &ArtisanTheme, tree: &Tree, focus: usize, node: usize) -> Oklch {
    const OFFSETS: [f32; 6] = [-26.0, 20.0, 0.0, 36.0, -40.0, 10.0];
    let series = finish::series(theme, tree.branch(focus, node).unwrap_or(0));
    let current = tree.node(node);
    if current.parent == Some(focus) {
        return series;
    }
    let base = series.to_paint();
    let offset = OFFSETS[current.sibling % OFFSETS.len()];
    Oklch::new(base.l, base.c, (base.h + offset).rem_euclid(360.0))
}

fn paint(
    bounds: Rect,
    theme: &ArtisanTheme,
    tree: &Tree,
    geometry: &Geometry,
    hover: Option<usize>,
) -> Vec<DisplayItem> {
    let mut items = Vec::with_capacity(geometry.parts.len() * 2);
    for part in geometry.parts.iter() {
        let pad = 1.5;
        let rect = Rect {
            x: bounds.w.mul_add(part.x, bounds.x) + pad,
            y: bounds.h.mul_add(part.y, bounds.y) + pad,
            w: bounds.w.mul_add(part.w, -(pad * 2.0)).max(0.0),
            h: bounds.h.mul_add(part.h, -(pad * 2.0)).max(0.0),
        };
        if rect.w <= 0.0 || rect.h <= 0.0 {
            continue;
        }
        let selected = hover == Some(part.node);
        let radius = if part.group { 9.0_f32 } else { 6.0_f32 };
        let radius = radius.min(rect.w.min(rect.h) * 0.5);
        let corners = CornerRadii::uniform(radius);
        let series = node_color(theme, tree, geometry.focus, part.node);
        if part.group || rect.w < 24.0 || rect.h < 18.0 {
            let background = if part.group && theme.colors.mode.is_dark() {
                let hue = series.to_paint().h;
                card::vertical(Oklch::new(0.45, 0.15, hue), Oklch::new(0.32, 0.11, hue))
            } else {
                BackgroundPaint::Solid(
                    series
                        .with_alpha(if part.group { 0.18 } else { 0.65 })
                        .to_reference_paint(),
                )
            };
            items.push(DisplayItem::BackgroundPaint {
                bounds: rect,
                corners,
                background,
            });
            if part.group {
                items.extend(crate::ui::carved::face::Outline::of(theme).item(rect, radius));
            }
        } else {
            let shade = if selected { 0.0 } else { 0.1 };
            finish::tile(theme, rect, radius, series, shade, &mut items);
        }
        if selected {
            items.push(DisplayItem::HslaBorder {
                bounds: rect,
                corners,
                widths: Insets::uniform(1.5),
                color: theme.colors.text.with_alpha(0.8).to_reference_paint(),
                dashed: false,
            });
        }
    }
    items
}
fn reading(size: f64, unit: Option<&str>) -> String {
    with_unit(&format_number(size), unit)
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the hierarchy view takes its tree, unit, levels, state and services"
)]
pub(crate) fn view(
    id: String,
    theme: &ArtisanTheme,
    tree: &Arc<Tree>,
    unit: Option<&String>,
    levels: usize,
    state: HierarchyState,
    services: &Services,
    invalidate: &Rc<dyn Fn()>,
) -> Element {
    let theme = *theme;
    let (focus, hover, probe) = state.sync(&id, tree);
    let width = probe.get().map_or(640.0, |bounds| bounds.w.max(1.0));
    let geometry = state.geometry(&id, tree, levels, width);
    let height = geometry.height;
    let draw_geometry = Arc::clone(&geometry);
    let draw_tree = Arc::clone(tree);
    let draw_probe = Rc::clone(&probe);
    let resize = Rc::clone(invalidate);
    let scene = scene::Scene::drawn(
        move |(w, h)| {
            paint(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                },
                &theme,
                &draw_tree,
                &draw_geometry,
                hover,
            )
        },
        scene::Clip::Bounds,
    );
    let canvas = ui::Canvas::new()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), None, None)
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
        .on_paint(move |bounds| {
            scene::record_plot(&draw_probe, bounds, width, resize.as_ref());
            scene.paint(bounds)
        })
        .build();
    let mut plot = ui::Container::new()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
        .child(canvas);
    for part in geometry.parts.iter() {
        let w = part.w * width;
        let h = part.h * height;
        if w < theme.typography.size(42.0) || h < theme.typography.size(21.0) {
            continue;
        }
        let node = tree.node(part.node);
        let stacked = !part.group && h >= theme.typography.size(50.0);
        let show_value = stacked || w >= theme.typography.size(114.0);
        let value = show_value.then(|| format_number(node.size));
        plot = plot.child((services.label)(PartLabel {
            x: part.x,
            y: part.y * height,
            width: part.w,
            height: if part.group { GROUP_HEADER } else { h },
            stacked,
            name: node.name.clone(),
            value,
        }));
    }
    let selection = hover.map(|node| {
        format!(
            "{}: {}",
            tree.node(node).name,
            reading(tree.node(node).size, unit.map(String::as_str))
        )
    });
    if let Some((node, part)) = hover.and_then(|node| {
        geometry
            .parts
            .iter()
            .find(|part| part.node == node)
            .map(|part| (node, part))
    }) {
        let current = tree.node(node);
        let focused = tree.node(focus);
        let swatch = node_color(&theme, tree, focus, node).to_reference_paint();
        let mut rows = vec![(
            Some(swatch),
            "Size".to_owned(),
            reading(current.size, unit.map(String::as_str)),
        )];
        if node != focus && focused.size > 0.0 {
            rows.push((
                None,
                format!("Share of {}", focused.name),
                percent(current.size / focused.size),
            ));
        }
        if let Some(parent) = current
            .parent
            .filter(|parent| *parent != focus && node != focus)
        {
            let parent = tree.node(parent);
            if parent.size > 0.0 {
                rows.push((
                    None,
                    format!("Share of {}", parent.name),
                    percent(current.size / parent.size),
                ));
            }
        }
        let own = current.size
            - current
                .children
                .iter()
                .map(|child| tree.node(*child).size)
                .sum::<f64>();
        if !current.children.is_empty() && own > current.size * 1e-9 {
            rows.push((
                None,
                "Own".to_owned(),
                reading(own, unit.map(String::as_str)),
            ));
        }
        plot = plot.child((services.readout)(
            part.y + part.h / 2.0 < 0.5,
            part.x + part.w / 2.0,
            &current.name,
            rows,
        ));
    }
    let moving = state.clone();
    let moving_id = id.clone();
    let moving_geometry = Arc::clone(&geometry);
    let moving_probe = Rc::clone(&probe);
    let moving_invalidate = Rc::clone(invalidate);
    let leaving = state.clone();
    let leaving_id = id.clone();
    let leaving_invalidate = Rc::clone(invalidate);
    let plot = plot
        .build()
        .with_key(format!("{id}-plot"))
        .on_input(InputKind::PointerMove, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::PointerMove(pointer)) = &event.input else {
                return InputResponse::default();
            };
            let selected = scene::fractions(&moving_probe, pointer.position).and_then(|(x, y)| {
                moving_geometry
                    .parts
                    .iter()
                    .rev()
                    .find(|part| part.contains(x, y, height))
                    .map(|part| part.node)
            });
            if moving.hover(&moving_id, selected) {
                moving_invalidate();
            }
            InputResponse::default()
        })
        .on_hover_change(move |over| {
            if !over && leaving.hover(&leaving_id, None) {
                leaving_invalidate();
            }
        });
    let clicked = state.clone();
    let clicked_id = id.clone();
    let clicked_geometry = Arc::clone(&geometry);
    let clicked_probe = probe;
    let clicked_invalidate = Rc::clone(invalidate);
    let plot = (services.click)(
        plot,
        Rc::new(move |position| {
            let target = scene::fractions(&clicked_probe, position)
                .and_then(|(x, y)| {
                    clicked_geometry
                        .parts
                        .iter()
                        .rev()
                        .find(|part| part.contains(x, y, height))
                })
                .and_then(|part| part.target);
            if let Some(target) = target
                && clicked.zoom(&clicked_id, target)
            {
                clicked_invalidate();
            }
        }),
    );
    let mut aria="Hierarchy. Arrows explore nodes; Enter zooms; Backspace returns to parent; Escape returns to root.".to_owned();
    if let Some(value) = &selection {
        aria.push(' ');
        aria.push_str(value);
    }
    let keyboard = state.clone();
    let keyboard_id = id.clone();
    let keyboard_nodes = Arc::clone(&geometry.nodes);
    let keyboard_invalidate = Rc::clone(invalidate);
    let nav = navigation_group(
        ui::Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .child(plot)
            .build(),
        &id,
        aria,
        selection,
        move |code, alt| {
            let handled = keyboard.key(&keyboard_id, &keyboard_nodes, code, alt);
            if handled {
                keyboard_invalidate();
            }
            handled
        },
    );
    let nav = (services.navigation)(nav, theme.colors.ring.to_reference_paint());
    let path = tree.path(focus);
    let last = path.len() - 1;
    let entries = path
        .into_iter()
        .enumerate()
        .map(|(i, node)| {
            let entry = tree.node(node);
            let title = if i == last {
                format!(
                    "{}  ·  {}",
                    entry.name,
                    reading(entry.size, unit.map(String::as_str))
                )
            } else {
                entry.name.clone()
            };
            (node, title, i == last)
        })
        .collect();
    let trail_state = state;
    let trail_id = id;
    let trail_invalidate = Rc::clone(invalidate);
    let trail = (services.trail)(
        entries,
        Rc::new(move |node| {
            if trail_state.zoom(&trail_id, node) {
                trail_invalidate();
            }
        }),
    );
    ui::Container::column()
        .style(Style::new().width(Length::Pct(100.0)).gap(Space::S8.px()))
        .child(trail)
        .child(
            ui::Container::new()
                .style(
                    Style::new()
                        .width(Length::Pct(100.0))
                        .height(Length::Px(height)),
                )
                .child(nav)
                .build(),
        )
        .build()
}
