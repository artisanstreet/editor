use super::{RowData, edits::Edits, ordered::OrderedRows};
use crate::sidebar::grouping::{Group, GroupKey};
use artisan_api::{ProjectId, Seq, Timestamp};
use editor_core::HostId;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub group: Rc<Group>,
    pub host: HostId,
    pub project: ProjectId,
    recent: (Timestamp, Seq),
    rows: OrderedRows,
}

impl Section {
    pub(super) fn of(recent: (Timestamp, Seq), rows: &OrderedRows) -> Option<Self> {
        let first = rows.first()?;
        let marked = if first.group.remote {
            rows.iter().find(|row| row.remote).unwrap_or(first)
        } else {
            first
        };
        Some(Self {
            group: Rc::clone(&marked.group),
            host: marked.host.clone(),
            project: marked.project.clone(),
            recent,
            rows: rows.clone(),
        })
    }

    fn first(&self) -> &RowData {
        self.rows
            .first()
            .expect("invariant: a section lists at least one thread")
    }

    fn len(&self) -> usize {
        1 + self.rows.len()
    }

    fn marked_like(&self, other: &Self) -> bool {
        self.group == other.group && self.host == other.host && self.project == other.project
    }

    fn before(&self, other: &Self) -> bool {
        let (a, b) = (self.first(), other.first());
        other
            .recent
            .cmp(&self.recent)
            .then_with(|| b.activity.cmp(&a.activity))
            .then_with(|| b.id.cmp(&a.id))
            .then_with(|| a.host.cmp(&b.host))
            == Ordering::Less
    }
}

#[derive(Clone, Debug, Default)]
pub struct FaceRows {
    sections: Vec<Rc<Section>>,
    starts: Vec<usize>,
    len: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Spot {
    Project,
    Thread(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Listed<'a> {
    Project(&'a Section),
    Thread(&'a Rc<RowData>),
}

impl FaceRows {
    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &Rc<RowData>> {
        self.sections.iter().flat_map(|section| section.rows.iter())
    }

    pub fn sections(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().map(Rc::as_ref)
    }

    pub fn get(&self, index: usize) -> Option<Listed<'_>> {
        let (section, spot) = self.spot(index)?;
        match spot {
            Spot::Project => Some(Listed::Project(section)),
            Spot::Thread(row) => section.rows.get(row).map(Listed::Thread),
        }
    }

    pub(crate) fn key(&self, index: usize) -> Option<u64> {
        let (section, spot) = self.spot(index)?;
        match spot {
            Spot::Project => {
                let mut key = DefaultHasher::new();
                ("project", &section.group.key).hash(&mut key);
                Some(key.finish())
            }
            Spot::Thread(row) => section.rows.key(row),
        }
    }

    pub(crate) fn spot(&self, index: usize) -> Option<(&Section, Spot)> {
        if index >= self.len {
            return None;
        }
        let section = self
            .starts
            .partition_point(|start| *start <= index)
            .checked_sub(1)?;
        let spot = (index - self.starts[section])
            .checked_sub(1)
            .map_or(Spot::Project, Spot::Thread);
        Some((&self.sections[section], spot))
    }

    pub(crate) fn find(&self, row: &RowData) -> Option<usize> {
        let section = self
            .sections
            .iter()
            .position(|section| section.group.key == row.group.key)?;
        Some(self.starts[section] + 1 + self.sections[section].rows.find(row)?)
    }

    pub(crate) fn edits_since(&self, old: &Self, edits: &mut Edits) {
        let places: HashMap<_, _> = old
            .sections
            .iter()
            .enumerate()
            .map(|(place, section)| (&section.group.key, place))
            .collect();
        let came_from: Vec<_> = self
            .sections
            .iter()
            .map(|section| places.get(&section.group.key).copied())
            .collect();
        let stays = longest_rising(&came_from);
        let mut gone = old.sections.iter();
        let mut left = 0;
        for ((section, start), place) in self.sections.iter().zip(&self.starts).zip(stays) {
            let Some(place) = place else {
                edits.replace(*start, 0, section.len());
                continue;
            };
            let removed: usize = gone
                .by_ref()
                .take(place - left)
                .map(|section| section.len())
                .sum();
            edits.replace(*start, removed, 0);
            left = place + 1;
            let before = gone
                .next()
                .expect("invariant: a section that stays was listed before");
            let first = *start == 0;
            if !section.marked_like(before) || first != (place == 0) {
                edits.revise(*start);
            }
            if !Rc::ptr_eq(section, before) {
                section.rows.edits_since(&before.rows, start + 1, edits);
            }
        }
        edits.replace(self.len, gone.map(|section| section.len()).sum(), 0);
    }

    pub(super) fn put(
        &mut self,
        key: &GroupKey,
        section: Option<Section>,
        reordered: bool,
    ) -> bool {
        let old = self
            .sections
            .iter()
            .position(|section| section.group.key == *key);
        if let Some(old) = old {
            self.sections.remove(old);
        }
        let new = section.map(|section| {
            let at = self
                .sections
                .partition_point(|known| known.before(&section));
            self.sections.insert(at, Rc::new(section));
            at
        });
        old != new || (reordered && new.is_some())
    }

    pub(super) fn reshape(&mut self) {
        self.starts.clear();
        self.len = 0;
        for section in &self.sections {
            self.starts.push(self.len);
            self.len += 1 + section.rows.len();
        }
    }
}

impl PartialEq for FaceRows {
    fn eq(&self, other: &Self) -> bool {
        self.sections == other.sections
    }
}

fn longest_rising(places: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut ends: Vec<usize> = Vec::new();
    let mut previous = vec![None; places.len()];
    for (index, place) in places.iter().enumerate() {
        let Some(place) = place else { continue };
        let length = ends.partition_point(|end| places[*end] < Some(*place));
        previous[index] = length.checked_sub(1).map(|shorter| ends[shorter]);
        if length == ends.len() {
            ends.push(index);
        } else {
            ends[length] = index;
        }
    }
    let mut rising = vec![None; places.len()];
    let mut next = ends.last().copied();
    while let Some(index) = next {
        rising[index] = places[index];
        next = previous[index];
    }
    rising
}
