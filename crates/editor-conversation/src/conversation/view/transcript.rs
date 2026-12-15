use crate::conversation::controller::Conversation;
use crate::conversation::fold::RowKey;
use crate::conversation::fold::{Row, Slot};
use crate::conversation::presentation::{
    BodyKey, MarkdownOwners, PresentationScope, ProjectedProof,
};
use crate::conversation::thread::ThreadView;
use crate::conversation::viewport::ShortAlignment;
use aqua_ui::collection::List;
use aqua_ui::collection_runtime::CollectionViewport;
use aqua_ui::element::Element;
use aqua_ui::style::{Length, Style};
use artisan_api::Seq;
use std::cell::RefCell;
use std::rc::Rc;

pub type BoundsCallback = Rc<dyn Fn(aqua_core::Rect)>;

pub type InitialHeight = Rc<dyn Fn(usize, &RowKey) -> f32>;

#[derive(Debug, Clone)]
pub struct RowSnapshot {
    pub row: Row,
    pub version: u64,
    pub end: f32,
    pub item_seq: Option<Seq>,
    pub source: Option<Rc<str>>,
    pub active: Rc<std::cell::Cell<bool>>,
    pub revealed: bool,
    pub preparing: bool,
    pub reveal_ready: Option<Rc<std::cell::Cell<bool>>>,
    pub live: Option<crate::conversation::live::LiveBinding>,
    pub stored: Option<(
        std::rc::Weak<RefCell<crate::conversation::stored::StoredConversation>>,
        crate::conversation::stored::StoredProof,
    )>,
}

#[derive(Debug)]
pub struct HeightObservation {
    pub key: RowKey,
    pub version: u64,
    pub height: f32,
    pub active: Rc<std::cell::Cell<bool>>,
}

#[derive(Debug)]
pub struct ViewportObservation {
    pub viewport: CollectionViewport,
    pub active: Rc<std::cell::Cell<bool>>,
}

#[derive(Debug, Clone)]
pub struct PaintedRow {
    pub snapshot: Rc<RowSnapshot>,
    pub bounds: aqua_core::Rect,
    pub proof: Option<ProjectedProof>,
    #[cfg(feature = "qualification")]
    pub serial: u64,
}

#[derive(Debug, Default)]
pub struct ObservationEvents {
    pub viewports: Vec<ViewportObservation>,
    pub heights: Vec<HeightObservation>,
    pub painted: Vec<Rc<PaintedRow>>,
}

#[derive(Default)]
struct QueuedEvents {
    viewports: Vec<ViewportObservation>,
    heights: Vec<HeightObservation>,
    painted: Vec<(RowKey, Rc<PaintedRow>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReaderMove {
    Earlier,
    Later,
    Unspecified,
    Glide,
}

#[derive(PartialEq)]
struct Layout {
    clip: aqua_core::Rect,
    rows: Vec<(aqua_ui::tree::KeyHash, aqua_core::Rect)>,
}

struct ReadingLine {
    key: RowKey,
    index: usize,
    y: f32,
}

impl ReadingLine {
    fn capture(
        conversation: &Conversation,
        app: &aqua::UiApp,
        viewport: CollectionViewport,
        clip: aqua_core::Rect,
    ) -> Option<Self> {
        if conversation.is_landing() || conversation.view.as_ref()?.viewport.state().is_following()
        {
            return None;
        }
        (viewport.visible.start..viewport.visible.end).find_map(|index| {
            let row = &conversation.rows.get(index)?.0;
            if matches!(
                row.semantic(),
                Row::Work { .. } | Row::WorkHeader(_) | Row::Unread
            ) {
                return None;
            }
            let key = row.key();
            let node = app.tree().last_node_with_key(row_key_hash(&key))?;
            let bounds = app.tree().pre_transform_rect(node)?;
            (!bounds.intersect(clip).is_empty()).then_some(Self {
                key,
                index,
                y: bounds.y - clip.y,
            })
        })
    }

    fn restore(&self, app: &mut aqua::UiApp, index: usize) {
        use aqua_ui::collection::CollectionRevealAlignment;
        const LIST: &str = "conversation-transcript";
        if let Err(error) = app.layout() {
            tracing::warn!(%error, index, key = ?self.key, "could not measure the transcript after paging");
            return;
        }
        let tree = app.tree();
        let measured = tree
            .last_node_with_key(row_key_hash(&self.key))
            .and_then(|node| {
                let list = tree.sole_node_with_key(aqua_ui::tree::hash_key(
                    aqua_ui::element::Key::from(LIST),
                ))?;
                let bounds = tree.pre_transform_rect(node)?;
                let clip = tree.pre_transform_rect(list)?;
                let scroll = tree.scroll_offset(list)?;
                Some(aqua_core::Point::new(
                    scroll.x,
                    scroll.y + bounds.y - clip.y,
                ))
            });
        if let Some(top) = measured.or_else(|| {
            app.collection_item_target_aligned(LIST, index, CollectionRevealAlignment::Start)
        }) {
            app.scroll_collection_to(LIST, aqua_core::Point::new(top.x, top.y - self.y));
        }
    }
}

enum LayoutCheck {
    Scheduled(Layout),
    Measuring(Layout),
}

#[derive(Default)]
struct ObservationState {
    events: QueuedEvents,
    painted: std::collections::HashMap<RowKey, Rc<PaintedRow>>,
    keys_epoch: Option<u64>,
    row_keys: Vec<RowKey>,
    current_versions: std::collections::HashMap<RowKey, u64>,
    reader: Option<ReaderMove>,
    previous: Option<CollectionViewport>,
    buffered: bool,
    reading: Option<ReadingLine>,
    layout: Option<LayoutCheck>,
    #[cfg(feature = "qualification")]
    paint_serial: u64,
}

impl ObservationState {
    fn movement(&mut self, viewport: CollectionViewport, compact: bool) -> Option<ReaderMove> {
        let previous = self.previous.replace(viewport);
        let movement = self.reader.take()?;
        let Some(previous) = previous else {
            return Some(movement);
        };
        match movement {
            ReaderMove::Glide
                if !near_start(previous, compact) && near_start(viewport, compact) =>
            {
                Some(ReaderMove::Earlier)
            }
            ReaderMove::Glide
                if previous.distance_from_end > 1.0 && viewport.distance_from_end <= 1.0 =>
            {
                Some(ReaderMove::Later)
            }
            ReaderMove::Unspecified if viewport.scroll_y < previous.scroll_y => {
                Some(ReaderMove::Earlier)
            }
            ReaderMove::Unspecified if viewport.scroll_y > previous.scroll_y => {
                Some(ReaderMove::Later)
            }
            ReaderMove::Earlier
            | ReaderMove::Later
            | ReaderMove::Unspecified
            | ReaderMove::Glide => Some(movement),
        }
    }

    fn visible_layout(
        &self,
        app: &aqua::UiApp,
        viewport: CollectionViewport,
        clip: aqua_core::Rect,
    ) -> Option<Layout> {
        let visible = viewport.visible.start..viewport.visible.end;
        if clip.is_empty()
            || visible.is_empty()
            || viewport.mounted.start > visible.start
            || viewport.mounted.end < visible.end
        {
            return None;
        }
        let mut rows = Vec::with_capacity(visible.len());
        let mut has_paint = false;
        for key in self.row_keys.get(visible)? {
            let hash = row_key_hash(key);
            let node = app.tree().last_node_with_key(hash)?;
            let bounds = app.tree().pre_transform_rect(node)?;
            if bounds.h > 0.0 && !bounds.intersect(clip).is_empty() {
                let painted = self.painted.get(key)?;
                if painted.snapshot.preparing {
                    return None;
                }
                has_paint = true;
            }
            rows.push((hash, bounds));
        }
        has_paint.then_some(Layout { clip, rows })
    }

    fn sync_keys(&mut self, epoch: u64, rows: &[(Row, u64)]) {
        if self.keys_epoch == Some(epoch) {
            return;
        }
        self.previous = None;
        self.keys_epoch = Some(epoch);
        self.row_keys = rows.iter().map(|(row, _)| row.key()).collect();
        self.current_versions = self
            .row_keys
            .iter()
            .zip(rows)
            .map(|(key, (_, version))| (key.clone(), *version))
            .collect();
    }
}

#[derive(Debug, thiserror::Error)]
#[error("the transcript viewport belongs to another thread or host")]
pub struct StaleViewportError;

#[derive(Clone, Default)]
pub struct TranscriptObservations(Rc<RefCell<ObservationState>>);

impl std::fmt::Debug for TranscriptObservations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranscriptObservations")
            .finish_non_exhaustive()
    }
}

impl TranscriptObservations {
    #[cfg(feature = "qualification")]
    pub fn qualification_paint_serial(&self) -> u64 {
        self.0.borrow().paint_serial
    }
    pub fn clear(&self) {
        let mut state = self.0.borrow_mut();
        #[cfg(feature = "qualification")]
        let paint_serial = state.paint_serial;
        *state = ObservationState::default();
        #[cfg(feature = "qualification")]
        {
            state.paint_serial = paint_serial;
        }
    }

    pub fn restore_reader(&self, conversation: &Conversation, app: &mut aqua::UiApp) {
        let mut state = self.0.borrow_mut();
        if state.keys_epoch == Some(conversation.rows_epoch()) {
            return;
        }
        if let Some(line) = state.reading.take()
            && !conversation.is_landing()
            && conversation
                .view
                .as_ref()
                .is_some_and(|view| !view.viewport.state().is_following())
            && let Some(index) = conversation.row_position(&line.key)
            && index != line.index
        {
            drop(state);
            line.restore(app, index);
        }
    }

    pub fn note_reader_move(&self) {
        self.0
            .borrow_mut()
            .reader
            .get_or_insert(ReaderMove::Unspecified);
    }

    pub fn note_wheel_glide(&self) {
        self.0.borrow_mut().reader.get_or_insert(ReaderMove::Glide);
    }

    pub fn invalidate_layout(&self) {
        self.0.borrow_mut().layout = None;
    }

    pub fn note_reader_direction(&self, toward_end: bool) {
        self.0.borrow_mut().reader = Some(if toward_end {
            ReaderMove::Later
        } else {
            ReaderMove::Earlier
        });
    }

    pub fn needs_viewport(&self, conversation: &Conversation) -> bool {
        let state = self.0.borrow();
        conversation.is_landing()
            || state.reader.is_some()
            || state.keys_epoch != Some(conversation.rows_epoch())
    }

    pub(crate) fn viewport_callback(
        &self,
        active: Rc<std::cell::Cell<bool>>,
    ) -> Rc<dyn Fn(CollectionViewport)> {
        let events = self.clone();
        Rc::new(move |viewport| {
            if active.get() {
                events
                    .0
                    .borrow_mut()
                    .events
                    .viewports
                    .push(ViewportObservation {
                        viewport,
                        active: Rc::clone(&active),
                    });
            }
        })
    }

    pub fn callbacks(
        &self,
        snapshot: RowSnapshot,
        markdown: Rc<RefCell<MarkdownOwners>>,
    ) -> (BoundsCallback, BoundsCallback) {
        let snapshot = Rc::new(snapshot);
        let height_events = self.clone();
        let height_key = snapshot.row.key();
        let version = snapshot.version;
        let height_active = Rc::clone(&snapshot.active);
        let height = Rc::new(move |bounds: aqua_core::Rect| {
            let observation = HeightObservation {
                key: height_key.clone(),
                version,
                height: bounds.h,
                active: Rc::clone(&height_active),
            };
            let mut state = height_events.0.borrow_mut();
            let heights = &mut state.events.heights;
            let seen = heights.iter().position(|seen| {
                seen.key == observation.key && Rc::ptr_eq(&seen.active, &observation.active)
            });
            match seen {
                Some(index) => heights[index] = observation,
                None => heights.push(observation),
            }
        });
        let paint_events = self.clone();
        let paint_key = snapshot.row.key();
        let painted = Rc::new(move |bounds| {
            let proof = match snapshot.row.semantic() {
                Row::Text {
                    id,
                    slot: Slot::Prose,
                    block,
                    ..
                } => markdown.borrow().capture_projected(
                    &BodyKey {
                        item: id.clone(),
                        slot: Slot::Prose,
                    },
                    *block,
                ),
                Row::Projected { .. }
                | Row::Work { .. }
                | Row::WorkHeader(_)
                | Row::WorkEntry { .. }
                | Row::Chain { .. }
                | Row::Text { .. }
                | Row::Prompt(_)
                | Row::Compaction(_)
                | Row::Failure(..)
                | Row::Notice(..)
                | Row::Image(_)
                | Row::Unread
                | Row::Status(_)
                | Row::AgentResult(_)
                | Row::AgentStatus(..) => None,
            };
            let mut state = paint_events.0.borrow_mut();
            #[cfg(feature = "qualification")]
            {
                state.paint_serial = state.paint_serial.saturating_add(1);
            }
            let painted = Rc::new(PaintedRow {
                snapshot: Rc::clone(&snapshot),
                bounds,
                proof,
                #[cfg(feature = "qualification")]
                serial: state.paint_serial,
            });
            match state.painted.get_mut(&paint_key) {
                Some(slot) => *slot = Rc::clone(&painted),
                None => {
                    state.painted.insert(paint_key.clone(), Rc::clone(&painted));
                }
            }
            let queued = &mut state.events.painted;
            let seen = queued.iter().position(|(key, seen)| {
                *key == paint_key && Rc::ptr_eq(&seen.snapshot.active, &painted.snapshot.active)
            });
            match seen {
                Some(index) => queued[index].1 = painted,
                None => queued.push((paint_key.clone(), painted)),
            }
        });
        (height, painted)
    }

    pub fn drain(&self) -> ObservationEvents {
        let QueuedEvents {
            viewports,
            heights,
            painted,
        } = std::mem::take(&mut self.0.borrow_mut().events);
        ObservationEvents {
            viewports,
            heights,
            painted: painted.into_iter().map(|(_, painted)| painted).collect(),
        }
    }

    pub fn on_screen(&self, app: &aqua::UiApp, conversation: &Conversation) -> Vec<Rc<PaintedRow>> {
        let mut state = self.0.borrow_mut();
        state.sync_keys(conversation.rows_epoch(), &conversation.rows);
        state
            .painted
            .iter()
            .filter(|(key, painted)| {
                painted.snapshot.active.get()
                    && state.current_versions.get(*key) == Some(&painted.snapshot.version)
            })
            .filter_map(|(key, painted)| {
                let node = app.tree().last_node_with_key(row_key_hash(key))?;
                let bounds = app.tree().pre_transform_rect(node)?;
                let bounds = aqua_core::Rect {
                    h: (bounds.h - painted.snapshot.end).max(0.0),
                    ..bounds
                };
                Some(Rc::new(PaintedRow {
                    bounds,
                    ..PaintedRow::clone(painted)
                }))
            })
            .collect()
    }

    pub fn confirm_layout(
        &self,
        conversation: &mut Conversation,
        core: &editor_core::Core,
        app: &aqua::UiApp,
        scope: &PresentationScope,
        viewport: CollectionViewport,
        clip: aqua_core::Rect,
    ) -> Result<bool, StaleViewportError> {
        let mut state = self.0.borrow_mut();
        match state.layout.take() {
            Some(LayoutCheck::Scheduled(layout)) => {
                state.layout = Some(LayoutCheck::Measuring(layout));
                return Ok(true);
            }
            Some(check @ LayoutCheck::Measuring(_)) => state.layout = Some(check),
            None if conversation.landing
                != Some(crate::conversation::controller::Landing::Measuring) =>
            {
                return Ok(false);
            }
            None => {}
        }
        let latest = state
            .events
            .viewports
            .iter()
            .rfind(|event| event.active.get());
        let viewport = latest.map_or(viewport, |event| event.viewport);
        drop(state);
        self.observe_viewport(conversation, core, app, scope, viewport, clip)
    }

    pub fn observe_viewport(
        &self,
        conversation: &mut Conversation,
        core: &editor_core::Core,
        app: &aqua::UiApp,
        scope: &PresentationScope,
        viewport: CollectionViewport,
        clip: aqua_core::Rect,
    ) -> Result<bool, StaleViewportError> {
        if !scope.current(conversation, core) {
            return Err(StaleViewportError);
        }
        let visible = viewport.visible.start..viewport.visible.end;
        conversation.observe_visible_rows(visible, viewport.mounted.start..viewport.mounted.end);
        let mut state = self.0.borrow_mut();
        state.sync_keys(conversation.rows_epoch(), &conversation.rows);
        let ObservationState {
            painted,
            current_versions,
            ..
        } = &mut *state;
        painted.retain(|key, painted| {
            painted.snapshot.active.get()
                && current_versions.get(key) == Some(&painted.snapshot.version)
        });
        let compact = conversation.view.as_ref().is_some_and(ThreadView::compact);
        let movement = state.movement(viewport, compact);
        if let Some(direction) = movement {
            reader_scrolled(conversation, core, viewport, direction);
        }
        state.reading = ReadingLine::capture(conversation, app, viewport, clip);
        let ready = conversation.view.as_ref().is_some_and(|view| {
            view.viewport.loaded()
                && (!view.viewport.state().is_following()
                    || (viewport.distance_from_end <= 1.0
                        && viewport.visible.end == conversation.rows.len()))
        });
        let landing = conversation.is_landing();
        let mut prefetch = false;
        if (!landing || ready)
            && conversation.work_idle()
            && conversation.load_error.is_none()
            && let Some(view) = &conversation.view
            && !view.viewport.in_flight
        {
            let buffer = landing
                && conversation.work_boundaries.is_empty()
                && viewport.viewport_height > 0.0
                && viewport.distance_from_start < OVERSCAN_PIXELS
                && !state.buffered
                && view.can_buffer_history();
            let earlier = !view.viewport.exhausted
                && movement == Some(ReaderMove::Earlier)
                && near_start(viewport, compact);
            let intent = movement.filter(|direction| *direction != ReaderMove::Glide);
            if let Some(first) = requested_work(conversation, viewport, intent) {
                conversation.load_work(core, first);
            } else if view.viewport.gap.is_some()
                && viewport.distance_from_end < OVERSCAN_PIXELS
                && (movement == Some(ReaderMove::Later)
                    || (!earlier && should_restore_reply(conversation, view, viewport)))
            {
                conversation.viewport(core, crate::conversation::viewport::Input::BottomReached);
            } else if (earlier || buffer) && !has_stored_prefix(conversation) {
                if buffer && viewport.distance_from_start > 1.0 {
                    prefetch = true;
                } else {
                    state.buffered |= buffer;
                    conversation.viewport(core, crate::conversation::viewport::Input::TopReached);
                    state.layout = None;
                    return Ok(false);
                }
            }
        }
        let previous = state.layout.take().map(|check| match check {
            LayoutCheck::Scheduled(layout) | LayoutCheck::Measuring(layout) => layout,
        });
        if !landing || !ready || !conversation.work_idle() {
            return Ok(false);
        }
        let Some(layout) = state.visible_layout(app, viewport, clip) else {
            return Ok(false);
        };
        if previous.as_ref() == Some(&layout) {
            conversation.landed();
            if prefetch {
                state.buffered = true;
                conversation.viewport(core, crate::conversation::viewport::Input::TopReached);
            }
            Ok(false)
        } else {
            state.layout = Some(LayoutCheck::Scheduled(layout));
            Ok(true)
        }
    }
}

pub struct ObservedRead {
    candidate: crate::conversation::read::ReadCandidate,
    snapshot: Rc<RowSnapshot>,
    scope: PresentationScope,
    proof: ReadProof,
}

impl std::fmt::Debug for ObservedRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObservedRead").finish_non_exhaustive()
    }
}

enum ReadProof {
    Inline(ProjectedProof),
    Stored(
        std::rc::Weak<RefCell<crate::conversation::stored::StoredConversation>>,
        Box<crate::conversation::stored::StoredProof>,
    ),
    Row,
}

fn is_last_row_for_item(conversation: &Conversation, row: &Row, item: &artisan_api::Item) -> bool {
    conversation.row_position(&row.key()).is_some_and(|index| {
        !conversation.rows[index + 1..]
            .iter()
            .any(|(later, _)| later.last_anchor() == Some(&item.id))
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "verifying a painted row snapshot against its conversation, presentation scope, and proof"
)]
fn prepared_snapshot(
    conversation: &Conversation,
    row: &Row,
    item: &artisan_api::Item,
    snapshot: &RowSnapshot,
    scope: &PresentationScope,
    proof: &ReadProof,
    markdown: &MarkdownOwners,
    live_current: bool,
) -> bool {
    if !snapshot.active.get()
        || !snapshot
            .reveal_ready
            .as_ref()
            .is_none_or(|ready| ready.get())
        || snapshot.item_seq != Some(item.seq)
    {
        return false;
    }
    match proof {
        ReadProof::Stored(owner, proof) => owner
            .upgrade()
            .is_some_and(|owner| proof.accepts(&owner.borrow(), scope, row, item)),
        ReadProof::Inline(proof) => {
            let Some(source) = snapshot.source.as_deref() else {
                return false;
            };
            matches!(row.semantic(), Row::Text { id, slot: Slot::Prose, .. } if *id == item.id)
                && (if snapshot.live.is_some() {
                    live_current
                } else {
                    matches!(&item.kind, artisan_api::ItemKind::AssistantMessage { text: artisan_api::TextContent::Inline(text), .. } if text == source)
                })
                && markdown.accepts_projected(scope, proof, source)
        }
        ReadProof::Row => {
            live_current
                && !matches!(
                    row.semantic(),
                    Row::Text { slot, .. }
                        if matches!(slot, Slot::Prose)
                            || matches!(slot.text(item), Some(artisan_api::TextContent::Stored(_)))
                )
                && is_last_row_for_item(conversation, row, item)
        }
    }
}

impl PaintedRow {
    pub fn capture(
        &self,
        conversation: &Conversation,
        core: &editor_core::Core,
        markdown: &MarkdownOwners,
        scope: &PresentationScope,
        clip: aqua_core::Rect,
        window_active: bool,
    ) -> Option<ObservedRead> {
        if !self.snapshot.active.get()
            || !scope.current(conversation, core)
            || !crate::conversation::read::painted(
                self.bounds,
                clip,
                window_active,
                self.snapshot.revealed,
            )
        {
            return None;
        }
        let stored = self.snapshot.stored.clone();
        let inline = self.proof.clone();
        let proof = match (stored, inline) {
            (Some((owner, proof)), _) => ReadProof::Stored(owner, Box::new(proof)),
            (None, Some(proof)) => ReadProof::Inline(proof),
            (None, None) => ReadProof::Row,
        };
        let key = self.snapshot.row.key();
        let (row, version) = conversation.rows.get(conversation.row_position(&key)?)?;
        if *version != self.snapshot.version {
            return None;
        }
        let live_current = self
            .snapshot
            .live
            .as_ref()
            .is_none_or(|live| live.complete(conversation, core));
        let candidate =
            crate::conversation::read::capture(conversation, core, row, |row, item| {
                prepared_snapshot(
                    conversation,
                    row,
                    item,
                    &self.snapshot,
                    scope,
                    &proof,
                    markdown,
                    live_current,
                )
            })?;
        Some(ObservedRead {
            candidate,
            snapshot: Rc::clone(&self.snapshot),
            scope: scope.clone(),
            proof,
        })
    }
}

impl ObservedRead {
    #[cfg(feature = "qualification")]
    pub fn observed_seq(&self) -> Seq {
        self.candidate.observed_seq()
    }

    pub fn acknowledge(
        self,
        conversation: &Conversation,
        core: &mut editor_core::Core,
        markdown: &MarkdownOwners,
    ) -> bool {
        if !self.snapshot.active.get()
            || !self.scope.current(conversation, core)
            || conversation
                .row_position(&self.snapshot.row.key())
                .and_then(|index| conversation.rows.get(index))
                .is_none_or(|(_, version)| *version != self.snapshot.version)
        {
            return false;
        }
        let live_current = self
            .snapshot
            .live
            .as_ref()
            .is_none_or(|live| live.complete(conversation, core));
        crate::conversation::read::acknowledge(&self.candidate, conversation, core, |row, item| {
            prepared_snapshot(
                conversation,
                row,
                item,
                &self.snapshot,
                &self.scope,
                &self.proof,
                markdown,
                live_current,
            )
        })
    }
}

pub fn row_key_hash(key: &RowKey) -> aqua_ui::tree::KeyHash {
    const LIMIT: usize = 2_048;
    thread_local! {
        static HASHES: RefCell<std::collections::HashMap<RowKey, aqua_ui::tree::KeyHash>> =
            RefCell::new(std::collections::HashMap::new());
    }
    HASHES.with(|hashes| {
        let mut hashes = hashes.borrow_mut();
        if let Some(hash) = hashes.get(key) {
            return *hash;
        }
        if hashes.len() >= LIMIT {
            hashes.clear();
            hashes.shrink_to_fit();
        }
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(format!("{key:?}")));
        hashes.insert(key.clone(), hash);
        hash
    })
}

pub fn apply_heights(
    conversation: &mut Conversation,
    heights: impl IntoIterator<Item = HeightObservation>,
) -> bool {
    let mut changed = false;
    for HeightObservation {
        key,
        version,
        height,
        active,
    } in heights
    {
        if !active.get()
            || !height.is_finite()
            || height < 0.0
            || conversation
                .row_position(&key)
                .and_then(|index| conversation.rows.get(index))
                .is_none_or(|(_, current)| *current != version)
        {
            continue;
        }
        if conversation.row_heights.get(&key) != Some(&height) {
            conversation.row_heights.insert(key, height);
            changed = true;
        }
    }
    changed
}

#[derive(Clone)]
struct TranscriptRow {
    index: usize,
    key: RowKey,
}

pub type BatchedRowFactory = Rc<
    dyn Fn(
        usize,
        &RowKey,
    ) -> Result<
        aqua_ui::collection::BatchedCollectionRow,
        aqua_ui::collection_runtime::CollectionError,
    >,
>;

pub type LayoutBatchedRowFactory = Rc<
    dyn Fn(
        usize,
        &RowKey,
        &aqua_ui::collection_runtime::CollectionLayout,
    ) -> Result<
        aqua_ui::collection::BatchedCollectionRow,
        aqua_ui::collection_runtime::CollectionError,
    >,
>;

pub type RowRevision = Rc<dyn Fn(usize, &RowKey) -> Option<u64>>;

const TRANSCRIPT_MAX_WIDTH: f32 = 768.0;

pub fn layout_batched_list(
    conversation: &Conversation,
    estimated_height: f32,
    row: LayoutBatchedRowFactory,
    revision: RowRevision,
    viewport: Rc<dyn Fn(CollectionViewport)>,
    initial_height: InitialHeight,
) -> Element {
    let rows: Vec<_> = conversation
        .rows
        .iter()
        .enumerate()
        .map(|(index, (row, _))| TranscriptRow {
            index,
            key: row.key(),
        })
        .collect();
    let heights = rows.clone();
    let epoch = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        conversation.rows_epoch().hash(&mut hasher);
        rows.len().hash(&mut hasher);
        rows.first().map(|row| &row.key).hash(&mut hasher);
        rows.last().map(|row| &row.key).hash(&mut hasher);
        hasher.finish()
    };
    let alignment = match conversation
        .view
        .as_ref()
        .map(|view| view.viewport.short_alignment)
    {
        Some(ShortAlignment::Tail) => aqua_ui::JustifyContent::SAFE_END,
        Some(ShortAlignment::Start) | None => aqua_ui::JustifyContent::START,
    };
    let list = List::new()
        .items(rows)
        .shape_epoch(epoch)
        .key(|row: &TranscriptRow| format!("{:?}", row.key))
        .revision(move |entry: &TranscriptRow| revision(entry.index, &entry.key))
        .try_batched_row_with_layout(move |entry: &TranscriptRow, layout| {
            row(entry.index, &entry.key, layout)
        })
        .width_class(|width| width.min(TRANSCRIPT_MAX_WIDTH))
        .virtualize()
        .estimated_row_height(Length::Px(estimated_height))
        .overscan(0)
        .overscan_pixels(transcript_overscan_pixels(conversation))
        .initial_height(move |index| initial_height(index, &heights[index].key))
        .on_viewport(move |event| viewport(event))
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .justify(alignment)
                .height(Length::Pct(100.0)),
        )
        .build()
        .with_key("conversation-transcript");
    crate::conversation::announce::announced(
        list,
        &crate::conversation::announce::current(conversation),
    )
}

fn near_start(viewport: CollectionViewport, compact: bool) -> bool {
    if compact {
        viewport.viewport_height > 0.0 && viewport.distance_from_start < OVERSCAN_PIXELS
    } else {
        crate::conversation::scroll::wants_older(
            viewport.viewport_height,
            -viewport.distance_from_start,
        )
    }
}

fn reader_scrolled(
    conversation: &mut Conversation,
    core: &editor_core::Core,
    viewport: CollectionViewport,
    movement: ReaderMove,
) {
    if let Some(position) = conversation
        .view
        .as_ref()
        .and_then(|view| view.items.last_key_value().map(|(position, _)| *position))
    {
        conversation
            .reveal
            .borrow_mut()
            .rush(position.saturating_add(1));
    }
    let at_tail = viewport.distance_from_end <= 1.0
        && conversation.view.as_ref().is_some_and(|view| {
            view.viewport.gap.is_none()
                && match movement {
                    ReaderMove::Earlier => {
                        view.viewport.exhausted && conversation.work_boundaries.is_empty()
                    }
                    ReaderMove::Glide => view.viewport.state().is_following(),
                    ReaderMove::Later | ReaderMove::Unspecified => true,
                }
        });
    if let Some(input) = crate::conversation::scroll::scrolled(
        conversation,
        viewport.visible.start..viewport.visible.end,
        at_tail,
    ) {
        conversation.viewport(core, input);
    }
}

fn has_stored_prefix(conversation: &Conversation) -> bool {
    conversation.rows.first().is_some_and(|(row, _)| {
        row.visual().is_some_and(|visual| visual > 0)
            || matches!(row.semantic(), Row::Text { id, slot, block, .. }
                if *block > 0 && conversation.view.as_ref()
                    .and_then(|view| view.item(id))
                    .and_then(|item| slot.text(item))
                    .is_some_and(|text| matches!(text, artisan_api::TextContent::Stored(_))))
    })
}

fn should_restore_reply(
    conversation: &Conversation,
    view: &ThreadView,
    viewport: CollectionViewport,
) -> bool {
    viewport.visible.start < viewport.visible.end
        && viewport.visible.end == conversation.rows.len()
        && matches!(
            conversation.rows.last().map(|(row, _)| row.semantic()),
            Some(Row::Work { run: Some(run), .. } | Row::WorkHeader(run))
                if view.work_open.get(run) == Some(&false)
                    && conversation.runs.get(run).is_some_and(|turn| turn.phase.answered())
        )
}

fn requested_work(
    conversation: &Conversation,
    viewport: CollectionViewport,
    movement: Option<ReaderMove>,
) -> Option<Seq> {
    use crate::conversation::fold::WorkDemand;
    let visible = viewport.visible.start..viewport.visible.end;
    if visible.is_empty() || viewport.viewport_height <= 0.0 {
        return None;
    }
    conversation
        .work_boundaries
        .iter()
        .rev()
        .filter(|boundary| movement.is_some() || boundary.demand == WorkDemand::Visible)
        .find_map(|boundary| {
            let index = match &boundary.before {
                Some(key) => conversation.row_position(key).or_else(|| {
                    conversation
                        .rows
                        .iter()
                        .position(|(row, _)| &row.semantic().key() == key)
                })?,
                None => conversation.rows.len(),
            };
            let on_screen = visible.contains(&index)
                || (index == conversation.rows.len() && visible.end == index);
            let close = match movement {
                Some(ReaderMove::Earlier) => {
                    (visible.start.saturating_sub(8)..=visible.end).contains(&index)
                }
                Some(ReaderMove::Later) => {
                    viewport.distance_from_start > 0.0
                        && (visible.start..=visible.end.saturating_add(8)).contains(&index)
                }
                Some(ReaderMove::Unspecified) => on_screen,
                Some(ReaderMove::Glide) | None => false,
            };
            (close || (on_screen && boundary.demand == WorkDemand::Visible))
                .then_some(boundary.first)
        })
}

const OVERSCAN_PIXELS: f32 = 320.0;

fn overscan_from_environment(name: &str, fallback: f32) -> f32 {
    match std::env::var(name) {
        Ok(value) => value.parse().unwrap_or_else(|error| {
            tracing::warn!(name, value, %error, fallback, "read overscan override; using the default");
            fallback
        }),
        Err(std::env::VarError::NotPresent) => fallback,
        Err(error @ std::env::VarError::NotUnicode(_)) => {
            tracing::warn!(name, %error, fallback, "read overscan override; using the default");
            fallback
        }
    }
}

fn transcript_overscan_pixels(conversation: &Conversation) -> f32 {
    let settled = overscan_from_environment("AQUA_OVERSCAN_PX", OVERSCAN_PIXELS);
    if conversation.landing.is_some() {
        overscan_from_environment("AQUA_LANDING_OVERSCAN_PX", OVERSCAN_PIXELS).min(settled)
    } else {
        settled
    }
}

#[cfg(test)]
#[path = "../../../tests/conversation/view/transcript.rs"]
mod tests;
