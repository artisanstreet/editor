use super::{RowData, ordered::OrderedRows};
use crate::sidebar::grouping::{Group, GroupKey};
use artisan_api::{ProjectId, Seq, Timestamp};
use editor_core::HostId;
use std::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering as Memory};

static NEXT_SHAPE: AtomicU64 = AtomicU64::new(1);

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
    shape: u64,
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

    pub const fn shape(&self) -> u64 {
        self.shape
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
        self.shape = NEXT_SHAPE.fetch_add(1, Memory::Relaxed);
    }
}

impl PartialEq for FaceRows {
    fn eq(&self, other: &Self) -> bool {
        self.sections == other.sections
    }
}
