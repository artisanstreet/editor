use std::collections::BTreeMap;

use artisan_api::{Memory, MemoryKind, MemoryScope, MemorySummary, Project, ProjectId};
use editor_core::Problem;
use editor_settings::memory::{
    Listing, MemoryForm, MemoryKey, MemoryResult, Opened, Operation, groups,
};

fn summary(scope: MemoryScope, name: &str) -> MemorySummary {
    MemorySummary {
        scope,
        name: name.to_owned(),
        kind: MemoryKind::Feedback,
        description: format!("about {name}"),
        updated_at: 1,
    }
}

fn memory(scope: MemoryScope, name: &str) -> Memory {
    Memory {
        summary: summary(scope, name),
        body: format!("{name} body"),
    }
}

fn key(name: &str) -> MemoryKey {
    MemoryKey {
        scope: MemoryScope::Global,
        name: name.to_owned(),
    }
}

fn loaded(names: &[&str]) -> MemoryForm {
    let mut form = MemoryForm::default();
    form.sync_host(Some("mini".into()));
    let (ticket, _) = form.list().expect("the form has work to send");
    form.complete(
        &ticket,
        MemoryResult::Listed(Ok(names
            .iter()
            .map(|name| summary(MemoryScope::Global, name))
            .collect())),
    );
    form
}

fn names(form: &MemoryForm) -> Vec<(String, String)> {
    match &form.listing {
        Listing::Loaded(memories) => memories
            .iter()
            .map(|memory| (memory.name.clone(), memory.description.clone()))
            .collect(),
        Listing::Stale | Listing::Loading | Listing::ReloadPending | Listing::Failed(_) => {
            Vec::new()
        }
    }
}

#[test]
fn the_list_loads_once_and_again_only_after_it_goes_stale() {
    let mut form = MemoryForm::default();
    assert!(form.list().is_none(), "nothing loads without a computer");
    form.sync_host(Some("mini".into()));
    let (ticket, operation) = form.list().expect("the form has work to send");
    assert!(matches!(operation, Operation::List));
    assert!(form.list().is_none(), "one load at a time");
    form.invalidate();
    assert!(
        form.list().is_none(),
        "a load in flight is not restarted when the page reopens"
    );
    form.complete(&ticket, MemoryResult::Listed(Ok(Vec::new())));
    let (ticket, _) = form
        .list()
        .expect("one refresh after an invalidation during loading");
    form.complete(&ticket, MemoryResult::Listed(Err(Problem::new("offline"))));
    assert!(matches!(form.listing, Listing::Failed(_)));
    form.invalidate();
    assert!(form.list().is_some(), "reopening the page retries");
}

#[test]
fn an_answer_for_another_computer_or_an_older_visit_is_ignored() {
    let mut form = MemoryForm::default();
    form.sync_host(Some("mini".into()));
    let (old, _) = form.list().expect("the form has work to send");
    form.sync_host(Some("desktop".into()));
    form.complete(
        &old,
        MemoryResult::Listed(Ok(vec![summary(MemoryScope::Global, "tone")])),
    );
    assert!(matches!(form.listing, Listing::Stale));
    form.sync_host(Some("mini".into()));
    form.complete(
        &old,
        MemoryResult::Listed(Ok(vec![summary(MemoryScope::Global, "tone")])),
    );
    assert!(
        matches!(form.listing, Listing::Stale),
        "coming back to the same computer starts a new visit"
    );
}

#[test]
fn opening_reads_the_body_and_saving_updates_the_list() {
    let mut form = loaded(&["tone", "deploys"]);
    let (ticket, operation) = form.open(key("tone")).expect("the form has work to send");
    assert!(matches!(operation, Operation::Read(asked) if asked == key("tone")));
    assert!(
        form.save("x", "y").is_none(),
        "nothing to save before the body arrives"
    );
    let filled = form.complete(
        &ticket,
        MemoryResult::Read(key("tone"), Ok(memory(MemoryScope::Global, "tone"))),
    );
    assert_eq!(filled.map(|memory| memory.body), Some("tone body".into()));

    let (ticket, operation) = form
        .save("how to write", "plain words")
        .expect("the form has work to send");
    assert!(matches!(
        operation,
        Operation::Revise(asked, revision) if asked == key("tone") && revision.body == "plain words"
    ));
    assert!(form.saving());
    form.cancel();
    assert!(form.saving(), "a save in flight can't be cancelled");
    assert!(form.forget(key("tone")).is_none(), "nor deleted under it");

    let mut revised = memory(MemoryScope::Global, "tone");
    revised.summary.description = "how to write".into();
    form.complete(&ticket, MemoryResult::Revised(key("tone"), Ok(revised)));
    assert!(form.opened.is_none());
    assert_eq!(
        names(&form),
        [
            ("tone".to_owned(), "how to write".to_owned()),
            ("deploys".to_owned(), "about deploys".to_owned()),
        ]
    );
}

#[test]
fn a_refused_save_keeps_the_memory_open_with_the_reason() {
    let mut form = loaded(&["tone"]);
    let (ticket, _) = form.open(key("tone")).expect("the form has work to send");
    form.complete(
        &ticket,
        MemoryResult::Read(key("tone"), Ok(memory(MemoryScope::Global, "tone"))),
    );
    let (ticket, _) = form.save("fine", "").expect("the form has work to send");
    form.complete(
        &ticket,
        MemoryResult::Revised(key("tone"), Err(Problem::new("empty"))),
    );
    assert!(matches!(&form.opened, Some(Opened::Editing(memory)) if memory.summary.name == "tone"));
    assert_eq!(form.error, Some(Problem::new("empty")));
    assert_eq!(names(&form), [("tone".to_owned(), "about tone".to_owned())]);
}

#[test]
fn a_late_read_of_a_memory_no_longer_open_fills_nothing() {
    let mut form = loaded(&["tone", "deploys"]);
    let (first, _) = form.open(key("tone")).expect("the form has work to send");
    form.open(key("deploys"))
        .expect("the form has work to send");
    let filled = form.complete(
        &first,
        MemoryResult::Read(key("tone"), Ok(memory(MemoryScope::Global, "tone"))),
    );
    assert!(filled.is_none());
    assert!(matches!(&form.opened, Some(Opened::Reading(open)) if *open == key("deploys")));
}

#[test]
fn deleting_closes_the_memory_and_removes_it_once_forge_agrees() {
    let mut form = loaded(&["tone", "deploys"]);
    form.open(key("tone")).expect("the form has work to send");
    let (ticket, operation) = form.forget(key("tone")).expect("the form has work to send");
    assert!(matches!(operation, Operation::Forget(asked) if asked == key("tone")));
    assert!(form.opened.is_none());
    assert!(form.forget(key("tone")).is_none(), "one delete at a time");
    assert!(form.open(key("tone")).is_none());
    assert_eq!(names(&form).len(), 2, "it stays listed until Forge answers");
    form.complete(&ticket, MemoryResult::Forgot(key("tone"), Ok(())));
    assert_eq!(
        names(&form),
        [("deploys".to_owned(), "about deploys".to_owned())]
    );

    let (ticket, _) = form
        .forget(key("deploys"))
        .expect("the form has work to send");
    form.complete(
        &ticket,
        MemoryResult::Forgot(key("deploys"), Err(Problem::new("offline"))),
    );
    assert_eq!(names(&form).len(), 1);
    assert_eq!(form.error, Some(Problem::new("offline")));
    assert!(
        form.forget(key("deploys")).is_some(),
        "it can be tried again"
    );
}

#[test]
fn memories_group_into_every_project_and_each_project_by_name() {
    let app = ProjectId::from("p-app");
    let web = ProjectId::from("p-web");
    let gone = ProjectId::from("p-gone");
    let project = |id: &ProjectId, name: &str| Project {
        id: id.clone(),
        path: format!("/work/{name}"),
        name: name.to_owned(),
        seq: 0,
        created_at: 0,
        removed: false,
        web_url: None,
    };
    let projects = BTreeMap::from([
        (app.clone(), project(&app, "zebra")),
        (web.clone(), project(&web, "artisan")),
    ]);
    let listed = [
        summary(MemoryScope::Project { project: app }, "deploys"),
        summary(MemoryScope::Global, "tone"),
        summary(
            MemoryScope::Project {
                project: web.clone(),
            },
            "style",
        ),
        summary(MemoryScope::Global, "about-me"),
        summary(MemoryScope::Project { project: gone }, "old"),
        summary(MemoryScope::Project { project: web }, "api"),
    ];
    let grouped = groups(&listed, &projects);
    let names = |memories: &[&MemorySummary]| -> Vec<String> {
        memories.iter().map(|memory| memory.name.clone()).collect()
    };
    assert_eq!(names(&grouped.global), ["about-me", "tone"]);
    let projects: Vec<(String, Vec<String>)> = grouped
        .projects
        .iter()
        .map(|(title, memories)| (title.clone(), names(memories)))
        .collect();
    assert_eq!(
        projects,
        [
            (
                "artisan".to_owned(),
                vec!["api".to_owned(), "style".to_owned()]
            ),
            ("p-gone".to_owned(), vec!["old".to_owned()]),
            ("zebra".to_owned(), vec!["deploys".to_owned()]),
        ]
    );
}

#[test]
fn reopening_the_same_memory_accepts_only_the_latest_body() {
    for delayed in [false, true] {
        let mut form = loaded(&["tone"]);
        let (old, _) = form.open(key("tone")).unwrap();
        form.cancel();
        let (new, _) = form.open(key("tone")).unwrap();
        let reading = || MemoryResult::Read(key("tone"), Ok(memory(MemoryScope::Global, "tone")));
        if !delayed {
            assert!(form.complete(&old, reading()).is_none());
        }
        let mut fresh = memory(MemoryScope::Global, "tone");
        fresh.body = "fresh".into();
        assert_eq!(
            form.complete(&new, MemoryResult::Read(key("tone"), Ok(fresh)))
                .unwrap()
                .body,
            "fresh"
        );
        if delayed {
            assert!(form.complete(&old, reading()).is_none());
        }
        assert!(matches!(form.opened, Some(Opened::Editing(memory)) if memory.body == "fresh"));
    }
}

#[test]
fn a_listing_in_flight_cannot_undo_a_save_or_forget() {
    for forget in [false, true] {
        let mut form = loaded(&["tone"]);
        let (read, _) = form.open(key("tone")).unwrap();
        form.complete(
            &read,
            MemoryResult::Read(key("tone"), Ok(memory(MemoryScope::Global, "tone"))),
        );
        form.invalidate();
        let (old, _) = form.list().unwrap();
        let mut expected = Vec::new();
        if forget {
            let (ticket, _) = form.forget(key("tone")).unwrap();
            form.complete(&ticket, MemoryResult::Forgot(key("tone"), Ok(())));
        } else {
            let (ticket, _) = form.save("new", "text").unwrap();
            let mut revised = memory(MemoryScope::Global, "tone");
            revised.summary.description = "new".into();
            expected.push(revised.summary.clone());
            form.complete(&ticket, MemoryResult::Revised(key("tone"), Ok(revised)));
        }
        form.complete(
            &old,
            MemoryResult::Listed(Ok(vec![summary(MemoryScope::Global, "tone")])),
        );
        let (ticket, _) = form.list().expect("obsolete listing needs one refresh");
        form.complete(&ticket, MemoryResult::Listed(Ok(expected.clone())));
        assert!(matches!(form.listing,Listing::Loaded(ref rows) if *rows == expected));
        assert!(form.list().is_none());
    }
}
