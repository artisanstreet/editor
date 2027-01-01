use artisan_api::{
    Event, InspectorSummary, Item, ItemId, ItemKind, OutlineEntry, Seq, Status, ThreadId, ToolKind,
};
use editor_core::{Core, HostId};
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;

const PATH: &str = "/threads/outlined/inspector";

fn thread() -> ThreadId {
    ThreadId("outlined".into())
}

fn entry(position: Seq, label: &str) -> OutlineEntry {
    OutlineEntry {
        id: ItemId(label.into()),
        position,
        label: label.into(),
        images: Vec::new(),
    }
}

fn shown(core: &Core, host: &HostId) -> Option<(Seq, Vec<String>)> {
    let summary = core.host(host)?.thread_summary(&thread())?;
    Some((
        summary.value.as_ref()?.revision,
        summary
            .outline
            .iter()
            .map(|entry| entry.label.clone())
            .collect(),
    ))
}

fn settle_on(stubbed: &mut StubbedHost, revision: Seq) -> Vec<String> {
    stubbed.settle("the refreshed summary arrives", |core, host| {
        shown(core, host).is_some_and(|(shown, _)| shown == revision)
    });
    shown(&stubbed.core, &stubbed.host)
        .map(|(_, labels)| labels)
        .expect("the summary is shown")
}

fn touch(stubbed: &StubbedHost) -> Seq {
    let seq = stubbed.forge.head() + 1;
    stubbed.forge.publish(Event::Item {
        item: Item {
            id: ItemId("edit".into()),
            thread_id: thread(),
            position: 1,
            seq,
            run_id: None,
            parent_id: None,
            status: Status::Done,
            created_at: 0,
            updated_at: 0,
            kind: ItemKind::Tool {
                tool: ToolKind::Edit {
                    changes: Vec::new().into(),
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
        },
    })
}

#[test]
fn a_refresh_keeps_the_outline_forge_says_has_not_changed_and_takes_a_new_one() {
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    stubbed.host_mut().observe_thread(Some(thread()));
    let first = stubbed.take("GET", PATH);
    assert_eq!(
        first.query(),
        None,
        "the first load asks for the whole outline"
    );
    first.respond(InspectorSummary {
        revision: 0,
        outline: vec![entry(1, "Fix the build")],
        outline_revision: 1,
        ..InspectorSummary::default()
    });
    assert_eq!(settle_on(&mut stubbed, 0), ["Fix the build"]);

    let quiet = touch(&stubbed);
    let refresh = stubbed.take("GET", PATH);
    assert_eq!(refresh.query(), Some("outline=1"));
    refresh.respond(InspectorSummary {
        revision: quiet,
        outline_revision: 1,
        ..InspectorSummary::default()
    });
    assert_eq!(settle_on(&mut stubbed, quiet), ["Fix the build"]);

    let prompted = touch(&stubbed);
    let refresh = stubbed.take("GET", PATH);
    assert_eq!(refresh.query(), Some("outline=1"));
    refresh.respond(InspectorSummary {
        revision: prompted,
        outline: vec![entry(1, "Fix the build"), entry(9, "Now the tests")],
        outline_revision: prompted,
        ..InspectorSummary::default()
    });
    assert_eq!(
        settle_on(&mut stubbed, prompted),
        ["Fix the build", "Now the tests"]
    );
}

#[test]
fn a_large_outline_is_shown_and_survives_a_refresh_that_omits_it() {
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    stubbed.host_mut().observe_thread(Some(thread()));
    let mut outline: Vec<_> = (1..=1024)
        .map(|position| OutlineEntry {
            id: ItemId(format!("message-{position}")),
            position,
            label: "a".repeat(16 * 1024),
            images: Vec::new(),
        })
        .collect();
    outline.push(entry(1025, "Build complete"));
    stubbed.take("GET", PATH).respond(InspectorSummary {
        revision: 0,
        outline,
        outline_revision: 1,
        ..InspectorSummary::default()
    });
    let received = |core: &Core, host: &HostId, revision| {
        core.host(host)
            .and_then(|host| host.thread_summary(&thread()))
            .is_some_and(|view| {
                view.value
                    .as_ref()
                    .is_some_and(|value| value.revision == revision)
                    && view
                        .outline
                        .last()
                        .is_some_and(|entry| entry.label == "Build complete")
            })
    };
    stubbed.settle("the entire outline is available", |core, host| {
        received(core, host, 0)
    });
    let revision = touch(&stubbed);
    let refresh = stubbed.take("GET", PATH);
    assert_eq!(refresh.query(), Some("outline=1"));
    refresh.respond(InspectorSummary {
        revision,
        outline_revision: 1,
        ..InspectorSummary::default()
    });
    stubbed.settle("the refreshed inspector keeps its outline", |core, host| {
        received(core, host, revision)
    });
}
