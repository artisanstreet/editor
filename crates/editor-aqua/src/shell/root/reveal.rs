use super::RootViews;
use crate::conversation::controller::Conversation;
use crate::conversation::viewport::Jump;
use crate::shell::host::Shell;
use crate::sidebar::list::HitRow;
use aqua::UiApp;
use aqua_core::NodeId;
use aqua_ui::tree::NodeKind;
use artisan_api::folded::{Folded, needle as fold};
use std::time::Duration;
use web_time::Instant;

const PATIENCE: Duration = Duration::from_secs(8);
const DEEPEN_AFTER: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Progress {
    Idle,
    Waiting,
    Acted,
}

pub(super) const POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Opening,
    Jumped(Instant),
    Deepened,
}

pub(super) struct Reveal {
    hit: HitRow,
    needle: String,
    stage: Stage,
    until: Instant,
}

impl Reveal {
    pub(super) fn new(hit: HitRow, now: Instant) -> Self {
        let needle = fold(&hit.needle);
        Self {
            hit,
            needle,
            stage: Stage::Opening,
            until: now + PATIENCE,
        }
    }
}

pub fn find_ignoring_case(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    find_folded(text, &fold(needle))
}

fn find_folded(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    Folded::new(text).find(needle)
}

pub fn estimated_row(rows: &[usize], depth: (u32, u32)) -> Option<usize> {
    let last = rows.len().checked_sub(1)?;
    let share = f64::from(depth.0) / f64::from(depth.1.max(1));
    let index =
        crate::measure::saturate_row((share.clamp(0.0, 1.0) * crate::measure::index(last)).round());
    rows.get(index.min(last)).copied()
}

fn item_rows(conversation: &Conversation, hit: &HitRow) -> Vec<usize> {
    conversation
        .rows
        .iter()
        .enumerate()
        .filter(|(_, (row, _))| row.anchor() == Some(&hit.item))
        .map(|(index, _)| index)
        .collect()
}

fn shown_match(
    ui: &UiApp,
    conversation: &Conversation,
    hit: &HitRow,
    needle: &str,
) -> Option<(NodeId, std::ops::Range<usize>)> {
    item_rows(conversation, hit).into_iter().find_map(|index| {
        let key = crate::conversation::view::transcript::row_key_hash(
            &conversation.rows.get(index)?.0.key(),
        );
        let mut pending = vec![ui.tree().sole_node_with_key(key)?];
        while let Some(node) = pending.pop() {
            let record = ui.tree().get(node)?;
            pending.extend(record.children.iter().rev().copied());
            if let NodeKind::Text(text) = &record.kind
                && let Some(found) = find_folded(text.text(), needle)
            {
                return Some((node, found));
            }
        }
        None
    })
}

impl RootViews {
    pub(super) fn advance_reveal(&mut self, shell: &mut Shell, ui: &mut UiApp) -> Progress {
        let Some(reveal) = self.navigation_views.reveal.as_mut() else {
            return Progress::Idle;
        };
        let now = shell.core.clock().now();
        if now >= reveal.until {
            tracing::info!(
                thread = %reveal.hit.thread,
                item = %reveal.hit.item,
                "gave up selecting a search hit in the transcript"
            );
            self.navigation_views.reveal = None;
            return Progress::Idle;
        }
        let core = &shell.core;
        let Some(workspace) = shell.entry.workspace_mut() else {
            return Progress::Waiting;
        };
        let conversation = &mut workspace.conversation;
        let ready = conversation.agent.is_none()
            && !conversation.is_landing()
            && conversation
                .open
                .as_ref()
                .is_some_and(|(_, thread)| thread == &reveal.hit.thread)
            && conversation
                .view
                .as_ref()
                .is_some_and(|view| view.viewport.loaded());
        if !ready {
            return Progress::Waiting;
        }
        match reveal.stage {
            Stage::Opening => {
                conversation.jump(core, Jump::To(reveal.hit.position));
                reveal.stage = Stage::Jumped(now);
                return Progress::Acted;
            }
            Stage::Jumped(_) | Stage::Deepened => {}
        }
        if let Some((node, range)) = shown_match(ui, conversation, &reveal.hit, &reveal.needle) {
            return if ui.select_text(node, range) {
                self.navigation_views.reveal = None;
                Progress::Acted
            } else {
                Progress::Waiting
            };
        }
        if let Stage::Jumped(at) = reveal.stage
            && now.saturating_duration_since(at) >= DEEPEN_AFTER
        {
            let rows = item_rows(conversation, &reveal.hit);
            reveal.stage = Stage::Deepened;
            if let Some(row) = estimated_row(&rows, reveal.hit.depth).filter(|_| rows.len() > 1) {
                conversation.reveal_row(row);
                return Progress::Acted;
            }
        }
        Progress::Waiting
    }
}
