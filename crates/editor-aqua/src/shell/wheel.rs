mod picker;
pub use picker::PickerPan;

use crate::conversation::scroll::{self, Step};
use crate::ui::text::wheel_glide::{WheelGlide, WheelInput};
use aqua::Instant;
use aqua::UiApp;
use aqua_core::{InputEvent, NodeId, Point, PointerEvent};

pub(crate) const THREADS: &str = "sidebar-threads";
const SETTLED_THREADS: &str = "sidebar-settled-threads";
pub use crate::ui::scroll::MODEL_MENU;
const PROJECT_TREE: &str = "artisan-project-tree";
const SETTINGS_PAGE: &str = "settings-main-scroll";
const SETTINGS_NAV: &str = "settings-dialog-nav";
const SETTINGS_LICENCES: &str = "settings-licences";
const SETTINGS_ARCHIVE: &str = "archived-threads";
const SETTINGS_PROMPT: &str = "global-prompt-scroll";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Transcript,
    Threads,
    SettledThreads,
    Conversations,
    Model,
    Select,
    Tree,
    SettingsPage,
    SettingsNav,
    SettingsLicences,
    SettingsArchive,
    SettingsPrompt,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    offset: f32,
    x: f32,
    max: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-frame outcomes that merge by OR across surfaces, not states of one machine"
)]
pub struct Advance {
    pub moved: bool,
    pub active: bool,
    pub threads_moved: bool,
    pub transcript_moved: bool,
}

impl Advance {
    fn merge(self, other: Self) -> Self {
        Self {
            moved: self.moved || other.moved,
            active: self.active || other.active,
            threads_moved: self.threads_moved || other.threads_moved,
            transcript_moved: self.transcript_moved || other.transcript_moved,
        }
    }
}

#[derive(Debug, Default)]
pub struct WheelGlides {
    pointer: Option<PointerEvent>,
    glides: [WheelGlide; Surface::ALL.len()],
}

pub use crate::ui::scroll::key_hash;

pub fn keyed_node(ui: &UiApp, key: &str) -> Option<NodeId> {
    ui.tree().sole_node_with_key(key_hash(key))
}

pub fn repaint(ui: &mut UiApp, key: &str) -> bool {
    keyed_node(ui, key).is_some_and(|node| ui.tree_mut().get_mut(node).is_some())
}

#[must_use]
pub(crate) fn viewport_height(ui: &UiApp, key: &str) -> Option<f32> {
    keyed_node(ui, key)
        .and_then(|node| ui.tree().rect(node))
        .map(|rect| rect.h)
}

#[must_use]
pub fn kept_offset(ui: &UiApp, key: &str) -> Point {
    keyed_node(ui, key)
        .and_then(|node| ui.tree().scroll_offset(node))
        .unwrap_or(Point::ZERO)
}

impl Surface {
    const ALL: [Self; 12] = [
        Self::Select,
        Self::Model,
        Self::Tree,
        Self::SettingsLicences,
        Self::SettingsArchive,
        Self::SettingsPrompt,
        Self::SettingsNav,
        Self::SettingsPage,
        Self::Threads,
        Self::SettledThreads,
        Self::Conversations,
        Self::Transcript,
    ];

    const fn index(self) -> usize {
        match self {
            Self::Model => 0,
            Self::Tree => 1,
            Self::SettingsLicences => 2,
            Self::SettingsArchive => 3,
            Self::SettingsPrompt => 4,
            Self::SettingsNav => 5,
            Self::SettingsPage => 6,
            Self::Threads => 7,
            Self::Transcript => 8,
            Self::SettledThreads => 9,
            Self::Select => 10,
            Self::Conversations => 11,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Transcript => "conversation-transcript",
            Self::Threads => THREADS,
            Self::SettledThreads => SETTLED_THREADS,
            Self::Conversations => "daemon-projects",
            Self::Model => MODEL_MENU,
            Self::Select => editor_ui::select::SCROLLER,
            Self::Tree => PROJECT_TREE,
            Self::SettingsPage => SETTINGS_PAGE,
            Self::SettingsNav => SETTINGS_NAV,
            Self::SettingsLicences => SETTINGS_LICENCES,
            Self::SettingsArchive => SETTINGS_ARCHIVE,
            Self::SettingsPrompt => SETTINGS_PROMPT,
        }
    }

    fn node(self, ui: &UiApp) -> Option<NodeId> {
        keyed_node(ui, self.key())
    }

    fn metrics(ui: &UiApp, node: NodeId) -> Option<Metrics> {
        let offset = ui.tree().scroll_offset(node)?;
        let rect = ui.tree().rect(node)?;
        let content = ui.tree().content_size(node)?;
        Some(Metrics {
            offset: offset.y,
            x: offset.x,
            max: (content.h - rect.h).max(0.0),
        })
    }

    fn write(self, ui: &mut UiApp, metrics: Metrics, offset: f32) -> bool {
        match self {
            Self::Transcript => scroll::apply_step(
                ui,
                Step::Scroll {
                    offset: -offset,
                    continue_animation: true,
                },
                metrics.x,
            ),
            Self::Threads
            | Self::SettledThreads
            | Self::SettingsLicences
            | Self::SettingsArchive => {
                ui.scroll_collection_to(self.key(), Point::new(metrics.x, offset))
            }
            Self::Select
            | Self::Conversations
            | Self::Model
            | Self::Tree
            | Self::SettingsPage
            | Self::SettingsNav
            | Self::SettingsPrompt => self
                .node(ui)
                .is_some_and(|node| ui.tree_mut().scroll_to(node, Point::new(metrics.x, offset))),
        }
    }
}

pub(crate) fn targets_transcript(ui: &UiApp, at: Point, delta_y: f32) -> bool {
    let Some(node) = Surface::Transcript.node(ui) else {
        return false;
    };
    let hit = aqua_ui::events::hit_test(ui.tree(), at);
    under(ui, hit, node) && !closer_scroller(ui, hit, node, delta_y)
}

fn under(ui: &UiApp, hit: Option<NodeId>, surface: NodeId) -> bool {
    let mut cursor = hit;
    while let Some(node) = cursor {
        if node == surface {
            return true;
        }
        cursor = ui.tree().get(node).and_then(|record| record.parent);
    }
    false
}

fn can_scroll(metrics: Metrics, delta_y: f32) -> bool {
    const EPSILON: f32 = 0.5;
    if metrics.max <= EPSILON {
        return false;
    }
    if delta_y > 0.0 {
        metrics.offset < metrics.max - EPSILON
    } else {
        delta_y < 0.0 && metrics.offset > EPSILON
    }
}

fn closer_scroller(ui: &UiApp, hit: Option<NodeId>, surface: NodeId, delta_y: f32) -> bool {
    let mut cursor = hit;
    while let Some(node) = cursor {
        if node == surface {
            return false;
        }
        if ui
            .tree()
            .get(node)
            .and_then(|record| record.debug_selector.as_deref())
            == Some(crate::ui::preferences::WHEEL_ZOOM)
        {
            return true;
        }
        if matches!(
            ui.tree().get(node).map(|record| &record.kind),
            Some(aqua_ui::tree::NodeKind::Scroll(_))
        ) && Surface::metrics(ui, node).is_some_and(|metrics| can_scroll(metrics, delta_y))
        {
            return true;
        }
        cursor = ui.tree().get(node).and_then(|record| record.parent);
    }
    false
}

impl WheelGlides {
    pub(super) fn beyond_transcript(&self, ui: &UiApp, input: &InputEvent) -> Option<f32> {
        let InputEvent::Scroll { at, delta, .. } = input else {
            return None;
        };
        let wheel = WheelInput::classify(*delta)?;
        let delta = delta.logical();
        let metrics = Surface::metrics(ui, Surface::Transcript.node(ui)?)?;
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let distance = if reduced || delta.x != 0.0 {
            delta.y
        } else {
            self.glides[Surface::Transcript.index()].distance_after(wheel)
        };
        let target = metrics.offset + distance;
        let crosses_edge = (target < 0.0 && metrics.offset > 0.0)
            || (target > metrics.max && metrics.offset < metrics.max);
        (crosses_edge && targets_transcript(ui, *at, delta.y)).then_some(distance)
    }

    fn glide(&mut self, surface: Surface) -> &mut WheelGlide {
        &mut self.glides[surface.index()]
    }

    pub fn offer(&mut self, ui: &UiApp, input: &InputEvent, now: Instant) -> Option<Surface> {
        let (at, scroll) = match input {
            InputEvent::Scroll { at, delta, .. } => (at, delta),
            InputEvent::PointerMove(pointer) | InputEvent::PointerUp(pointer, _) => {
                self.pointer = Some(*pointer);
                return None;
            }
            InputEvent::KeyDown(_) => {
                self.glide(Surface::Select).cancel();
                return None;
            }
            InputEvent::PointerDown(..)
            | InputEvent::PointerCancel { .. }
            | InputEvent::PointerLeft
            | InputEvent::Focused(false) => {
                self.glide(Surface::Select).cancel();
                self.glide(Surface::Conversations).cancel();
                self.pointer = None;
                return None;
            }
            InputEvent::Gesture { .. }
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::Focused(true)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. } => return None,
        };
        let delta = scroll.logical();
        let hit = {
            let _tm = crate::shell::application::Tm::new("wheel.hit");
            aqua_ui::events::hit_test(ui.tree(), *at)
        };
        let mut fallback = None;
        let mut chosen = None;
        for surface in Surface::ALL {
            let Some(node) = surface.node(ui) else {
                continue;
            };
            if !under(ui, hit, node) {
                continue;
            }
            if closer_scroller(ui, hit, node, delta.y) {
                return None;
            }
            let Some(metrics) = Surface::metrics(ui, node) else {
                continue;
            };
            if fallback.is_none() {
                fallback = Some((surface, metrics));
            }
            if can_scroll(metrics, delta.y) {
                chosen = Some((surface, metrics));
                break;
            }
        }
        let (surface, metrics) = chosen.or(fallback)?;
        let reduced = ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let glide = self.glide(surface);
        match WheelInput::classify(*scroll) {
            Some(input) if !reduced && delta.x == 0.0 => {
                glide.push_down(metrics.offset, input, metrics.max, now);
                Some(surface)
            }
            _ => {
                glide.cancel();
                None
            }
        }
    }

    pub fn advance(&mut self, ui: &mut UiApp, now: Instant) -> Advance {
        Surface::ALL
            .into_iter()
            .fold(Advance::default(), |advance, surface| {
                advance.merge(self.advance_surface(ui, surface, now))
            })
    }

    fn advance_surface(&mut self, ui: &mut UiApp, surface: Surface, now: Instant) -> Advance {
        let glide = self.glide(surface);
        if !glide.active() {
            return Advance::default();
        }
        let Some(metrics) = surface.node(ui).and_then(|node| Surface::metrics(ui, node)) else {
            self.glide(surface).cancel();
            return Advance::default();
        };
        let glide = self.glide(surface);
        let next = glide.step_down(metrics.offset, metrics.max, now);
        let active = glide.active();
        let moved = next.is_some_and(|next| surface.write(ui, metrics, next));
        if moved && matches!(surface, Surface::Select | Surface::Conversations) {
            self.refresh_hover(ui);
        }
        Advance {
            moved,
            active,
            threads_moved: moved && matches!(surface, Surface::Threads | Surface::SettledThreads),
            transcript_moved: moved && surface == Surface::Transcript,
        }
    }

    pub(crate) fn cancel_transcript(&mut self) {
        self.glide(Surface::Transcript).cancel();
    }

    pub fn active(&self) -> bool {
        self.glides.iter().any(WheelGlide::active)
    }

    pub(super) fn refresh_hover(&self, ui: &mut UiApp) {
        let Some(pointer) = self.pointer else {
            return;
        };
        let tree = ui.tree();
        if pointer.buttons == 0
            && tree.pointer_position() == Some(pointer.position)
            && !tree.input_is_captured()
            && let Some(rows) = [Surface::Select, Surface::Conversations]
                .into_iter()
                .filter_map(|surface| surface.node(ui))
                .find(|&node| {
                    tree.visual_rect(node)
                        .is_some_and(|rect| rect.contains(pointer.position))
                        && aqua_ui::events::hit_test(tree, pointer.position)
                            .is_some_and(|hit| tree.is_within(hit, node))
                })
        {
            ui.handle_input(&InputEvent::PointerMove(pointer));
            editor_ui::kit::live::settle_within(ui, rows);
        }
    }
}
