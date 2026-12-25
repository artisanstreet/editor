use super::{Highlight, Hover, Material, glass::Glass, highlight::Pose};
use crate::ui::kit::tokens::concentric;
use crate::ui::theme::ArtisanTheme;
use aqua_core::{CornerRadii, DisplayItem, NodeId, Rect};
use aqua_ui::element::{Canvas, Element, Key};
use aqua_ui::input::{EventPhase, InputKind, InputResponse};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::{KeyHash, hash_key};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use web_time::Instant;

const LAYER: &str = "kit-hover-layer";
const SELECTED: &str = "kit-hover-layer-selected";
const RIM_INSET: f32 = 1.0;

thread_local! {
    static LIVE: RefCell<HashMap<NodeId, Highlight>> = RefCell::default();
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Frame {
    pub changed: bool,
    pub animating: bool,
}

fn key_of(name: &str) -> KeyHash {
    hash_key(Key::from(name))
}

pub fn light(owner: NodeId, hovered: bool) {
    let now = Instant::now();
    LIVE.with(|live| {
        let mut live = live.borrow_mut();
        let highlight = live.entry(owner).or_default();
        *highlight = highlight.light(hovered, now, false);
    });
}

fn concentric_corners(corners: CornerRadii) -> CornerRadii {
    CornerRadii {
        top_left: concentric(corners.top_left, RIM_INSET),
        top_right: concentric(corners.top_right, RIM_INSET),
        bottom_right: concentric(corners.bottom_right, RIM_INSET),
        bottom_left: concentric(corners.bottom_left, RIM_INSET),
    }
}

enum Surface {
    Glass(Glass),
    Destructive(Material),
}

impl Surface {
    fn draw(&self, bounds: Rect, corners: CornerRadii, pose: Pose) -> Vec<DisplayItem> {
        let transform = pose.transform(bounds);
        let corners = concentric_corners(corners.clamp_to(bounds));
        let bounds = bounds.inflate(-RIM_INSET);
        let mut items = Vec::with_capacity(6);
        items.push(DisplayItem::PushTransform(transform));
        items.push(DisplayItem::PushOpacity(pose.opacity));
        match self {
            Self::Glass(glass) => items.push(glass.draw(bounds, corners)),
            Self::Destructive(material) => {
                items.push(DisplayItem::BackgroundPaint {
                    bounds,
                    corners,
                    background: material.fill(),
                });
                items.push(DisplayItem::HslaShadow {
                    bounds,
                    corners,
                    layer: material.ring(),
                });
            }
        }
        items.push(DisplayItem::PopOpacity);
        items.push(DisplayItem::PopTransform);
        items
    }
}

#[must_use]
pub fn layer(hover: Hover, theme: &ArtisanTheme, radius: f32, selected: bool) -> Element {
    let surface = match hover {
        Hover::Neutral => Surface::Glass(Glass::new(theme)),
        Hover::Destructive => Surface::Destructive(hover.material(theme)),
    };
    let visible = Rc::new(Cell::new(None));
    let observed = Rc::clone(&visible);
    Canvas::new()
        .scroll_stable()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(Length::Px(radius)),
        )
        .on_observe(move |tree, node| {
            let layer = tree
                .get(node)
                .expect("invariant: observed hover layer is mounted");
            let pose = if selected {
                Some(Pose::FULL)
            } else {
                layer
                    .parent
                    .and_then(|owner| LIVE.with(|live| live.borrow().get(&owner)?.visible))
            };
            observed.set(pose.map(|pose| {
                let paint = layer.paint();
                (pose, paint.corners, paint.radius)
            }));
        })
        .on_paint(move |bounds| match visible.get() {
            Some((pose, corners, radius)) if bounds.w.min(bounds.h) > 2.0 * RIM_INSET => {
                let corners =
                    corners.unwrap_or_else(|| CornerRadii::uniform(radius.resolve(bounds.size())));
                surface.draw(bounds, corners, pose)
            }
            _ => Vec::new(),
        })
        .build()
        .with_key(if selected { SELECTED } else { LAYER })
        .exclude_from_hit_testing()
}

#[must_use]
pub fn track(element: Element) -> Element {
    track_unless(element, Rc::default())
}

#[must_use]
pub fn track_unless(element: Element, passing: Rc<Cell<bool>>) -> Element {
    element
        .on_input(InputKind::PointerEnter, EventPhase::Capture, move |event| {
            if !passing.get() {
                light(event.current_target, true);
            }
            InputResponse::default()
        })
        .on_input(InputKind::PointerLeave, EventPhase::Capture, |event| {
            light(event.current_target, false);
            InputResponse::default()
        })
}

fn layer_of(app: &aqua::UiApp, owner: NodeId) -> Option<NodeId> {
    let tree = app.tree();
    let key = key_of(LAYER);
    tree.get(owner)?.children.iter().copied().find(|child| {
        tree.get(*child)
            .is_some_and(|record| record.key == Some(key))
    })
}

pub fn advance(app: &mut aqua::UiApp, now: Instant, reduced: bool) -> Frame {
    advance_layers(app, now, reduced, None)
}

pub fn settle_within(app: &mut aqua::UiApp, root: NodeId) -> bool {
    advance_layers(app, Instant::now(), true, Some(root)).changed
}

fn advance_layers(
    app: &mut aqua::UiApp,
    now: Instant,
    reduced: bool,
    root: Option<NodeId>,
) -> Frame {
    let mut frame = Frame::default();
    LIVE.with(|live| {
        live.borrow_mut().retain(|owner, highlight| {
            if root.is_some_and(|root| !app.tree().is_within(*owner, root)) {
                return true;
            }
            let Some(node) = layer_of(app, *owner) else {
                return false;
            };
            let previous = highlight.visible;
            *highlight = if reduced {
                highlight.light(highlight.lit(), now, true)
            } else {
                highlight.settle(now)
            };
            if previous != highlight.visible {
                app.tree_mut()
                    .get_mut(node)
                    .expect("invariant: resolved hover layer is mounted");
                frame.changed = true;
            }
            frame.animating |= highlight.running();
            highlight.lit() || highlight.running()
        });
    });
    frame
}
