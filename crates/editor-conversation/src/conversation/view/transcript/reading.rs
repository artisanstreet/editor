use super::{Conversation, Row, RowKey, TranscriptObservations, row_key_hash};
use crate::conversation::scroll;
use crate::conversation::shared::Shared;
use aqua::UiApp;
use aqua_core::{Point, Rect};
use aqua_ui::collection::CollectionRevealAlignment;
use aqua_ui::collection_runtime::CollectionViewport;
use aqua_ui::element::Key;
use aqua_ui::tree::hash_key;

const LIST: &str = "conversation-transcript";
pub(in crate::conversation::view) const LOADING_TEXT: &str = "conversation-loading-text";

fn loading_key() -> aqua_ui::tree::KeyHash {
    hash_key(Key::from(LOADING_TEXT))
}

pub fn content_key(key: &RowKey) -> Key {
    Key::U64(row_key_hash(key))
}

fn content(app: &UiApp, key: &RowKey) -> Option<Rect> {
    let tree = app.tree();
    let node = tree.last_node_with_key(hash_key(content_key(key)))?;
    tree.pre_transform_rect(node)
}

fn viewport(app: &UiApp) -> Option<(Rect, Point)> {
    let tree = app.tree();
    let list = tree.sole_node_with_key(hash_key(Key::from(LIST)))?;
    Some((tree.pre_transform_rect(list)?, tree.scroll_offset(list)?))
}

pub(super) fn at_edge(app: &UiApp) -> bool {
    let tree = app.tree();
    let Some(list) = tree.sole_node_with_key(hash_key(Key::from(LIST))) else {
        return false;
    };
    let Some(offset) = tree.scroll_offset(list) else {
        return false;
    };
    offset.y <= 0.0 || offset.y >= tree.scroll_limit(list).y
}

pub(super) fn reading(conversation: &Conversation) -> bool {
    !conversation.is_landing()
        && conversation
            .view
            .as_ref()
            .is_some_and(|view| !view.viewport.state().is_following())
}

#[derive(Clone)]
struct Line {
    key: RowKey,
    y: f32,
}

#[derive(Clone)]
pub(super) struct Rows {
    epoch: u64,
    rows: Shared<Vec<(Row, u64)>>,
}

impl Rows {
    pub(super) fn new(conversation: &Conversation) -> Self {
        Self {
            epoch: conversation.rows_epoch(),
            rows: conversation.rows.clone(),
        }
    }
}

pub(super) struct Position {
    rendered: Rows,
    end: usize,
    structure: u64,
    lines: Vec<Line>,
    input_delta: f32,
}

impl Position {
    pub(super) fn capture(
        conversation: &Conversation,
        app: &UiApp,
        viewport: CollectionViewport,
        clip: Rect,
        state: &super::ObservationState,
    ) -> Option<Self> {
        if !reading(conversation) {
            return None;
        }
        let rendered = state.rendered.as_ref()?;
        let lines = (viewport.visible.start..viewport.visible.end)
            .filter_map(|index| {
                let row = &rendered.rows.get(index)?.0;
                if matches!(row.semantic(), Row::Unread) {
                    return None;
                }
                let key = row.key();
                if state
                    .painted
                    .get(&key)
                    .is_some_and(|painted| painted.snapshot.preparing)
                {
                    return None;
                }
                let bounds = content(app, &key)?;
                (!bounds.intersect(clip).is_empty()).then_some(Line {
                    key,
                    y: bounds.y - clip.y,
                })
            })
            .collect();
        Some(Self {
            rendered: rendered.clone(),
            end: viewport.visible.end,
            structure: app.tree().structure_epoch(),
            lines,
            input_delta: 0.0,
        })
    }

    pub(super) fn needs_layout(&self, conversation: &Conversation, app: &UiApp) -> bool {
        self.rendered.epoch != conversation.rows_epoch()
            || self.structure != app.tree().structure_epoch()
    }

    pub(super) fn folded_away(&self, conversation: &Conversation) -> bool {
        self.lines
            .iter()
            .all(|line| conversation.row_position(&line.key).is_none())
    }

    fn anchor(&self, conversation: &Conversation) -> Option<(Line, usize)> {
        self.lines
            .iter()
            .find_map(|line| Some((line.clone(), conversation.row_position(&line.key)?)))
            .or_else(|| self.replacement(conversation))
    }

    fn replacement(&self, conversation: &Conversation) -> Option<(Line, usize)> {
        let y = self
            .lines
            .iter()
            .map(|line| line.y)
            .find(|y| *y >= 0.0)
            .unwrap_or(0.0);
        let next = self
            .rendered
            .rows
            .iter()
            .skip(self.end)
            .find_map(|(row, _)| conversation.row_position(&row.key()))
            .unwrap_or(conversation.rows.len());
        let index = next.saturating_sub(1);
        let (row, _) = conversation.rows.get(index)?;
        Some((Line { key: row.key(), y }, index))
    }

    pub(super) fn restore(&self, conversation: &Conversation, app: &mut UiApp) -> Option<f32> {
        let (line, index) = self.anchor(conversation)?;
        if let Err(error) = app.layout() {
            tracing::warn!(%error, index, key = ?line.key, "could not measure the transcript after reflow");
            return None;
        }
        if content(app, &line.key).is_none()
            && app.reveal_collection_item_aligned(LIST, index, CollectionRevealAlignment::Start)
            && let Err(error) = app.layout()
        {
            tracing::warn!(%error, index, key = ?line.key, "could not measure the remounted transcript row");
            return None;
        }
        let bounds = content(app, &line.key)?;
        let (clip, offset) = viewport(app)?;
        let origin = offset.y + (bounds.y - clip.y - line.y);
        let target = origin + self.input_delta;
        if (target - offset.y).abs() > f32::EPSILON {
            scroll::leave_tail(app);
            app.scroll_collection_to(LIST, Point::new(offset.x, target));
        }
        Some(origin)
    }
}

struct Measurement {
    shift: f32,
    limit: Option<f32>,
}

impl super::ObservationState {
    fn align_scroll(&mut self, app: &UiApp, target: f32) -> f32 {
        let remainder = std::mem::take(&mut self.subpixel_remainder);
        let tree = app.tree();
        let list = tree
            .sole_node_with_key(hash_key(Key::from(LIST)))
            .expect("invariant: the measured conversation-transcript is still mounted");
        if target <= 0.0 || target >= tree.scroll_limit(list).y {
            return target;
        }
        let requested = target + remainder;
        let scale = app.scale();
        let pixels = requested * scale;
        let subpixel = (pixels * f32::EPSILON * 2.0).clamp(1.0 / 64.0, 0.5);
        if (pixels.fract() - 0.5).abs() >= subpixel {
            return requested;
        }
        let aligned = (pixels.floor() + 0.5 - subpixel) / scale;
        self.subpixel_remainder = requested - aligned;
        aligned
    }

    fn rebase(&mut self, shift: f32) {
        if let Some(previous) = &mut self.previous {
            previous.scroll_y += shift;
        }
    }
}

impl TranscriptObservations {
    pub fn record_scroll_input(&self, distance: f32) {
        if let Some(position) = &mut self.0.borrow_mut().reading {
            position.input_delta += distance;
        }
    }

    fn measured(&self) -> Option<CollectionViewport> {
        let state = self.0.borrow();
        state
            .events
            .viewports
            .iter()
            .rfind(|event| event.active.get())
            .map(|event| event.viewport)
            .or(state.previous)
    }

    pub fn has_deferred_scroll(&self) -> bool {
        self.0.borrow().waiting.is_some()
    }

    #[must_use]
    pub fn defer_if_loading(&self, app: &mut UiApp, distance: f32) -> bool {
        let (Some(measured), Some((_, origin))) = (self.measured(), viewport(app)) else {
            return false;
        };
        let at_edge = (distance < 0.0 && measured.mounted.start == 0)
            || (distance > 0.0 && measured.mounted.end == self.0.borrow().row_keys.len());
        if at_edge && app.tree().find_by_key(loading_key()).is_none() {
            return false;
        }
        let target = Point::new(origin.x, origin.y + distance);
        let Some(Measurement { shift, limit }) = self.measure_to(app, measured, origin.y, target)
        else {
            return false;
        };
        app.scroll_collection_to(LIST, Point::new(origin.x, origin.y + shift));
        if let Err(error) = app.layout() {
            tracing::warn!(%error, distance, "could not restore the transcript after measuring its extent");
        }
        let mut state = self.0.borrow_mut();
        state.rebase(viewport(app).map_or(shift, |(_, offset)| offset.y - origin.y));
        if limit.is_some() {
            state.waiting = Some(
                state
                    .waiting
                    .filter(|pending| pending.signum() == distance.signum())
                    .map_or(distance, |pending| pending + distance),
            );
        }
        limit.is_some()
    }

    pub fn measure_scroll(&self, app: &mut UiApp) {
        let (Some(measured), Some((_, mut target))) = (self.measured(), viewport(app)) else {
            return;
        };
        let mut state = self.0.borrow_mut();
        let origin = state.previous.map_or(measured.scroll_y, |v| v.scroll_y);
        let waiting = state.waiting.take();
        let moved = waiting.is_some() || (target.y - origin).abs() > f32::EPSILON;
        if moved {
            state.reading = None;
        }
        if !moved
            && app.tree().find_by_key(loading_key()).is_none()
            && (measured.scroll_y - target.y).abs() <= f32::EPSILON
            && measured.visible.start >= measured.mounted.start
            && measured.visible.end <= measured.mounted.end
        {
            return;
        }
        drop(state);
        if let Some(distance) = waiting {
            target.y += distance;
            self.note_wheel_glide();
        }
        let measurement = self.measure_to(app, measured, origin, target);
        if !moved && measurement.is_none() {
            return;
        }
        let mut state = self.0.borrow_mut();
        if let Some(Measurement { shift, limit }) = measurement {
            target.y += shift;
            state.rebase(shift);
            if let Some(edge) = limit {
                state.waiting = Some(target.y - edge);
                target.y = edge;
            }
        }
        if state.waiting.is_none() {
            target.y = state.align_scroll(app, target.y);
        }
        drop(state);
        app.scroll_collection_to(LIST, target);
    }

    fn loading_edge(app: &UiApp, start: f32, target: f32) -> Option<f32> {
        let tree = app.tree();
        let nodes = tree.nodes_with_key(loading_key());
        if nodes.is_empty() {
            return None;
        }
        let clip = tree.rect(tree.sole_node_with_key(hash_key(Key::from(LIST)))?)?;
        let pending = nodes.into_iter().filter_map(|node| tree.rect(node));
        if target < start {
            pending
                .map(|rect| rect.y + rect.h - clip.y)
                .filter(|&edge| edge <= start + 0.05 && edge > target)
                .max_by(f32::total_cmp)
        } else {
            pending
                .map(|rect| rect.y - clip.y - clip.h)
                .filter(|&edge| edge >= start - 0.05 && edge < target)
                .min_by(f32::total_cmp)
        }
    }

    fn measure_to(
        &self,
        app: &mut UiApp,
        mut measured: CollectionViewport,
        origin: f32,
        target: Point,
    ) -> Option<Measurement> {
        let earlier = app
            .collection_item_target_aligned(
                LIST,
                measured.mounted.start,
                CollectionRevealAlignment::Start,
            )
            .is_some_and(|start| target.y < start.y);
        let alignment = if earlier {
            CollectionRevealAlignment::Start
        } else {
            CollectionRevealAlignment::End
        };
        let mut moved = false;
        let mut shift = 0.0;
        let mut retry_adjacent = false;
        loop {
            let destination = target.y + shift;
            if !retry_adjacent
                && let Some(limit) = Self::loading_edge(app, origin + shift, destination)
            {
                return Some(Measurement {
                    shift,
                    limit: Some(limit),
                });
            }
            let mounted = measured.mounted;
            if mounted.start == mounted.end {
                break;
            }
            let edge = if earlier {
                mounted.start
            } else {
                mounted.end - 1
            };
            let Some(boundary) = app.collection_item_target_aligned(LIST, edge, alignment) else {
                break;
            };
            if (earlier && destination >= boundary.y) || (!earlier && destination <= boundary.y) {
                break;
            }
            let distance = if retry_adjacent {
                1.0
            } else {
                measured.viewport_height * 0.5
            };
            let probe = if earlier {
                destination.max(boundary.y - distance)
            } else {
                destination.min(boundary.y + distance)
            };
            if (probe - boundary.y).abs() <= f32::EPSILON {
                break;
            }
            if !app.scroll_collection_to(LIST, Point::new(target.x, probe)) {
                break;
            }
            moved = true;
            if let Err(error) = app.layout() {
                tracing::warn!(%error, edge, "could not measure the transcript while scrolling");
                break;
            }
            let Some(updated) = app.collection_item_target_aligned(LIST, edge, alignment) else {
                break;
            };
            if earlier {
                shift += updated.y - boundary.y;
            }
            let Some(next) = self.measured() else {
                break;
            };
            if (earlier && next.mounted.start >= mounted.start && updated.y > probe)
                || (!earlier && next.mounted.end <= mounted.end && updated.y < probe)
            {
                break;
            }
            if !retry_adjacent
                && (next.mounted.end < mounted.start || next.mounted.start > mounted.end)
            {
                retry_adjacent = true;
                continue;
            }
            retry_adjacent = false;
            measured = next;
        }
        moved.then_some(Measurement { shift, limit: None })
    }
}
