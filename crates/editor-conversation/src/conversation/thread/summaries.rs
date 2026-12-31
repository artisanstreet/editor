use super::{Fetch, PAGE, ROWS_PAGE, State, ThreadView};
use crate::conversation::activity::Step;
use crate::conversation::fold::Row;
use artisan_api::{Item, ItemId, ItemKind, Seq, WorkSpan};

const MIN_GROUP: usize = 8;

#[derive(Clone, Debug)]
pub(super) struct Summary {
    before: Seq,
    steps: Vec<Step>,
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
            if ids.as_slice().len() < MIN_GROUP + 2 {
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
            for (index, id) in entries.iter().enumerate().skip(1) {
                if id == ids.key() || index + 1 == entries.len() {
                    if index >= start + MIN_GROUP {
                        self.summarize(&entries[start..index], id);
                    }
                    start = index + 1;
                }
            }
        }
    }

    fn summarize(&mut self, group: &[ItemId], next: &ItemId) {
        let (Some(start), Some(following)) = (self.position_of(&group[0]), self.item(next)) else {
            return;
        };
        let before = following.position;
        if start >= before || !self.items.contains_key(&before) {
            return;
        }
        let first = self.summary_before(&group[0]).map_or(start, |(at, _)| at);
        if self
            .work
            .range(first..before)
            .any(|(at, _)| !self.summaries.contains_key(at))
        {
            return;
        }
        let mut steps = Vec::with_capacity(group.len());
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
            if let Some((_, prefix)) = self.summary_before(&item.id) {
                steps.extend_from_slice(prefix);
            }
            let Some(step) = self.step(item) else { return };
            steps.push(step);
            last = position;
        }
        if let Some((at, prefix)) = self.summary_before(next) {
            steps.extend_from_slice(prefix);
            last = self.work[&at].last;
        }
        if expected.next().is_some() || steps.len() > PAGE as usize * 4 {
            return;
        }
        let span = WorkSpan {
            run_id: following.run_id.clone(),
            first,
            last,
            count: u32::try_from(steps.len()).unwrap_or(u32::MAX),
            worked: true,
        };
        self.work.retain(|at, _| !(first..before).contains(at));
        self.summaries.retain(|at, _| !(first..before).contains(at));
        self.work.make_mut().insert(first, span);
        self.summaries
            .make_mut()
            .insert(first, Summary { before, steps });
        for id in group {
            if let Some(item) = self.items.make_mut().remove(&self.positions[id]) {
                self.forget_item(&item);
            }
        }
    }

    pub(crate) fn step(&self, item: &Item) -> Option<Step> {
        Step::of(item, |agent| self.item(agent)?.agent_label())
    }

    pub(crate) fn summary_before(&self, id: &ItemId) -> Option<(Seq, &[Step])> {
        if self.summaries.is_empty() {
            return None;
        }
        let position = self.position_of(id)?;
        let (&first, summary) = self.summaries.range(..position).next_back()?;
        (summary.before == position).then_some((first, &summary.steps))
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
                .map(|summary| summary.steps.capacity() * size_of::<Step>())
                .sum::<usize>()
    }
}
