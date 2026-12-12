use super::{Fetch, PAGE, ROWS_PAGE, State, ThreadView};
use crate::conversation::activity::{ActivityCategory, category};
use crate::conversation::fold::{Row, WorkDemand};
use artisan_api::{ItemId, ItemKind, ItemsPage, Seq, WorkSpan};

const MIN_GROUP: usize = 8;

#[derive(Clone, Debug)]
pub(super) struct Summary {
    before: Seq,
    categories: Vec<ActivityCategory>,
    demand: WorkDemand,
}

impl ThreadView {
    pub(crate) fn make_room_for_page(
        &mut self,
        fetch: Fetch,
        incoming: usize,
        rows: &[(Row, u64)],
    ) {
        let State::Reading { anchor, through } = *self.viewport.state() else {
            return;
        };
        let limit = PAGE as usize * 4;
        if !self.compact()
            || !matches!(fetch, Fetch::Older { .. } | Fetch::Newer { .. })
            || self.entries() + incoming <= limit
        {
            return;
        }
        let recent = self.items.keys().rev().nth(ROWS_PAGE as usize - 1).copied();
        for (row, _) in rows {
            let Row::Chain { ids, .. } = row else {
                continue;
            };
            if self.entries() + incoming <= limit {
                break;
            }
            if ids.as_slice().len() < MIN_GROUP + 2
                || self
                    .ui
                    .get(ids.key())
                    .is_some_and(|ui| ui.chain_open == Some(true))
            {
                continue;
            }
            let entries = ids.as_slice();
            let (Some(first), Some(last)) = (
                self.position_of(&entries[0]),
                self.position_of(&entries[entries.len() - 1]),
            ) else {
                continue;
            };
            if first < anchor || last > through || recent.is_none_or(|start| last >= start) {
                continue;
            }
            let mut start = 1;
            let mut demand = WorkDemand::Visible;
            for (index, id) in entries.iter().enumerate().skip(1) {
                if id == ids.key() || index + 1 == entries.len() {
                    if index >= start + MIN_GROUP {
                        self.summarize(&entries[start..index], id, demand);
                    }
                    if self.summary_before(id).is_some() {
                        demand = WorkDemand::Scroll;
                    }
                    start = index + 1;
                }
            }
        }
    }

    fn summarize(&mut self, group: &[ItemId], next: &ItemId, demand: WorkDemand) {
        let (Some(start), Some(following)) = (self.position_of(&group[0]), self.item(next)) else {
            return;
        };
        let before = following.position;
        if start >= before || !self.items.contains_key(&before) {
            return;
        }
        let first = self.summary_before(&group[0]).map_or(start, |(at, ..)| at);
        if self
            .work
            .range(first..before)
            .any(|(at, _)| !self.summaries.contains_key(at))
        {
            return;
        }
        let mut categories = Vec::with_capacity(group.len());
        let mut expected = group.iter();
        let mut last = first;
        for (&position, item) in self.items.range(start..before) {
            if expected.next() != Some(&item.id)
                || !item.status.is_terminal()
                || item.run_id != following.run_id
                || item.parent_id.is_some()
                || !matches!(item.kind, ItemKind::Tool { .. })
            {
                return;
            }
            if let Some((_, prefix, _)) = self.summary_before(&item.id) {
                categories.extend_from_slice(prefix);
            }
            let Some(kind) = category(item) else { return };
            categories.push(kind);
            last = position;
        }
        if let Some((at, prefix, _)) = self.summary_before(next) {
            categories.extend_from_slice(prefix);
            last = self.work[&at].last;
        }
        if expected.next().is_some() || categories.len() > PAGE as usize * 4 {
            return;
        }
        let span = WorkSpan {
            run_id: following.run_id.clone(),
            first,
            last,
            count: u32::try_from(categories.len()).unwrap_or(u32::MAX),
            worked: true,
        };
        self.work.retain(|at, _| !(first..before).contains(at));
        self.summaries.retain(|at, _| !(first..before).contains(at));
        self.work.make_mut().insert(first, span);
        self.summaries.make_mut().insert(
            first,
            Summary {
                before,
                categories,
                demand,
            },
        );
        for id in group {
            if let Some(item) = self.items.make_mut().remove(&self.positions[id]) {
                self.forget_item(&item);
            }
        }
    }

    pub(crate) fn has_summaries(&self) -> bool {
        !self.summaries.is_empty()
    }

    pub(crate) fn summary_before(
        &self,
        id: &ItemId,
    ) -> Option<(Seq, &[ActivityCategory], WorkDemand)> {
        if self.summaries.is_empty() {
            return None;
        }
        let position = self.position_of(id)?;
        let (&first, summary) = self.summaries.range(..position).next_back()?;
        (summary.before == position).then_some((first, &summary.categories, summary.demand))
    }

    pub(super) fn restore_summary(&mut self, first: Seq, page: &ItemsPage) -> bool {
        if self.summaries.is_empty() {
            return false;
        }
        let summaries = self.summaries.make_mut();
        let Some(summary) = summaries.get_mut(&first) else {
            return false;
        };
        if page.more
            && let Some(item) = page.items.first()
        {
            summary.before = item.position;
            summary.demand = WorkDemand::Scroll;
            summary
                .categories
                .truncate(summary.categories.len().saturating_sub(page.items.len()));
        } else {
            summaries.remove(&first);
        }
        true
    }

    pub(super) fn prune_summaries(&mut self) {
        self.summaries.retain(|first, summary| {
            self.work.contains_key(first) && self.items.contains_key(&summary.before)
        });
    }

    pub(super) fn summary_bytes(&self) -> usize {
        self.summaries.len() * size_of::<(Seq, Summary)>()
            + self
                .summaries
                .values()
                .map(|summary| summary.categories.capacity() * size_of::<ActivityCategory>())
                .sum::<usize>()
    }
}
