mod edits;
mod face;
mod ordered;
mod search;

pub(crate) use edits::Edits;
pub(crate) use face::Spot;
pub use face::{FaceRows, Listed, Section};

use super::{
    faces::Face,
    geometry::Entries,
    grouping::{Group, GroupKey, Member},
};
use artisan_api::{Project, ProjectId, RunStatus, Seq, Thread, ThreadId, Timestamp};
use editor_core::HostId;
use ordered::OrderedRows;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::rc::Rc;

const DAY: i64 = 24 * 60 * 60 * 1000;
const UNTITLED: &str = "New thread";

pub trait HostSnapshot {
    fn host_id(&self) -> &HostId;
    fn threads(&self) -> impl Iterator<Item = &Thread>;
    fn thread(&self, id: &ThreadId) -> Option<&Thread>;
    fn project(&self, id: &ProjectId) -> Option<&Project>;
    fn repository_url(&self, id: &ProjectId) -> Option<&str>;
    fn is_waiting(&self, id: &ThreadId) -> bool;
    fn is_working(&self, id: &ThreadId) -> bool;
    fn run_status(&self, id: &ThreadId) -> Option<RunStatus>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowState {
    Idle,
    Working,
    Waiting,
    Unread,
    Failed,
    Parked,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Title {
    Untitled,
    Named(String),
}

impl Title {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Untitled => UNTITLED,
            Self::Named(title) => title,
        }
    }

    fn of(title: Option<&str>) -> Self {
        title.map_or(Self::Untitled, |title| Self::Named(title.to_owned()))
    }

    fn agrees_with(&self, title: Option<&str>) -> bool {
        match (self, title) {
            (Self::Untitled, None) => true,
            (Self::Named(known), Some(title)) => known == title,
            (Self::Untitled, Some(_)) | (Self::Named(_), None) => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowData {
    pub host: HostId,
    pub group: Rc<Group>,
    pub remote: bool,
    pub engine: artisan_api::EngineId,
    pub activity_at: Timestamp,
    pub prompted_at: Timestamp,
    pub id: ThreadId,
    pub title: Title,
    pub project: ProjectId,
    pub state: RowState,
    pub selected: bool,
    pub settleable: bool,
    pub matched: Vec<Range<usize>>,
}

impl RowData {
    pub fn drawn(&self) -> impl std::hash::Hash + PartialEq {
        (
            (&self.host, &self.id, &self.title),
            &self.group.label,
            self.engine,
            self.state,
            self.selected,
            &self.matched,
        )
    }

    fn shows_like(&self, other: &Self) -> bool {
        self.drawn() == other.drawn()
            && self.settleable == other.settleable
            && self.remote == other.remote
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Working,
    Settled,
    Hidden,
}

#[derive(Clone, Debug)]
struct Slot {
    row: Rc<RowData>,
    place: Place,
    shown: Option<Place>,
}

impl Slot {
    fn new(row: Rc<RowData>, place: Place, found: bool, searching: bool) -> Self {
        let shown = match (found, place) {
            (false, _) => None,
            (true, Place::Hidden) if searching => Some(Place::Working),
            (true, Place::Working | Place::Settled | Place::Hidden) => Some(place),
        };
        Self { row, place, shown }
    }

    fn hides_at(&self) -> Option<Timestamp> {
        (self.place == Place::Working && self.row.state == RowState::Idle)
            .then_some(self.row.activity_at.saturating_add(DAY))
    }
}

#[derive(Clone, Copy)]
struct Reading<'a> {
    thread: &'a Thread,
    title: Option<&'a str>,
    state: RowState,
    place: Place,
    selected: bool,
    settleable: bool,
}

impl<'a> Reading<'a> {
    fn of(host: &impl HostSnapshot, thread: &'a Thread, scene: Scene<'_>) -> Self {
        let state = row_state(host, thread);
        let settled = settled(thread);
        Self {
            thread,
            title: thread
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty()),
            state,
            place: if live(state) {
                Place::Working
            } else if settled {
                Place::Settled
            } else if state != RowState::Idle || scene.now.saturating_sub(thread.activity_at) < DAY
            {
                Place::Working
            } else {
                Place::Hidden
            },
            selected: scene.selected == Some((host.host_id(), &thread.id)),
            settleable: !host.is_working(&thread.id) && (!settled || thread.parked_until.is_some()),
        }
    }

    fn agrees_with(&self, slot: &Slot) -> bool {
        let row = &slot.row;
        self.place == slot.place
            && self.state == row.state
            && self.selected == row.selected
            && self.settleable == row.settleable
            && self.thread.activity_at == row.activity_at
            && self.thread.prompted_or_created_at() == row.prompted_at
            && self.thread.config.engine == row.engine
            && row.title.agrees_with(self.title)
            && self.thread.project_id == row.project
    }
}

#[derive(Clone, Debug)]
struct ListedProject {
    group: Rc<Group>,
    threads: usize,
    member: Member,
}

#[derive(Clone, Debug, Default)]
struct HostRows {
    threads: HashMap<ThreadId, Slot>,
    projects: BTreeMap<ProjectId, ListedProject>,
    hidden: usize,
}

#[derive(Clone, Debug)]
struct GroupRows {
    working: OrderedRows,
    settled: OrderedRows,
    hidden: OrderedRows,
}

impl GroupRows {
    fn of(&mut self, place: Place) -> &mut OrderedRows {
        match place {
            Place::Working => &mut self.working,
            Place::Settled => &mut self.settled,
            Place::Hidden => &mut self.hidden,
        }
    }

    fn recent(&self) -> Option<Timestamp> {
        [&self.working, &self.settled, &self.hidden]
            .into_iter()
            .filter_map(|rows| rows.first().map(|row| row.prompted_at))
            .max()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Reordered {
    working: bool,
    settled: bool,
}

impl Reordered {
    const fn note(&mut self, place: Place) {
        match place {
            Place::Working => self.working = true,
            Place::Settled => self.settled = true,
            Place::Hidden => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Read {
    Listed,
    Unlisted,
}

#[derive(Debug, Default)]
struct Changes {
    groups: BTreeMap<GroupKey, Reordered>,
    projects: bool,
    drawn: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Scene<'a> {
    pub selected: Option<(&'a HostId, &'a ThreadId)>,
    pub query: &'a str,
    pub now: Timestamp,
}

#[derive(Debug, Default)]
pub struct Lists {
    pub inbox: Rc<FaceRows>,
    pub settled: Rc<FaceRows>,
    pub hits: Rc<[HitRow]>,
    hosts: BTreeMap<HostId, HostRows>,
    groups: HashMap<GroupKey, GroupRows>,
    merged: Vec<(HostId, ProjectId)>,
    hides: BTreeSet<(Timestamp, HostId, ThreadId)>,
    selected: Option<(HostId, ThreadId)>,
    query: String,
    revision: u64,
}

impl Lists {
    pub fn of<H: HostSnapshot>(hosts: &[&H], scene: Scene<'_>) -> Self {
        let mut lists = Self::default();
        lists.reconcile(hosts, scene);
        lists
    }

    pub fn reconcile<H: HostSnapshot>(&mut self, hosts: &[&H], scene: Scene<'_>) -> bool {
        let mut changes = Changes::default();
        let searched = self.query != scene.query.trim();
        if searched {
            scene.query.trim().clone_into(&mut self.query);
        }
        self.select(scene);
        for host in hosts {
            changes.projects |= self.follow_projects(*host);
            let mut listed = 0;
            for thread in host.threads() {
                match self.read(*host, &thread.id, Some(thread), scene, &mut changes) {
                    Read::Listed => listed += 1,
                    Read::Unlisted => {}
                }
            }
            if self.listed_on(host.host_id()) > listed {
                self.drop_missing(*host, &mut changes);
            }
        }
        self.drop_hosts(hosts, &mut changes);
        self.regroup(&mut changes);
        if searched {
            self.search_again(&mut changes);
        }
        self.publish(changes)
    }

    pub fn update<H: HostSnapshot>(
        &mut self,
        hosts: &[&H],
        threads: &BTreeSet<(HostId, ThreadId)>,
        scene: Scene<'_>,
    ) -> bool {
        if self.query != scene.query.trim() {
            return self.reconcile(hosts, scene);
        }
        let mut changes = Changes::default();
        for (host, thread) in threads {
            self.read_in(hosts, host, thread, scene, &mut changes);
        }
        for (host, thread) in self.due(scene.now) {
            self.read_in(hosts, &host, &thread, scene, &mut changes);
        }
        for (host, thread) in self.select(scene) {
            self.read_in(hosts, &host, &thread, scene, &mut changes);
        }
        self.regroup(&mut changes);
        self.publish(changes)
    }

    pub fn follow_repositories<H: HostSnapshot>(&mut self, hosts: &[&H]) -> bool {
        let mut changes = Changes::default();
        for host in hosts {
            changes.projects |= self.follow_projects(*host);
        }
        self.regroup(&mut changes);
        self.publish(changes)
    }

    pub fn show_hits(&mut self, hits: Option<&Rc<[HitRow]>>) -> bool {
        match hits {
            Some(hits) if Rc::ptr_eq(hits, &self.hits) || *hits == self.hits => false,
            None if self.hits.is_empty() => false,
            Some(hits) => {
                self.hits = Rc::clone(hits);
                self.revision += 1;
                true
            }
            None => {
                self.hits = Rc::default();
                self.revision += 1;
                true
            }
        }
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn next_tick(&self) -> Option<Timestamp> {
        self.hides.first().map(|(at, ..)| *at)
    }

    pub fn is_empty(&self) -> bool {
        self.inbox.is_empty() && self.settled.is_empty() && self.hits.is_empty()
    }

    pub fn row(&self, host: &HostId, thread: &ThreadId) -> Option<&Rc<RowData>> {
        self.hosts
            .get(host)?
            .threads
            .get(thread)
            .filter(|slot| slot.shown.is_some())
            .map(|slot| &slot.row)
    }

    pub fn entries(&self, host: &impl HostSnapshot, face: Face) -> Entries {
        let on_face = |hit: &HitRow| match host.thread(&hit.thread) {
            Some(thread) => {
                !thread.archived
                    && (settled(thread) && !live(row_state(host, thread)))
                        == (face == Face::Settled)
            }
            None => face == Face::Working,
        };
        let rows = match face {
            Face::Working => &self.inbox,
            Face::Settled => &self.settled,
        };
        Entries::new(
            Rc::clone(rows),
            Rc::clone(&self.hits),
            self.hits
                .iter()
                .enumerate()
                .filter_map(|(index, hit)| on_face(hit).then_some(index))
                .collect(),
        )
    }

    pub(crate) fn merged_projects(&self) -> &[(HostId, ProjectId)] {
        &self.merged
    }

    pub(crate) fn members<'a>(
        &'a self,
        group: &'a GroupKey,
    ) -> impl Iterator<Item = (&'a HostId, &'a ProjectId)> {
        self.hosts.iter().flat_map(move |(host, rows)| {
            rows.projects
                .iter()
                .filter(move |(_, listed)| listed.group.key == *group)
                .map(move |(project, _)| (host, project))
        })
    }

    pub(crate) fn rows_named<'a>(
        &'a self,
        thread: &'a ThreadId,
    ) -> impl Iterator<Item = &'a Rc<RowData>> {
        self.hosts.keys().filter_map(|host| self.row(host, thread))
    }

    pub(crate) fn hides_threads_of(&self, host: &HostId) -> bool {
        self.hosts.get(host).is_some_and(|rows| rows.hidden > 0)
    }

    fn select(&mut self, scene: Scene<'_>) -> Vec<(HostId, ThreadId)> {
        let selected = self.selected.as_ref().map(|(host, thread)| (host, thread));
        if selected == scene.selected {
            return Vec::new();
        }
        let selected = scene
            .selected
            .map(|(host, thread)| (host.clone(), thread.clone()));
        let previous = std::mem::replace(&mut self.selected, selected.clone());
        previous.into_iter().chain(selected).collect()
    }

    fn due(&self, now: Timestamp) -> Vec<(HostId, ThreadId)> {
        self.hides
            .iter()
            .take_while(|(at, ..)| *at <= now)
            .map(|(_, host, thread)| (host.clone(), thread.clone()))
            .collect()
    }

    fn listed_on(&self, host: &HostId) -> usize {
        self.hosts.get(host).map_or(0, |rows| rows.threads.len())
    }

    fn drop_missing(&mut self, host: &impl HostSnapshot, changes: &mut Changes) {
        let missing: Vec<_> = self
            .hosts
            .get(host.host_id())
            .into_iter()
            .flat_map(|rows| rows.threads.keys())
            .filter(|thread| host.thread(thread).is_none())
            .cloned()
            .collect();
        for thread in &missing {
            self.write(host.host_id(), thread, None, changes);
        }
    }

    fn drop_hosts<H: HostSnapshot>(&mut self, hosts: &[&H], changes: &mut Changes) {
        let gone: Vec<_> = self
            .hosts
            .iter()
            .filter(|(id, _)| !hosts.iter().any(|host| host.host_id() == *id))
            .flat_map(|(id, rows)| {
                rows.threads
                    .keys()
                    .map(move |thread| (id.clone(), thread.clone()))
            })
            .collect();
        for (host, thread) in &gone {
            self.write(host, thread, None, changes);
        }
    }

    fn follow_projects(&mut self, host: &impl HostSnapshot) -> bool {
        let Some(rows) = self.hosts.get_mut(host.host_id()) else {
            return false;
        };
        let mut changed = false;
        for (id, listed) in &mut rows.projects {
            let Some(project) = host.project(id) else {
                continue;
            };
            let repository = host.repository_url(id);
            if listed.member.name != project.name
                || listed.member.path != project.path
                || listed.member.repository.as_deref() != repository
            {
                listed.member = member(host.host_id(), project, repository);
                changed = true;
            }
        }
        changed
    }

    fn read_in<H: HostSnapshot>(
        &mut self,
        hosts: &[&H],
        host: &HostId,
        thread: &ThreadId,
        scene: Scene<'_>,
        changes: &mut Changes,
    ) {
        match hosts.iter().find(|known| known.host_id() == host) {
            Some(host) => {
                self.read(*host, thread, host.thread(thread), scene, changes);
            }
            None => self.write(host, thread, None, changes),
        }
    }

    fn read<H: HostSnapshot>(
        &mut self,
        host: &H,
        id: &ThreadId,
        thread: Option<&Thread>,
        scene: Scene<'_>,
        changes: &mut Changes,
    ) -> Read {
        let found = thread
            .filter(|thread| listed(thread))
            .and_then(|thread| Some((thread, host.project(&thread.project_id)?)));
        let Some((thread, project)) = found else {
            self.write(host.host_id(), id, None, changes);
            return Read::Unlisted;
        };
        let reading = Reading::of(host, thread, scene);
        let known = self
            .hosts
            .get(host.host_id())
            .and_then(|rows| rows.threads.get(id));
        if known.is_some_and(|slot| reading.agrees_with(slot)) {
            return Read::Listed;
        }
        let (group, remote) = self.group_of(host, project, changes);
        let slot = self.slot(
            RowData {
                host: host.host_id().clone(),
                group,
                remote,
                engine: thread.config.engine,
                activity_at: thread.activity_at,
                prompted_at: thread.prompted_or_created_at(),
                id: id.clone(),
                title: Title::of(reading.title),
                project: project.id.clone(),
                state: reading.state,
                selected: reading.selected,
                settleable: reading.settleable,
                matched: Vec::new(),
            },
            reading.place,
        );
        self.write(host.host_id(), id, Some(slot), changes);
        Read::Listed
    }

    fn slot(&self, row: RowData, place: Place) -> Slot {
        let words = search::words(&self.query);
        if words.is_empty() {
            return Slot::new(Rc::new(row), place, true, false);
        }
        let matched = search::matches(&words, &[row.title.as_str()], &[&row.group.label])
            .pop()
            .expect("invariant: one title is searched");
        let found = matched.is_some();
        let row = RowData {
            matched: matched.unwrap_or_default(),
            ..row
        };
        Slot::new(Rc::new(row), place, found, true)
    }

    fn group_of(
        &mut self,
        host: &impl HostSnapshot,
        project: &Project,
        changes: &mut Changes,
    ) -> (Rc<Group>, bool) {
        let projects = &mut self
            .hosts
            .entry(host.host_id().clone())
            .or_default()
            .projects;
        let listed = projects.entry(project.id.clone()).or_insert_with(|| {
            changes.projects = true;
            let member = member(host.host_id(), project, host.repository_url(&project.id));
            ListedProject {
                group: Rc::new(Group::alone(&member)),
                threads: 0,
                member,
            }
        });
        (Rc::clone(&listed.group), listed.member.repository.is_some())
    }

    fn write(
        &mut self,
        host: &HostId,
        thread: &ThreadId,
        new: Option<Slot>,
        changes: &mut Changes,
    ) {
        let Some(rows) = self.hosts.get_mut(host) else {
            return;
        };
        let old = match &new {
            Some(slot) => rows.threads.insert(thread.clone(), slot.clone()),
            None => rows.threads.remove(thread),
        };
        let hidden = |slot: &Option<Slot>| {
            usize::from(
                slot.as_ref()
                    .is_some_and(|slot| slot.shown == Some(Place::Hidden)),
            )
        };
        rows.hidden = rows.hidden + hidden(&new) - hidden(&old);
        let project = |slot: &Option<Slot>| slot.as_ref().map(|slot| slot.row.project.clone());
        if old.as_ref().map(|slot| &slot.row.project) != new.as_ref().map(|slot| &slot.row.project)
        {
            if let Some(listed) = project(&new).and_then(|id| rows.projects.get_mut(&id)) {
                listed.threads += 1;
            }
            if let Some(listed) = project(&old).and_then(|id| rows.projects.get_mut(&id)) {
                listed.threads -= 1;
                changes.projects |= listed.threads == 0;
            }
        }
        let hides = |slot: &Option<Slot>| slot.as_ref().and_then(Slot::hides_at);
        if hides(&old) != hides(&new) {
            if let Some(at) = hides(&old) {
                self.hides.remove(&(at, host.clone(), thread.clone()));
            }
            if let Some(at) = hides(&new) {
                self.hides.insert((at, host.clone(), thread.clone()));
            }
        }
        self.arrange(old, new, changes);
    }

    fn arrange(&mut self, old: Option<Slot>, new: Option<Slot>, changes: &mut Changes) {
        let shown = |slot: Option<Slot>| slot.and_then(|slot| Some((slot.shown?, slot.row)));
        match (shown(old), shown(new)) {
            (None, None) => {}
            (Some((was, old)), Some((is, new))) if was == is && old.group.key == new.group.key => {
                changes.drawn |= !old.shows_like(&new);
                let touched = changes.groups.entry(new.group.key.clone()).or_default();
                let rows = self.rows_of(&new.group.key).of(is);
                if rows.replace(&old, new) {
                    touched.note(is);
                }
            }
            (old, new) => {
                changes.drawn = true;
                if let Some((was, old)) = old {
                    changes
                        .groups
                        .entry(old.group.key.clone())
                        .or_default()
                        .note(was);
                    self.rows_of(&old.group.key).of(was).remove(&old);
                }
                if let Some((is, new)) = new {
                    changes
                        .groups
                        .entry(new.group.key.clone())
                        .or_default()
                        .note(is);
                    self.rows_of(&Rc::clone(&new).group.key).of(is).insert(new);
                }
            }
        }
    }

    fn rows_of(&mut self, key: &GroupKey) -> &mut GroupRows {
        if !self.groups.contains_key(key) {
            self.groups.insert(
                key.clone(),
                GroupRows {
                    working: OrderedRows::default(),
                    settled: OrderedRows::default(),
                    hidden: OrderedRows::default(),
                },
            );
        }
        self.groups
            .get_mut(key)
            .expect("invariant: the group was just added")
    }

    fn regroup(&mut self, changes: &mut Changes) {
        if !std::mem::take(&mut changes.projects) {
            return;
        }
        for rows in self.hosts.values_mut() {
            rows.projects.retain(|_, listed| listed.threads > 0);
        }
        self.hosts.retain(|_, rows| !rows.threads.is_empty());
        let members = self
            .hosts
            .values()
            .flat_map(|rows| rows.projects.values().map(|listed| listed.member.clone()))
            .collect();
        let groups = super::grouping::groups(members);
        let mut sizes: HashMap<&GroupKey, usize> = HashMap::new();
        for group in groups.values() {
            *sizes.entry(&group.key).or_default() += 1;
        }
        self.merged = groups
            .iter()
            .filter(|(_, group)| sizes[&group.key] > 1)
            .map(|(member, _)| member.clone())
            .collect();
        for ((host, project), group) in groups {
            self.regroup_project(&host, &project, group, changes);
        }
    }

    fn regroup_project(
        &mut self,
        host: &HostId,
        project: &ProjectId,
        group: Group,
        changes: &mut Changes,
    ) {
        let rows = self
            .hosts
            .get_mut(host)
            .expect("invariant: a grouped project belongs to a listed computer");
        let listed = rows
            .projects
            .get_mut(project)
            .expect("invariant: a grouped project is listed");
        if *listed.group != group {
            listed.group = Rc::new(group);
        }
        let group = Rc::clone(&listed.group);
        let remote = listed.member.repository.is_some();
        let stale: Vec<_> = rows
            .threads
            .values()
            .filter(|slot| {
                slot.row.project == *project
                    && (slot.row.remote != remote || !Rc::ptr_eq(&slot.row.group, &group))
            })
            .cloned()
            .collect();
        for slot in stale {
            let regrouped = self.slot(
                RowData {
                    group: Rc::clone(&group),
                    remote,
                    ..RowData::clone(&slot.row)
                },
                slot.place,
            );
            self.write(host, &slot.row.id, Some(regrouped), changes);
        }
    }

    fn search_again(&mut self, changes: &mut Changes) {
        let slots: Vec<Slot> = self
            .hosts
            .values()
            .flat_map(|rows| rows.threads.values().cloned())
            .collect();
        let words = search::words(&self.query);
        let searching = !words.is_empty();
        let titles: Vec<&str> = slots.iter().map(|slot| slot.row.title.as_str()).collect();
        let labels: Vec<&str> = slots
            .iter()
            .map(|slot| slot.row.group.label.as_str())
            .collect();
        let found = search::matches(&words, &titles, &labels);
        for (slot, matched) in slots.iter().zip(found) {
            let shown = matched.is_some();
            let matched = matched.unwrap_or_default();
            let row = if slot.row.matched == matched {
                Rc::clone(&slot.row)
            } else {
                Rc::new(RowData {
                    matched,
                    ..RowData::clone(&slot.row)
                })
            };
            let new = Slot::new(row, slot.place, shown, searching);
            if new.shown != slot.shown || !Rc::ptr_eq(&new.row, &slot.row) {
                self.write(&slot.row.host, &slot.row.id, Some(new), changes);
            }
        }
    }

    fn publish(&mut self, changes: Changes) -> bool {
        let mut working = false;
        let mut settled = false;
        for (key, reordered) in changes.groups {
            let rows = self.rows_of(&key);
            let recent = rows.recent();
            let section = |rows: &OrderedRows| recent.and_then(|recent| Section::of(recent, rows));
            let (on_working, on_settled) = (section(&rows.working), section(&rows.settled));
            if recent.is_none() {
                self.groups.remove(&key);
            }
            working |= Rc::make_mut(&mut self.inbox).put(&key, on_working, reordered.working);
            settled |= Rc::make_mut(&mut self.settled).put(&key, on_settled, reordered.settled);
        }
        if working {
            Rc::make_mut(&mut self.inbox).reshape();
        }
        if settled {
            Rc::make_mut(&mut self.settled).reshape();
        }
        let visible = changes.drawn || working || settled;
        self.revision += u64::from(visible);
        visible
    }
}

impl PartialEq for Lists {
    fn eq(&self, other: &Self) -> bool {
        self.inbox == other.inbox && self.settled == other.settled && self.hits == other.hits
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HitRow {
    pub thread: ThreadId,
    pub item: artisan_api::ItemId,
    pub position: Seq,
    pub title: String,
    pub snippet: String,
    pub matched: Range<usize>,
    pub needle: String,
    pub depth: (u32, u32),
}

impl HitRow {
    #[must_use]
    pub fn of(hit: &artisan_api::TextHit) -> Option<Self> {
        let matched = hit.matched.0 as usize..hit.matched.1 as usize;
        let needle = hit.snippet.get(matched.clone())?.to_owned();
        Some(Self {
            thread: hit.thread_id.clone(),
            item: hit.item_id.clone(),
            position: hit.position,
            title: hit
                .thread_title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| UNTITLED.to_owned()),
            snippet: hit.snippet.clone(),
            matched,
            needle,
            depth: (hit.offset.0, hit.length),
        })
    }
}

fn listed(thread: &Thread) -> bool {
    !thread.archived && thread.parent_thread_id.is_none() && !thread.is_daemon()
}

const fn settled(thread: &Thread) -> bool {
    thread.settled_seq > 0 && thread.settled_seq >= thread.activity_seq
}

const fn live(state: RowState) -> bool {
    matches!(
        state,
        RowState::Working | RowState::Waiting | RowState::Parked
    )
}

fn member(host: &HostId, project: &Project, repository: Option<&str>) -> Member {
    Member {
        host: host.clone(),
        project: project.id.clone(),
        name: project.name.clone(),
        path: project.path.clone(),
        repository: repository.map(str::to_owned),
    }
}

pub fn row_state(host: &impl HostSnapshot, thread: &Thread) -> RowState {
    if host.is_waiting(&thread.id) {
        RowState::Waiting
    } else if host.is_working(&thread.id) {
        RowState::Working
    } else if thread.parked_until.is_some() {
        RowState::Parked
    } else if thread.is_unread() {
        match host.run_status(&thread.id) {
            Some(RunStatus::Failed | RunStatus::Interrupted | RunStatus::Refused) => {
                RowState::Failed
            }
            _ => RowState::Unread,
        }
    } else {
        RowState::Idle
    }
}

pub fn qualified_label(web_url: &str) -> String {
    let path = web_url
        .split_once("://")
        .map_or(web_url, |(_, rest)| rest)
        .trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match segments.as_slice() {
        [] => web_url.to_owned(),
        [host] => (*host).to_owned(),
        [_, name] => (*name).to_owned(),
        [.., owner, name] => format!("{owner}/{name}"),
    }
}

impl HostSnapshot for editor_core::HostData {
    fn host_id(&self) -> &HostId {
        &self.id
    }

    fn threads(&self) -> impl Iterator<Item = &Thread> {
        self.threads.values()
    }

    fn thread(&self, id: &ThreadId) -> Option<&Thread> {
        self.threads.get(id)
    }

    fn project(&self, id: &ProjectId) -> Option<&Project> {
        self.projects.get(id)
    }

    fn repository_url(&self, id: &ProjectId) -> Option<&str> {
        self.repository(id)
            .and_then(|repository| repository.web_url.as_deref())
    }

    fn is_waiting(&self, id: &ThreadId) -> bool {
        self.status == editor_core::ConnectionStatus::Live && self.is_waiting(id)
    }

    fn is_working(&self, id: &ThreadId) -> bool {
        self.status == editor_core::ConnectionStatus::Live && self.is_working(id)
    }

    fn run_status(&self, id: &ThreadId) -> Option<RunStatus> {
        self.runs.get(id).map(artisan_api::Run::status)
    }
}
