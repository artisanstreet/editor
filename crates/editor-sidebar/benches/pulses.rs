use artisan_api::{EngineConfig, EngineId, Project, ProjectId, RunStatus, Thread, ThreadId};
use divan::Bencher;
use editor_core::HostId;
use editor_sidebar::list::{HostSnapshot, Lists, Scene};
use std::collections::{BTreeSet, HashMap};

const NOW: i64 = 1_000_000_000_000;

struct Computer {
    id: HostId,
    threads: HashMap<ThreadId, Thread>,
    projects: HashMap<ProjectId, Project>,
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
    fn repository_url(&self, _: &ProjectId) -> Option<&str> {
        None
    }
    fn is_waiting(&self, _: &ThreadId) -> bool {
        false
    }
    fn is_working(&self, id: &ThreadId) -> bool {
        self.threads
            .get(id)
            .is_some_and(|thread| thread.background_work)
    }
    fn run_status(&self, _: &ThreadId) -> Option<RunStatus> {
        None
    }
}

fn computer(threads: usize) -> Computer {
    let projects: Vec<Project> = (0..20)
        .map(|index| Project {
            id: ProjectId(format!("project-{index}")),
            path: format!("/work/project-{index}"),
            name: format!("project-{index}"),
            seq: 0,
            created_at: 0,
            removed: false,
            web_url: None,
        })
        .collect();
    Computer {
        id: HostId("desk".into()),
        threads: (0..threads)
            .map(|index| {
                let seq = u64::try_from(index).expect("a thread index fits in u64") + 1;
                Thread {
                    id: ThreadId(format!("thread-{index:05}")),
                    project_id: projects[index % projects.len()].id.clone(),
                    title: Some(format!("Refactor component {index}")),
                    config: EngineConfig::new(EngineId::Claude),
                    activity_seq: seq,
                    activity_at: NOW,
                    prompted_at: Some(NOW),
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
                    queued: Vec::new(),
                }
            })
            .map(|thread| (thread.id.clone(), thread))
            .collect(),
        projects: projects
            .into_iter()
            .map(|project| (project.id.clone(), project))
            .collect(),
    }
}

const fn scene() -> Scene<'static> {
    Scene {
        selected: None,
        query: "",
        now: NOW,
    }
}

fn main() {
    divan::main();
}

#[divan::bench(args = [182, 5_000])]
fn one_thread_starts_or_stops_working(bencher: Bencher<'_, '_>, threads: usize) {
    let mut desk = computer(threads);
    let mut lists = Lists::of(&[&desk], scene());
    let id = ThreadId(format!("thread-{:05}", threads / 2));
    let told = BTreeSet::from([(desk.id.clone(), id.clone())]);
    bencher.bench_local(|| {
        let thread = desk.threads.get_mut(&id).expect("the thread is listed");
        thread.background_work = !thread.background_work;
        lists.update(&[&desk], &told, scene())
    });
}

#[divan::bench(args = [182, 5_000])]
fn a_pass_finds_nothing_changed(bencher: Bencher<'_, '_>, threads: usize) {
    let desk = computer(threads);
    let mut lists = Lists::of(&[&desk], scene());
    bencher.bench_local(|| lists.reconcile(&[&desk], scene()));
}

#[divan::bench(args = [182, 5_000])]
fn every_thread_is_listed_for_the_first_time(bencher: Bencher<'_, '_>, threads: usize) {
    let desk = computer(threads);
    bencher.bench_local(|| Lists::of(&[&desk], scene()));
}
