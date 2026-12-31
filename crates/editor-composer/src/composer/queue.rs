use super::image_marks;
use aqua_core::{Point, Rect};
use artisan_api::{ItemId, QueuedMessage, SendMessage};
use editor_ui::text::editor::Editor;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use web_time::Instant;

const DRAG_SLOP: f32 = 5.0;
const EASE_SECS: f32 = 0.055;
const RESTED: f32 = 0.5;
const SCROLL_EDGE: f32 = 24.0;
const SCROLL_PX_PER_SEC: f32 = 720.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Earlier,
    Later,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Prompt,
    Elsewhere,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub item: ItemId,
    pub before: Option<ItemId>,
}

fn reordered(order: &[ItemId], from: usize, to: usize) -> Vec<ItemId> {
    let mut order = order.to_vec();
    let item = order.remove(from);
    order.insert(to, item);
    order
}

fn placement(order: &[ItemId], from: usize, to: usize) -> Option<Placement> {
    if from == to || from >= order.len() || to >= order.len() {
        return None;
    }
    let order = reordered(order, from, to);
    Some(Placement {
        item: order
            .get(to)
            .expect("invariant: a reordered queue keeps its length")
            .clone(),
        before: order.get(to + 1).cloned(),
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Grab {
    contact: u64,
    item: ItemId,
    origin: Point,
    grip: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct Drag {
    grab: Grab,
    order: Vec<ItemId>,
    from: usize,
    to: usize,
    stride: f32,
    pointer: f32,
    shift: f32,
}

impl Drag {
    fn follow(&mut self, pointer: f32, slot: Rect) {
        let above = -steps(self.from) * self.stride;
        let below = steps(self.order.len() - 1 - self.from) * self.stride;
        self.pointer = pointer;
        self.shift = (pointer - slot.y - self.grab.grip).clamp(above, below);
        self.to = (0..self.order.len())
            .min_by(|left, right| {
                let distance = |index: usize| {
                    (steps(index) - steps(self.from))
                        .mul_add(-self.stride, self.shift)
                        .abs()
                };
                distance(*left).total_cmp(&distance(*right))
            })
            .expect("invariant: a dragged queue has rows");
    }

    fn target(&self, index: usize) -> f32 {
        if index == self.from {
            self.shift
        } else if (self.from..=self.to).contains(&index) {
            -self.stride
        } else if (self.to..=self.from).contains(&index) {
            self.stride
        } else {
            0.0
        }
    }
}

fn steps(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Hold {
    #[default]
    Idle,
    Pressed(Grab),
    Dragging(Drag),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Travel {
    Pass,
    Lifted,
    Following,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Release {
    Pass,
    Returned,
    Placed(Placement),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Motion {
    Resting,
    Moving,
    Landed,
}

#[derive(Debug, Default)]
pub(crate) struct Reorder {
    hold: Hold,
    lifted: Option<ItemId>,
    shifts: BTreeMap<ItemId, f32>,
    last: Option<Instant>,
}

impl Reorder {
    pub(crate) fn press(&mut self, contact: u64, item: ItemId, at: Point, slot: Rect) {
        if self.hold == Hold::Idle {
            self.hold = Hold::Pressed(Grab {
                contact,
                item,
                origin: at,
                grip: at.y - slot.y,
            });
        }
    }

    pub(crate) fn travel(
        &mut self,
        contact: u64,
        at: Point,
        slot: Rect,
        order: &[ItemId],
        stride: f32,
    ) -> Travel {
        match &mut self.hold {
            Hold::Pressed(grab) if grab.contact == contact => {
                let from = order.iter().position(|item| *item == grab.item);
                let still = (at.x - grab.origin.x).hypot(at.y - grab.origin.y) < DRAG_SLOP;
                let (Some(from), false, true) = (from, still, order.len() > 1) else {
                    return Travel::Pass;
                };
                let mut drag = Drag {
                    grab: grab.clone(),
                    order: order.to_vec(),
                    from,
                    to: from,
                    stride,
                    pointer: at.y,
                    shift: 0.0,
                };
                drag.follow(at.y, slot);
                self.lifted = Some(drag.grab.item.clone());
                self.shifts.clear();
                self.shifts.insert(drag.grab.item.clone(), drag.shift);
                self.hold = Hold::Dragging(drag);
                Travel::Lifted
            }
            Hold::Dragging(drag) if drag.grab.contact == contact => {
                drag.follow(at.y, slot);
                self.shifts.insert(drag.grab.item.clone(), drag.shift);
                Travel::Following
            }
            Hold::Idle | Hold::Pressed(_) | Hold::Dragging(_) => Travel::Pass,
        }
    }

    pub(crate) fn release(&mut self, contact: u64) -> Release {
        match std::mem::take(&mut self.hold) {
            Hold::Dragging(drag) if drag.grab.contact == contact => {
                let before = |index: usize| steps(index) * drag.stride;
                let shown = reordered(&drag.order, drag.from, drag.to);
                self.shifts = shown
                    .iter()
                    .enumerate()
                    .map(|(now, item)| {
                        let was = drag
                            .order
                            .iter()
                            .position(|known| known == item)
                            .expect("invariant: reordering keeps every queued message");
                        (item.clone(), before(was) + self.shift(item) - before(now))
                    })
                    .collect();
                placement(&drag.order, drag.from, drag.to)
                    .map_or(Release::Returned, Release::Placed)
            }
            Hold::Pressed(grab) if grab.contact == contact => Release::Pass,
            kept @ (Hold::Idle | Hold::Pressed(_) | Hold::Dragging(_)) => {
                self.hold = kept;
                Release::Pass
            }
        }
    }

    pub(crate) fn cancel(&mut self, contact: u64) -> bool {
        match &self.hold {
            Hold::Dragging(Drag { grab, .. }) | Hold::Pressed(grab) if grab.contact == contact => {
                let dragging = matches!(self.hold, Hold::Dragging(_));
                self.hold = Hold::Idle;
                dragging
            }
            Hold::Idle | Hold::Pressed(_) | Hold::Dragging(_) => false,
        }
    }

    fn keep_only(&mut self, queued: &[QueuedMessage]) {
        let gone = |item: &ItemId| !queued.iter().any(|message| message.id == *item);
        let changed = match &self.hold {
            Hold::Dragging(drag) => drag.order.len() != queued.len() || drag.order.iter().any(gone),
            Hold::Pressed(grab) => gone(&grab.item),
            Hold::Idle => false,
        };
        if changed {
            self.hold = Hold::Idle;
        }
        self.shifts.retain(|item, _| !gone(item));
        self.lifted.take_if(|item| gone(item));
    }

    pub(crate) fn advance(&mut self, now: Instant, reduced_motion: bool) -> Motion {
        let elapsed = self.last.replace(now).map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f32()
        });
        let kept = if reduced_motion {
            0.0
        } else {
            (-elapsed / EASE_SECS).exp()
        };
        let ease = |shift: f32, target: f32| {
            let next = (shift - target).mul_add(kept, target);
            if (next - target).abs() < RESTED {
                target
            } else {
                next
            }
        };
        if let Hold::Dragging(drag) = &self.hold {
            for (index, item) in drag.order.iter().enumerate() {
                let target = drag.target(index);
                let shift = self.shifts.entry(item.clone()).or_default();
                *shift = if index == drag.from {
                    target
                } else {
                    ease(*shift, target)
                };
            }
            return Motion::Moving;
        }
        self.shifts.retain(|_, shift| {
            *shift = ease(*shift, 0.0);
            *shift != 0.0
        });
        let landed = self
            .lifted
            .take_if(|item| !self.shifts.contains_key(item))
            .is_some();
        if landed {
            Motion::Landed
        } else if self.shifts.is_empty() {
            self.last = None;
            Motion::Resting
        } else {
            Motion::Moving
        }
    }

    #[must_use]
    pub(crate) fn moving(&self) -> bool {
        matches!(self.hold, Hold::Dragging(_)) || self.lifted.is_some() || !self.shifts.is_empty()
    }

    #[must_use]
    pub(crate) fn shifted(&self) -> Vec<ItemId> {
        self.shifts.keys().cloned().collect()
    }

    #[must_use]
    pub(crate) fn shift(&self, item: &ItemId) -> f32 {
        self.shifts.get(item).copied().unwrap_or_default()
    }

    #[must_use]
    pub(crate) fn lifted(&self) -> Option<&ItemId> {
        self.lifted.as_ref()
    }

    #[must_use]
    pub(crate) fn dragging(&self) -> bool {
        matches!(self.hold, Hold::Dragging(_))
    }

    pub(crate) fn follow_slot(&mut self, slot: Rect) {
        if let Hold::Dragging(drag) = &mut self.hold {
            drag.follow(drag.pointer, slot);
        }
    }

    #[must_use]
    pub(crate) fn scroll(&self, viewport: Rect, now: Instant) -> f32 {
        let (Hold::Dragging(drag), Some(last)) = (&self.hold, self.last) else {
            return 0.0;
        };
        let (top, bottom) = (viewport.y + SCROLL_EDGE, viewport.bottom() - SCROLL_EDGE);
        let depth = (drag.pointer - drag.pointer.clamp(top.min(bottom), bottom)) / SCROLL_EDGE;
        depth.clamp(-1.0, 1.0)
            * SCROLL_PX_PER_SEC
            * now.saturating_duration_since(last).as_secs_f32()
    }
}

#[derive(Clone)]
pub(crate) enum Editing {
    Closed,
    Opening(ItemId),
    Open(OpenMessage),
}

#[derive(Clone)]
pub(crate) struct OpenMessage {
    pub(crate) original: Box<SendMessage>,
    pub(crate) editor: Rc<RefCell<Editor>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rewording {
    pub(crate) original: Box<SendMessage>,
    pub(crate) text: String,
}

fn marks(message: &SendMessage) -> impl Iterator<Item = char> + use<> {
    (0..message.images.len()).map(|index| image_marks::mark(index as u64))
}

impl OpenMessage {
    #[must_use]
    pub(crate) fn new(original: Box<SendMessage>, text: &str) -> Self {
        let marks = marks(&original).map(Some).collect::<Vec<_>>();
        let editor = Editor::new(
            &image_marks::drawn(text, &marks),
            editor_ui::text::editor::Mode::Prompt,
        );
        Self {
            original,
            editor: Rc::new(RefCell::new(editor)),
        }
    }

    #[must_use]
    pub(crate) fn marks(&self) -> Vec<char> {
        marks(&self.original).collect()
    }

    #[must_use]
    pub(crate) fn rewording(self) -> Option<Rewording> {
        let marks = self.marks();
        let shown = marks.iter().copied().map(Some).collect::<Vec<_>>();
        let edited = self.editor.borrow().text().to_owned();
        let unchanged = edited == image_marks::drawn(&self.original.text, &shown);
        let text = image_marks::written(&edited, &marks);
        let emptied = text.trim().is_empty() && self.original.images.is_empty();
        (!unchanged && !emptied).then_some(Rewording {
            original: self.original,
            text,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Foreseen<T> {
    seen: T,
    shown: T,
}

pub(crate) struct Queue {
    pub(crate) editing: Editing,
    pub(crate) reorder: Rc<RefCell<Reorder>>,
    order: Option<Foreseen<Vec<ItemId>>>,
    wording: Option<Foreseen<QueuedMessage>>,
    removed: BTreeSet<ItemId>,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            editing: Editing::Closed,
            reorder: Rc::default(),
            order: None,
            wording: None,
            removed: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueueVisible {
    editing: Option<(ItemId, bool)>,
    lifted: Option<ItemId>,
    order: Option<Vec<ItemId>>,
    wording: Option<QueuedMessage>,
}

fn ids(queued: &[QueuedMessage]) -> Vec<ItemId> {
    queued.iter().map(|message| message.id.clone()).collect()
}

impl Queue {
    #[must_use]
    pub(crate) fn shown(&self, queued: &[QueuedMessage]) -> Vec<QueuedMessage> {
        let mut shown = queued.to_vec();
        if let Some(wording) = &self.wording {
            for message in &mut shown {
                if *message == wording.seen {
                    message.clone_from(&wording.shown);
                }
            }
        }
        if let Some(order) = &self.order
            && order.seen == ids(queued)
        {
            shown.sort_by_key(|message| order.shown.iter().position(|id| *id == message.id));
        }
        shown
    }

    pub(crate) fn place(&mut self, queued: &[QueuedMessage], placement: &Placement) {
        let mut order = ids(&self.shown(queued));
        order.retain(|id| *id != placement.item);
        let to = placement
            .before
            .as_ref()
            .and_then(|next| order.iter().position(|id| id == next))
            .unwrap_or(order.len());
        order.insert(to, placement.item.clone());
        self.order = Some(Foreseen {
            seen: ids(queued),
            shown: order,
        });
    }

    #[must_use]
    pub(crate) fn nudged(
        &self,
        queued: &[QueuedMessage],
        item: &ItemId,
        direction: Direction,
    ) -> Option<Placement> {
        let order = ids(&self.shown(queued));
        let from = order.iter().position(|id| id == item)?;
        let to = match direction {
            Direction::Earlier => from.checked_sub(1)?,
            Direction::Later => from + 1,
        };
        placement(&order, from, to)
    }

    #[must_use]
    pub(crate) fn edits(&self, item: &ItemId) -> bool {
        match &self.editing {
            Editing::Closed => false,
            Editing::Opening(opening) => opening == item,
            Editing::Open(open) => open.original.id == *item,
        }
    }

    pub(crate) fn remove(&mut self, item: &ItemId) {
        self.forget_wording(item);
        if self.edits(item) {
            self.editing = Editing::Closed;
        }
        self.removed.insert(item.clone());
    }

    #[must_use]
    pub(crate) fn removed(&self, item: &ItemId) -> bool {
        self.removed.contains(item)
    }

    pub(crate) fn forget_order(&mut self) {
        self.order = None;
    }

    pub(crate) fn reword(&mut self, queued: &[QueuedMessage], rewording: &Rewording) {
        let shown = QueuedMessage::of(&SendMessage {
            text: rewording.text.clone(),
            ..(*rewording.original).clone()
        });
        self.wording = queued
            .iter()
            .find(|message| message.id == shown.id && **message != shown)
            .map(|seen| Foreseen {
                seen: seen.clone(),
                shown,
            });
    }

    pub(crate) fn forget_wording(&mut self, item: &ItemId) {
        self.wording.take_if(|wording| wording.seen.id == *item);
    }

    #[must_use]
    pub(crate) fn follow(&mut self, queued: &[QueuedMessage]) -> Option<Rewording> {
        self.order.take_if(|order| order.seen != ids(queued));
        self.wording
            .take_if(|wording| !queued.contains(&wording.seen));
        self.reorder.borrow_mut().keep_only(queued);
        let gone = |item: &ItemId| !queued.iter().any(|message| message.id == *item);
        match std::mem::replace(&mut self.editing, Editing::Closed) {
            Editing::Open(open) if gone(&open.original.id) => open.rewording(),
            Editing::Opening(item) if gone(&item) => None,
            kept @ (Editing::Closed | Editing::Opening(_) | Editing::Open(_)) => {
                self.editing = kept;
                None
            }
        }
    }

    #[must_use]
    pub(crate) fn visible(&self) -> QueueVisible {
        QueueVisible {
            editing: match &self.editing {
                Editing::Closed => None,
                Editing::Opening(item) => Some((item.clone(), false)),
                Editing::Open(open) => Some((open.original.id.clone(), true)),
            },
            lifted: self.reorder.borrow().lifted().cloned(),
            order: self.order.as_ref().map(|order| order.shown.clone()),
            wording: self.wording.as_ref().map(|wording| wording.shown.clone()),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/composer/queue.rs"]
mod tests;
