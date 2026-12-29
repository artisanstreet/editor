#[path = "list/allocator.rs"]
mod allocator;

use allocator::bytes_allocated;
use aqua_ui::collection_runtime::Change;
use artisan_api::{EngineConfig, EngineId, Project, ProjectId, RunStatus, Thread, ThreadId};
use editor_core::HostId;
use editor_sidebar::faces::Face;
use editor_sidebar::geometry::{Entries, Entry};
use editor_sidebar::grouping::{Member, groups};
use editor_sidebar::list::{HostSnapshot, Lists, RowData, RowState, Scene, row_state};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

const NOW: i64 = 1_000_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

struct Computer {
    id: HostId,
    remotes: BTreeMap<ProjectId, String>,
    threads: BTreeMap<ThreadId, Thread>,
    waiting: BTreeSet<ThreadId>,
    working: BTreeSet<ThreadId>,
    projects: BTreeMap<ProjectId, Project>,
}

impl HostSnapshot for Computer {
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
        self.remotes.get(id).map(String::as_str)
    }
    fn is_waiting(&self, id: &ThreadId) -> bool {
        self.waiting.contains(id)
    }
    fn is_working(&self, id: &ThreadId) -> bool {
        self.working.contains(id)
    }
    fn run_status(&self, _: &ThreadId) -> Option<RunStatus> {
        None
    }
}

fn project(computer: &str, index: usize) -> Project {
    let name = format!("project-{index}");
    Project {
        id: ProjectId(format!("{computer}-{name}")),
        path: format!("/{computer}/{name}"),
        name,
        seq: 0,
        created_at: 0,
        removed: false,
    }
}

fn thread(id: String, project: &ProjectId, seq: u64) -> Thread {
    Thread {
        title: Some(format!("Refactor component {seq}")),
        id: ThreadId(id),
        project_id: project.clone(),
        config: EngineConfig::new(EngineId::Claude),
        activity_seq: seq,
        activity_at: NOW - HOUR,
        prompted_at: Some(NOW - DAY + i64::try_from(seq).expect("a small sequence fits in i64")),
        read_seq: seq,
        marked_unread: false,
        settled_seq: 0,
        seq,
        created_at: 0,
        updated_at: 0,
        archived: false,
        parent_thread_id: None,
        spawned_by: None,
        parked_until: None,
        background_work: false,
    }
}

fn computer(name: &str, projects: usize, threads: usize) -> Computer {
    let projects: BTreeMap<_, _> = (0..projects)
        .map(|index| project(name, index))
        .map(|project| (project.id.clone(), project))
        .collect();
    let ids: Vec<_> = projects.keys().cloned().collect();
    Computer {
        id: HostId(name.to_owned()),
        remotes: BTreeMap::new(),
        threads: (0..threads)
            .map(|index| {
                let seq = u64::try_from(index).expect("a thread index fits in u64") + 1;
                thread(format!("thread-{index:05}"), &ids[index % ids.len()], seq)
            })
            .map(|thread| (thread.id.clone(), thread))
            .collect(),
        waiting: BTreeSet::new(),
        working: BTreeSet::new(),
        projects,
    }
}

const fn scene(now: i64) -> Scene<'static> {
    Scene {
        selected: None,
        query: "",
        now,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Group {
    label: String,
    marked: (HostId, ProjectId),
    threads: Vec<(HostId, ThreadId, String, RowState, bool)>,
}

fn shown(entries: &Entries) -> Vec<Group> {
    let mut shown: Vec<Group> = Vec::new();
    for entry in entries.iter() {
        match entry {
            Entry::Project(section) => shown.push(Group {
                label: section.group.label.clone(),
                marked: (section.host.clone(), section.project.clone()),
                threads: Vec::new(),
            }),
            Entry::Thread(row) => shown
                .last_mut()
                .expect("a thread follows its project")
                .threads
                .push((
                    row.host.clone(),
                    row.id.clone(),
                    row.title.as_str().to_owned(),
                    row.state,
                    row.selected,
                )),
            Entry::Hit(_) | Entry::Heading(_) => panic!("no message was searched"),
        }
    }
    shown
}

fn listed<'a>(computers: &[&'a Computer]) -> Vec<(&'a Computer, &'a Thread)> {
    computers
        .iter()
        .flat_map(|computer| {
            computer
                .threads
                .values()
                .filter(|thread| {
                    !thread.archived
                        && thread.parent_thread_id.is_none()
                        && computer.projects.contains_key(&thread.project_id)
                })
                .map(|thread| (*computer, thread))
        })
        .collect()
}

fn on_face(computer: &Computer, thread: &Thread, now: i64, face: Face) -> bool {
    let state = row_state(computer, thread);
    let live = matches!(
        state,
        RowState::Working | RowState::Waiting | RowState::Parked
    );
    let settled = thread.settled_seq > 0 && thread.settled_seq >= thread.activity_seq;
    let recent = state != RowState::Idle || now - thread.activity_at < DAY;
    match face {
        Face::Working => live || (!settled && recent),
        Face::Settled => settled && !live,
    }
}

fn grouped_and_sorted_from_scratch(
    computers: &[&Computer],
    scene: Scene<'_>,
    face: Face,
) -> Vec<Group> {
    let listed = listed(computers);
    let groups = groups(
        listed
            .iter()
            .map(|(computer, thread)| {
                let project = &computer.projects[&thread.project_id];
                Member {
                    host: computer.id.clone(),
                    project: project.id.clone(),
                    name: project.name.clone(),
                    path: project.path.clone(),
                    repository: computer.remotes.get(&project.id).cloned(),
                }
            })
            .collect(),
    );
    let group = |computer: &Computer, thread: &Thread| {
        &groups[&(computer.id.clone(), thread.project_id.clone())]
    };
    let mut recent = BTreeMap::new();
    for (computer, thread) in &listed {
        let prompted = thread.prompted_or_created_at();
        let latest = recent
            .entry(group(computer, thread).key.clone())
            .or_insert(prompted);
        *latest = (*latest).max(prompted);
    }
    let mut rows: Vec<_> = listed
        .into_iter()
        .filter(|(computer, thread)| on_face(computer, thread, scene.now, face))
        .collect();
    rows.sort_by_key(|(computer, thread)| {
        (
            Reverse(recent[&group(computer, thread).key]),
            Reverse(thread.prompted_or_created_at()),
            Reverse(thread.id.clone()),
            computer.id.clone(),
        )
    });
    let mut shown: Vec<(_, Vec<_>)> = Vec::new();
    for (computer, thread) in rows {
        let group = group(computer, thread);
        match shown.iter_mut().find(|(known, _)| *known == group) {
            Some((_, rows)) => rows.push((computer, thread)),
            None => shown.push((group, vec![(computer, thread)])),
        }
    }
    shown
        .into_iter()
        .map(|(group, rows)| {
            let (computer, thread) = rows
                .iter()
                .find(|(computer, thread)| computer.remotes.contains_key(&thread.project_id))
                .unwrap_or(&rows[0]);
            Group {
                label: group.label.clone(),
                marked: (computer.id.clone(), thread.project_id.clone()),
                threads: rows
                    .iter()
                    .map(|(computer, thread)| {
                        (
                            computer.id.clone(),
                            thread.id.clone(),
                            thread
                                .title
                                .clone()
                                .filter(|title| !title.trim().is_empty())
                                .unwrap_or_else(|| "New thread".to_owned()),
                            row_state(*computer, thread),
                            scene.selected == Some((&computer.id, &thread.id)),
                        )
                    })
                    .collect(),
            }
        })
        .collect()
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        let limit = u64::try_from(limit).expect("a small limit fits in u64");
        usize::try_from(self.0 % limit).expect("a value below the limit fits in usize")
    }

    fn pick<T: Clone>(&mut self, from: impl ExactSizeIterator<Item = T>) -> T {
        let index = self.below(from.len());
        from.into_iter()
            .nth(index)
            .expect("the picked index is in range")
    }
}

enum Told {
    Thread(HostId, ThreadId),
    Repositories,
    Everything,
}

fn change(computers: &mut [Computer], random: &mut Random, seq: &mut u64, now: &mut i64) -> Told {
    *seq += 1;
    let index = random.below(computers.len());
    let computer = &mut computers[index];
    let project = random.pick(
        computer
            .projects
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .into_iter(),
    );
    if computer.threads.is_empty() || random.below(12) == 0 {
        let mut thread = thread(format!("new-{seq}"), &project, *seq);
        thread.activity_at = *now;
        thread.prompted_at = Some(*now);
        let id = thread.id.clone();
        computer.threads.insert(id.clone(), thread);
        return Told::Thread(computer.id.clone(), id);
    }
    let id = random.pick(
        computer
            .threads
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .into_iter(),
    );
    let thread = computer
        .threads
        .get_mut(&id)
        .expect("the picked thread exists");
    match random.below(17) {
        0 => {
            thread.activity_seq = *seq;
            thread.activity_at = *now;
        }
        16 => {
            thread.activity_seq = *seq;
            thread.activity_at = *now;
            thread.prompted_at = Some(*now);
        }
        1 => {
            computer.working.insert(id.clone());
        }
        2 => {
            computer.working.remove(&id);
        }
        3 => {
            computer.waiting.insert(id.clone());
        }
        4 => {
            computer.waiting.remove(&id);
        }
        5 => thread.settled_seq = thread.activity_seq,
        6 => thread.settled_seq = 0,
        7 => thread.marked_unread = !thread.marked_unread,
        8 => thread.title = (seq.is_multiple_of(3)).then(|| format!("Renamed {seq}")),
        9 => thread.archived = !thread.archived,
        10 => {
            computer.threads.remove(&id);
        }
        11 => thread.project_id = project,
        12 => {
            *now += 7 * HOUR;
            return Told::Thread(computer.id.clone(), id);
        }
        13 => {
            if computer.remotes.remove(&project).is_none() {
                computer.remotes.insert(
                    project,
                    format!("https://github.com/artisan/repository-{}", random.below(3)),
                );
            }
            return Told::Repositories;
        }
        14 => {
            computer
                .projects
                .get_mut(&project)
                .expect("the picked project exists")
                .name = format!("project-{}", random.below(4));
            return Told::Everything;
        }
        _ => {
            if computer.projects.len() > 1 {
                computer.projects.remove(&project);
            }
            return Told::Everything;
        }
    }
    Told::Thread(computer.id.clone(), id)
}

#[test]
fn any_sequence_of_changes_lists_the_same_threads_as_sorting_and_grouping_them_again() {
    for seed in 1..=24_u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut computers = [computer("desk", 5, 40), computer("mini", 4, 25)];
        let (mut seq, mut now) = (1_000, NOW);
        let mut selected: Option<(HostId, ThreadId)> = None;
        let mut query = "";
        let mut lists = Lists::default();
        lists.reconcile(&computers.each_ref(), scene(now));
        let mut held = Vec::new();
        for step in 0..250 {
            let told = change(&mut computers, &mut random, &mut seq, &mut now);
            if random.below(9) == 0 {
                let computer = random.pick(computers.iter());
                selected = computer
                    .threads
                    .keys()
                    .next()
                    .map(|thread| (computer.id.clone(), thread.clone()));
            }
            if random.below(15) == 0 {
                query = random.pick(["", "renamed", "component 1", "repository"].into_iter());
            }
            let scene = Scene {
                selected: selected.as_ref().map(|(host, thread)| (host, thread)),
                query,
                now,
            };
            let online = if random.below(20) == 0 {
                &computers[..1]
            } else {
                &computers[..]
            };
            let online: Vec<_> = online.iter().collect();
            match told {
                Told::Thread(host, thread) if online.len() == computers.len() => {
                    lists.update(&online, &BTreeSet::from([(host, thread)]), scene);
                }
                Told::Repositories if online.len() == computers.len() => {
                    lists.follow_repositories(&online);
                    lists.update(&online, &BTreeSet::new(), scene);
                }
                Told::Thread(..) | Told::Repositories | Told::Everything => {
                    lists.reconcile(&online, scene);
                }
            }
            if online.len() < computers.len() {
                let expected = Lists::of(&online, scene);
                assert_eq!(lists, expected, "seed {seed}, step {step}, one is offline");
                lists.reconcile(&computers.each_ref(), scene);
            }
            let all = computers.each_ref();
            let rebuilt = Lists::of(&all, scene);
            assert_eq!(lists, rebuilt, "seed {seed}, step {step}, {query:?}");
            assert_eq!(
                lists.next_tick(),
                rebuilt.next_tick(),
                "seed {seed}, step {step}"
            );
            for face in [Face::Working, Face::Settled] {
                let entries = lists.entries(&computers[0], face);
                let keys: HashSet<_> = (0..entries.len()).map(|index| entries.key(index)).collect();
                assert_eq!(keys.len(), entries.len(), "every entry has its own key");
                if query.is_empty() {
                    assert_eq!(
                        shown(&entries),
                        grouped_and_sorted_from_scratch(&all, scene, face),
                        "seed {seed}, step {step}, {face:?}"
                    );
                }
                if let Some((_, then)) = held.iter().rev().nth(1) {
                    assert_changes_cover(then, &entries, &format!("seed {seed}, step {step}"));
                }
                held.push((shown(&entries), entries));
            }
            if step % 25 == 0 {
                for (then, entries) in std::mem::take(&mut held) {
                    assert_eq!(shown(&entries), then, "a drawn list keeps its own rows");
                }
            }
        }
    }
}

fn keys(entries: &Entries) -> Vec<u64> {
    (0..entries.len()).map(|index| entries.key(index)).collect()
}

fn replayed(before: &Entries, after: &Entries) -> Vec<Option<u64>> {
    let mut drawn: Vec<_> = keys(before).into_iter().map(Some).collect();
    for change in after.changes_since(before, std::iter::empty()) {
        match change {
            Change::Splice {
                at,
                removed,
                inserted,
            } => {
                drawn.splice(at..at + removed, vec![None; inserted]);
            }
            Change::Update { rows } => drawn[rows].fill(None),
        }
    }
    drawn
}

fn assert_changes_cover(before: &Entries, after: &Entries, when: &str) {
    let known: BTreeMap<_, _> = (0..before.len())
        .map(|index| (before.key(index), (before.lead(index), before.at(index))))
        .collect();
    let drawn = replayed(before, after);
    assert_eq!(drawn.len(), after.len(), "{when}");
    for (index, key) in drawn.into_iter().enumerate() {
        let Some(key) = key else { continue };
        assert_eq!(key, after.key(index), "{when}, row {index}");
        let (lead, entry) = known[&key];
        assert_eq!(lead.to_bits(), after.lead(index).to_bits(), "{when}");
        match (entry, after.at(index)) {
            (Entry::Thread(old), Entry::Thread(new)) => assert!(Rc::ptr_eq(old, new), "{when}"),
            (Entry::Project(old), Entry::Project(new)) => assert_eq!(
                (&old.group, &old.host, &old.project),
                (&new.group, &new.host, &new.project),
                "{when}"
            ),
            (old, new) => panic!("{when}: {old:?} became {new:?}"),
        }
    }
}

fn rows(lists: &Lists) -> Vec<Rc<RowData>> {
    lists.inbox.iter().map(Rc::clone).collect()
}

fn changed_rows(before: &[Rc<RowData>], after: &[Rc<RowData>]) -> Vec<ThreadId> {
    after
        .iter()
        .filter(|row| !before.iter().any(|known| Rc::ptr_eq(known, row)))
        .map(|row| row.id.clone())
        .collect()
}

#[test]
fn a_status_change_rebuilds_one_row_and_leaves_every_other_row_in_place() {
    let mut desk = computer("desk", 7, 182);
    let mut lists = Lists::of(&[&desk], scene(NOW));
    let before = rows(&lists);
    let id = ThreadId::from("thread-00090");
    for told in [true, false] {
        let before = rows(&lists);
        let drawn = lists.entries(&desk, Face::Working);
        if told {
            desk.working.insert(id.clone());
            assert!(lists.update(
                &[&desk],
                &BTreeSet::from([(desk.id.clone(), id.clone())]),
                scene(NOW)
            ));
        } else {
            desk.working.remove(&id);
            assert!(lists.reconcile(&[&desk], scene(NOW)));
        }
        assert_eq!(
            changed_rows(&before, &rows(&lists)),
            std::slice::from_ref(&id)
        );
        assert!(
            matches!(
                lists
                    .entries(&desk, Face::Working)
                    .changes_since(&drawn, std::iter::empty())
                    .as_slice(),
                [Change::Update { rows }] if rows.len() == 1
            ),
            "no thread moved, so only the changed row is drawn again"
        );
    }
    assert_eq!(before, rows(&lists));

    desk.threads.get_mut(&id).unwrap().prompted_at = Some(NOW);
    assert!(lists.reconcile(&[&desk], scene(NOW)));
    assert_eq!(
        changed_rows(&before, &rows(&lists)),
        std::slice::from_ref(&id)
    );
    assert_eq!(lists.inbox.iter().next().map(|row| &row.id), Some(&id));

    let newest = desk.threads.get_mut(&id).unwrap();
    newest.activity_seq += 1;
    newest.read_seq += 1;
    assert!(
        !lists.reconcile(&[&desk], scene(NOW)),
        "activity that moves nothing and draws nothing is not a change"
    );
}

#[test]
fn only_a_message_from_the_user_moves_a_thread_or_its_project() {
    let mut desk = computer("desk", 3, 12);
    let mut lists = Lists::of(&[&desk], scene(NOW));
    let order = |lists: &Lists, desk: &Computer| {
        shown(&lists.entries(desk, Face::Working))
            .into_iter()
            .map(|group| {
                let threads: Vec<_> = group.threads.into_iter().map(|row| row.1).collect();
                (group.label, threads)
            })
            .collect::<Vec<_>>()
    };
    let before = order(&lists, &desk);
    let id = before.last().unwrap().1.last().unwrap().clone();
    let told = BTreeSet::from([(desk.id.clone(), id.clone())]);

    desk.working.insert(id.clone());
    let thread = desk.threads.get_mut(&id).unwrap();
    (thread.activity_seq, thread.activity_at) = (1_000, NOW);
    lists.update(&[&desk], &told, scene(NOW));
    assert_eq!(order(&lists, &desk), before, "the agent started");

    desk.working.remove(&id);
    let thread = desk.threads.get_mut(&id).unwrap();
    (thread.activity_seq, thread.activity_at) = (1_001, NOW + 1);
    lists.update(&[&desk], &told, scene(NOW + 1));
    assert_eq!(lists.row(&desk.id, &id).unwrap().state, RowState::Unread);
    assert_eq!(order(&lists, &desk), before, "the agent finished");

    desk.threads.get_mut(&id).unwrap().prompted_at = Some(NOW + 2);
    lists.update(&[&desk], &told, scene(NOW + 2));
    let after = order(&lists, &desk);
    assert_eq!(after[0].0, before.last().unwrap().0);
    assert_eq!(after[0].1[0], id);
}

#[test]
fn a_pass_without_a_change_allocates_nothing() {
    let mut desk = computer("desk", 7, 182);
    let remote = desk.projects.keys().next().unwrap().clone();
    desk.remotes
        .insert(remote, "https://github.com/artisan/editor".to_owned());
    let mini = computer("mini", 3, 40);
    let hosts = [&desk, &mini];
    let selected = ThreadId::from("thread-00003");
    let scene = Scene {
        selected: Some((&desk.id, &selected)),
        query: "component",
        now: NOW,
    };
    let mut lists = Lists::of(&hosts, scene);
    let touched = BTreeSet::from([(mini.id.clone(), ThreadId::from("thread-00001"))]);
    let revision = lists.revision();
    let bytes = bytes_allocated(|| {
        assert!(!lists.reconcile(&hosts, scene));
        assert!(!lists.update(&hosts, &touched, scene));
    });
    assert_eq!(bytes, 0);
    assert_eq!(lists.revision(), revision);
}

#[test]
fn a_thread_that_moves_to_the_top_leaves_the_rest_of_a_long_list_alone() {
    let mut desk = computer("desk", 1, 5_000);
    let mut lists = Lists::of(&[&desk], scene(NOW));
    let before = lists.entries(&desk, Face::Working);
    let id = ThreadId::from("thread-02500");
    let moved = desk.threads.get_mut(&id).unwrap();
    moved.prompted_at = Some(NOW);
    assert!(lists.update(
        &[&desk],
        &BTreeSet::from([(desk.id.clone(), id)]),
        scene(NOW)
    ));
    let after = lists.entries(&desk, Face::Working);
    assert_eq!(
        after.changes_since(&before, std::iter::empty()),
        [
            Change::Splice {
                at: 1,
                removed: 0,
                inserted: 1
            },
            Change::Update { rows: 2..3 },
            Change::Splice {
                at: 2_501,
                removed: 1,
                inserted: 0
            },
        ]
    );
}

#[test]
fn updating_one_thread_does_not_copy_the_other_five_thousand() {
    let cost = |threads: usize| {
        let mut desk = computer("desk", 1, threads);
        let mut lists = Lists::of(&[&desk], scene(NOW));
        let id = ThreadId(format!("thread-{:05}", threads / 2));
        let told = BTreeSet::from([(desk.id.clone(), id.clone())]);
        let drawn = lists.entries(&desk, Face::Working);
        desk.working.insert(id.clone());
        let status = bytes_allocated(|| assert!(lists.update(&[&desk], &told, scene(NOW))));
        let moved = desk.threads.get_mut(&id).unwrap();
        moved.prompted_at = Some(NOW);
        let drawn = (drawn, lists.entries(&desk, Face::Working));
        let order = bytes_allocated(|| assert!(lists.update(&[&desk], &told, scene(NOW))));
        assert_eq!(drawn.0.len(), drawn.1.len());
        (status, order)
    };
    let few = cost(182);
    let many = cost(5_000);
    assert!(
        many.0 < 2 * few.0,
        "a status change took {} bytes with 182 threads and {} with 5,000",
        few.0,
        many.0
    );
    assert!(
        many.1 < 4 * few.1,
        "a move to the top took {} bytes with 182 threads and {} with 5,000",
        few.1,
        many.1
    );
}

#[test]
fn an_idle_thread_leaves_the_working_list_one_day_after_its_last_activity() {
    let mut desk = computer("desk", 1, 2);
    let old = ThreadId::from("thread-00000");
    desk.threads.get_mut(&old).unwrap().activity_at = NOW - DAY + 5;
    let settled = desk
        .threads
        .get_mut(&ThreadId::from("thread-00001"))
        .unwrap();
    settled.settled_seq = settled.activity_seq;
    settled.activity_at = NOW - DAY + 2;
    let mut lists = Lists::of(&[&desk], scene(NOW));
    assert_eq!(
        lists.next_tick(),
        Some(NOW + 5),
        "a settled thread does not move with time"
    );
    let nothing = BTreeSet::new();
    assert!(!lists.update(&[&desk], &nothing, scene(NOW + 4)));
    assert_eq!(lists.inbox.iter().count(), 1);
    assert!(lists.update(&[&desk], &nothing, scene(NOW + 5)));
    assert_eq!(lists.inbox.iter().count(), 0);
    assert_eq!(lists.next_tick(), None);
    let searching = Scene {
        query: "component",
        ..scene(NOW + 5)
    };
    assert!(lists.reconcile(&[&desk], searching));
    assert_eq!(
        lists.inbox.iter().map(|row| &row.id).collect::<Vec<_>>(),
        [&old],
        "a search still finds the hidden thread"
    );
}
