use crate::activity::ActivityCategory;
use crate::{Item, ItemId, Run, RunId, Seq, WorkSpan};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowsView {
    Chains,
    Items,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowsPage {
    pub rows: Vec<PageRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Run>,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageRow {
    Item(Box<Item>),
    Work(WorkSpan),
    Chain(WorkChain),
}

impl PageRow {
    #[must_use]
    pub const fn first(&self) -> Seq {
        match self {
            Self::Item(item) => item.position,
            Self::Work(span) => span.first,
            Self::Chain(chain) => chain.first,
        }
    }

    #[must_use]
    pub const fn last(&self) -> Seq {
        match self {
            Self::Item(item) => item.position,
            Self::Work(span) => span.last,
            Self::Chain(chain) => chain.last,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkChain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub first: Seq,
    pub last: Seq,
    pub first_item: ItemId,
    pub last_item: ItemId,
    pub members: u32,
    pub activities: Vec<(ActivityCategory, u32)>,
}

impl WorkChain {
    #[must_use]
    pub fn of(
        run_id: Option<RunId>,
        position: Seq,
        item: ItemId,
        category: ActivityCategory,
    ) -> Self {
        Self {
            run_id,
            first: position,
            last: position,
            first_item: item.clone(),
            last_item: item,
            members: 1,
            activities: vec![(category, 1)],
        }
    }

    pub fn include(&mut self, position: Seq, item: ItemId, category: ActivityCategory) {
        let known = self
            .activities
            .iter()
            .position(|(known, _)| *known == category);
        if position > self.last {
            self.last = position;
            self.last_item = item;
            match known {
                Some(at) => self.activities[at].1 += 1,
                None => self.activities.push((category, 1)),
            }
        } else if position < self.first {
            self.first = position;
            self.first_item = item;
            match known {
                Some(at) => {
                    self.activities[at].1 += 1;
                    self.activities[..=at].rotate_right(1);
                }
                None => self.activities.insert(0, (category, 1)),
            }
        } else {
            unreachable!(
                "invariant: a chain grows at its ends, but {item} at {position} lies within {} to {}",
                self.first, self.last
            );
        }
        self.members += 1;
    }

    #[must_use]
    pub fn joined(mut self, later: Self) -> Self {
        self.last = later.last;
        self.last_item = later.last_item;
        self.members += later.members;
        for (category, count) in later.activities {
            match self
                .activities
                .iter_mut()
                .find(|(known, _)| *known == category)
            {
                Some((_, members)) => *members += count,
                None => self.activities.push((category, count)),
            }
        }
        self
    }
}
