use super::list::{Edits, FaceRows, HitRow, Listed, RowData, Section, Spot};
use aqua_ui::collection_runtime::Change;
use artisan_api::ProjectId;
use editor_core::HostId;
use editor_ui::kit::{Density, Row, Space, Surface};
use editor_ui::theme::ArtisanTheme;
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

pub(crate) const RAIL_WIDTH: f32 = 48.0;
pub(crate) const READ_AHEAD: f32 = 600.0;
pub(crate) const LIST: Surface = Surface::Inset;
pub(crate) const HEADING: Row = Row::ListHeading;
pub const TOGGLE: Row = Row::ListItem(Density::Regular);
pub(crate) const THREAD: Row = Row::ListItem(Density::Regular);
pub(crate) const HIT: Row = Row::ListItem(Density::Tall);
const GROUP_GAP: Space = Space::S12;
const ROW_GAP: Space = Space::S2;

#[derive(Clone, Copy, Debug)]
pub enum Entry<'a> {
    Project(&'a Section),
    Thread(&'a Rc<RowData>),
    Heading(&'static str),
    Hit(&'a HitRow),
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Title,
    First(Row),
    Next(Row),
}

#[derive(Clone, Debug)]
pub struct Entries {
    rows: Rc<FaceRows>,
    hits: Rc<[HitRow]>,
    shown_hits: Vec<usize>,
}

impl Entries {
    pub(super) const fn new(
        rows: Rc<FaceRows>,
        hits: Rc<[HitRow]>,
        shown_hits: Vec<usize>,
    ) -> Self {
        Self {
            rows,
            hits,
            shown_hits,
        }
    }

    pub fn len(&self) -> usize {
        match self.shown_hits.len() {
            0 => self.rows.len(),
            hits => self.rows.len() + 1 + hits,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn sections(&self) -> impl Iterator<Item = &Section> {
        self.rows.sections()
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry<'_>> {
        (0..self.len()).map(|index| self.at(index))
    }

    pub fn at(&self, index: usize) -> Entry<'_> {
        match self.rows.get(index) {
            Some(Listed::Project(section)) => Entry::Project(section),
            Some(Listed::Thread(row)) => Entry::Thread(row),
            None => (index - self.rows.len())
                .checked_sub(1)
                .map_or(Entry::Heading("In messages"), |hit| {
                    Entry::Hit(&self.hits[self.shown_hits[hit]])
                }),
        }
    }

    fn step(&self, index: usize) -> Step {
        let (row, first) = match self.rows.spot(index) {
            Some((_, Spot::Project)) => return Step::Title,
            Some((_, Spot::Thread(row))) => (THREAD, row == 0),
            None => match (index - self.rows.len()).checked_sub(1) {
                None => return Step::Title,
                Some(hit) => (HIT, hit == 0),
            },
        };
        if first {
            Step::First(row)
        } else {
            Step::Next(row)
        }
    }

    pub fn lead(&self, index: usize) -> f32 {
        match self.step(index) {
            Step::Title if index > 0 => GROUP_GAP.px(),
            Step::Title | Step::First(_) => 0.0,
            Step::Next(_) => ROW_GAP.px(),
        }
    }

    pub fn height(&self, index: usize, theme: &ArtisanTheme) -> f32 {
        match self.step(index) {
            Step::Title => HEADING,
            Step::First(row) | Step::Next(row) => row,
        }
        .height(theme)
    }

    pub fn key(&self, index: usize) -> u64 {
        self.rows.key(index).unwrap_or_else(|| {
            let mut key = DefaultHasher::new();
            match self.at(index) {
                Entry::Hit(hit) => ("hit", &hit.item).hash(&mut key),
                Entry::Heading(label) => ("heading", label).hash(&mut key),
                Entry::Thread(_) | Entry::Project(_) => {
                    unreachable!("invariant: listed row {index} has a key")
                }
            }
            key.finish()
        })
    }

    pub(super) fn projects(&self, shown: Range<usize>) -> BTreeSet<(HostId, ProjectId)> {
        (shown.start..shown.end.min(self.len()))
            .filter_map(|index| match self.at(index) {
                Entry::Thread(row) => Some((&row.host, &row.project)),
                Entry::Project(section) => Some((&section.host, &section.project)),
                Entry::Hit(_) | Entry::Heading(_) => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|(host, project)| (host.clone(), project.clone()))
            .collect()
    }

    pub fn changes_since(&self, old: &Self, revised: impl Iterator<Item = usize>) -> Vec<Change> {
        let mut edits = Edits::default();
        if !Rc::ptr_eq(&self.rows, &old.rows) {
            self.rows.edits_since(&old.rows, &mut edits);
        }
        let same_hits = self.shown_hits == old.shown_hits
            && self.rows.is_empty() == old.rows.is_empty()
            && (Rc::ptr_eq(&self.hits, &old.hits) || self.hits == old.hits);
        if !same_hits {
            let (gone, new) = (old.len() - old.rows.len(), self.len() - self.rows.len());
            edits.replace(self.rows.len(), gone, new);
        }
        for index in revised {
            edits.revise(index);
        }
        edits.into_changes()
    }

    pub(super) fn find(&self, row: &RowData) -> Option<usize> {
        self.rows.find(row)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDirection {
    Newer,
    Older,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageLoad {
    Pending,
    Ready,
    Failed { scrolled: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OlderThreads {
    Shown,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageState {
    pub load: PageLoad,
    pub at_latest: bool,
    pub has_older: bool,
    pub older: OlderThreads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadPane {
    Inbox,
    Settled,
}

impl ThreadPane {
    pub(crate) const fn scroller(self) -> &'static str {
        match self {
            Self::Inbox => "sidebar-threads",
            Self::Settled => "sidebar-settled-threads",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneDistances {
    pub viewport_height: f32,
    pub above: f32,
    pub below: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct PaneViewport {
    pub(crate) distances: PaneDistances,
    pub(crate) shown: Range<usize>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PaneViewports {
    inbox: Option<PaneViewport>,
    settled: Option<PaneViewport>,
}

impl PaneViewports {
    pub(crate) fn report(&mut self, pane: ThreadPane, viewport: PaneViewport) {
        *match pane {
            ThreadPane::Inbox => &mut self.inbox,
            ThreadPane::Settled => &mut self.settled,
        } = Some(viewport);
    }

    pub(crate) const fn on(&self, pane: ThreadPane) -> Option<&PaneViewport> {
        match pane {
            ThreadPane::Inbox => self.inbox.as_ref(),
            ThreadPane::Settled => self.settled.as_ref(),
        }
    }
}

pub fn page_direction(distances: PaneDistances, state: PageState) -> Option<PageDirection> {
    let settled = match state.load {
        PageLoad::Ready | PageLoad::Failed { scrolled: true } => true,
        PageLoad::Pending | PageLoad::Failed { scrolled: false } => false,
    };
    let older_shown = match state.older {
        OlderThreads::Shown => true,
        OlderThreads::Hidden => false,
    };
    if distances.viewport_height <= 0.0 || !settled {
        None
    } else if !state.at_latest && distances.above < READ_AHEAD {
        Some(PageDirection::Newer)
    } else if state.has_older && distances.below < READ_AHEAD && older_shown {
        Some(PageDirection::Older)
    } else {
        None
    }
}
