use super::sidebar::{Host, thread, threads};
use aqua_ui::collection_runtime::Change;
use artisan_api::{ItemId, Project, ProjectId, TextHit, Thread, ThreadId};
use editor_aqua::sidebar::{
    faces::Face,
    geometry::{Entries, Entry},
    list::{HitRow, Lists, Scene},
};

const NOW: i64 = 1_000_000_000;

fn project(name: &str) -> Project {
    Project {
        id: ProjectId::from(name),
        path: format!("/work/{name}"),
        name: name.to_owned(),
        seq: 0,
        created_at: 0,
        removed: false,
        web_url: None,
    }
}

fn titled(project: &str, seq: u64, title: &str) -> Thread {
    Thread {
        title: Some(title.to_owned()),
        ..thread(&ProjectId::from(project), seq, 0)
    }
}

fn host(projects: &[&str], threads: Vec<Thread>) -> Host {
    let mut host = Host::new(project(projects[0]), threads);
    host.projects = projects.iter().map(|name| project(name)).collect();
    host
}

fn listed(host: &Host, query: &str) -> Lists {
    Lists::of(
        &[host],
        Scene {
            selected: None,
            query,
            now: NOW,
        },
    )
}

fn kinds(entries: &Entries) -> Vec<&'static str> {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Project(_) => "project",
            Entry::Thread(_) => "thread",
            Entry::Heading(_) => "heading",
            Entry::Hit(_) => "hit",
        })
        .collect()
}

#[test]
fn projects_follow_their_latest_activity_and_only_gaps_separate_their_threads() {
    let mut settled = titled("a", 1, "settled");
    settled.settled_seq = 1;
    let mut host = host(
        &["a", "b", "scratch"],
        vec![
            titled("b", 2, "older b"),
            titled("scratch", 3, "no project"),
            titled("a", 4, "older a"),
            titled("b", 5, "newest b"),
            titled("a", 6, "newest a"),
            settled,
        ],
    );
    host.repository = None;
    let lists = listed(&host, "");
    let entries = lists.entries(&host, Face::Working);
    let titles: Vec<_> = threads(&entries)
        .into_iter()
        .map(|row| row.title.as_str())
        .collect();
    assert_eq!(
        titles,
        ["newest a", "older a", "newest b", "older b", "no project"]
    );
    assert_eq!(
        kinds(&entries),
        [
            "project", "thread", "thread", "project", "thread", "thread", "project", "thread"
        ]
    );
    let leads: Vec<_> = (0..entries.len())
        .map(|index| entries.lead(index))
        .collect();
    let [first, headed, spaced, grouped, ..] = leads[..] else {
        panic!("eight entries have eight leads: {leads:?}");
    };
    test_support::assert_near!(first, 0.0);
    test_support::assert_near!(headed, 0.0);
    assert!(0.0 < spaced && spaced < grouped, "{leads:?}");
    assert_eq!(leads[3..6], [grouped, headed, spaced]);
    assert_eq!(
        kinds(&lists.entries(&host, Face::Settled)),
        ["project", "thread"]
    );
}

#[test]
fn a_search_finds_fuzzy_matches_in_every_thread_and_marks_what_matched() {
    let mut old = titled("editor", 3, "Gradient BUTTON variants");
    old.activity_at = 0;
    let mut settled = titled("editor", 4, "Status line wording");
    settled.settled_seq = 4;
    let host = host(
        &["editor"],
        vec![
            titled("editor", 1, "Subagent status and breadcrumb title bugs"),
            titled("editor", 2, "Installer binary"),
            old,
            settled,
        ],
    );
    let found = |query: &str, face| {
        threads(&listed(&host, query).entries(&host, face))
            .into_iter()
            .map(|row| {
                let title = row.title.as_str();
                let marks: Vec<_> = row
                    .matched
                    .iter()
                    .map(|range| {
                        title
                            .get(range.clone())
                            .expect("the test text slices on a char boundary")
                            .to_owned()
                    })
                    .collect();
                (title.to_owned(), marks)
            })
            .collect::<Vec<_>>()
    };
    let titles = |query: &str, face| {
        found(query, face)
            .into_iter()
            .map(|row| row.0)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        titles("  ", Face::Working),
        [
            "Installer binary",
            "Subagent status and breadcrumb title bugs"
        ],
        "a blank search is no search"
    );
    assert_eq!(
        found("status", Face::Working),
        [(
            "Subagent status and breadcrumb title bugs".to_owned(),
            vec!["status".to_owned()]
        )]
    );
    assert_eq!(
        found("status", Face::Settled),
        [("Status line wording".to_owned(), vec!["Status".to_owned()])]
    );
    assert_eq!(
        found("button grad", Face::Working),
        [(
            "Gradient BUTTON variants".to_owned(),
            vec!["Grad".to_owned(), "BUTTON".to_owned()]
        )],
        "an old thread that is not listed is still found"
    );
    assert_eq!(
        titles("sbgt brd", Face::Working),
        ["Subagent status and breadcrumb title bugs"]
    );
    assert_eq!(
        titles("owner repository", Face::Working).len(),
        3,
        "a project name finds its threads"
    );
    assert_eq!(titles("nothing here", Face::Working), Vec::<String>::new());
}

#[test]
fn message_hits_follow_the_thread_matches_under_their_own_heading() {
    let hit = |snippet: &str, matched: (u32, u32)| {
        HitRow::of(
            &TextHit {
                thread_id: ThreadId::new(),
                thread_title: Some("Scene bound fix".into()),
                project_id: ProjectId::from("editor"),
                item_id: ItemId::new(),
                position: 7,
                created_at: 0,
                snippet: snippet.into(),
                matched,
                offset: (40, 51),
                length: 120,
            },
            "scene bound".into(),
        )
    };
    let found = hit("Raising the Scene Bound fixed it.", (12, 23)).unwrap();
    assert_eq!(
        found.snippet.get(found.matched.clone()),
        Some("Scene Bound")
    );
    assert_eq!(found.title, "Scene bound fix");
    assert_eq!(hit("short", (2, 40)), None);

    let mut settled = titled("editor", 2, "Done");
    settled.settled_seq = 2;
    let settled_hit = HitRow {
        thread: settled.id.clone(),
        ..found.clone()
    };
    let host = host(
        &["editor"],
        vec![titled("editor", 1, "Scene bound fix"), settled],
    );
    let mut lists = listed(&host, "scene bound");
    let hits: std::rc::Rc<[HitRow]> = [
        found,
        settled_hit,
        hit("the scene bound is 512", (4, 15)).unwrap(),
    ]
    .into();
    let before = lists.entries(&host, Face::Working);
    assert!(lists.show_hits(Some(&hits)));
    assert!(!lists.show_hits(Some(&hits)));
    let entries = lists.entries(&host, Face::Working);
    assert_eq!(
        kinds(&entries),
        ["project", "thread", "heading", "hit", "hit"]
    );
    assert_ne!(entries.key(3), entries.key(4));
    assert_eq!(
        entries.changes_since(&before, std::iter::empty()),
        [Change::Splice {
            at: 2,
            removed: 0,
            inserted: 3
        }]
    );
    assert_eq!(
        kinds(&lists.entries(&host, Face::Settled)),
        ["heading", "hit"]
    );
}
