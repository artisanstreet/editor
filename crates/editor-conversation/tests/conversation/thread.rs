use super::{Fetch, ThreadView};
use artisan_api::{Item, ItemId, ItemKind, ItemsPage, Phase, RunId, Status, ThreadId, WorkSpan};

#[test]
fn a_page_of_collapsed_work_stays_within_the_transcript_window() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let spans = 3_000;
    let work = (1..=spans)
        .map(|first| WorkSpan {
            run_id: Some(RunId(format!("run-{first}"))),
            first,
            last: first,
            count: 1,
            worked: true,
        })
        .collect();
    let reply = Item {
        id: ItemId("reply".into()),
        thread_id: ThreadId("thread".into()),
        position: spans + 1,
        seq: spans + 1,
        run_id: Some(RunId(format!("run-{spans}"))),
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::AssistantMessage {
            text: "Done.".into(),
            phase: Phase::Final,
        },
    };
    view.apply_page(
        Fetch::Tail,
        ItemsPage {
            items: vec![reply],
            runs: Vec::new(),
            more: true,
            work,
        },
    );
    assert!(
        view.items.len() + view.work.len() <= 160,
        "{} spans kept",
        view.work.len()
    );
    assert!(view.item(&ItemId("reply".into())).is_some());
    assert_eq!(view.work.keys().next_back(), Some(&spans));
}

#[test]
fn a_large_page_keeps_all_readable_rows_when_earlier_messages_arrive() {
    use super::Input;

    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let page = |positions: std::ops::RangeInclusive<u64>| ItemsPage {
        items: positions
            .map(|position| {
                let mut text = String::with_capacity(512 * 1024);
                text.push_str("Inspect the report");
                Item {
                    id: ItemId(format!("reply-{position}")),
                    thread_id: ThreadId("thread".into()),
                    position,
                    seq: position,
                    run_id: None,
                    parent_id: None,
                    status: Status::Done,
                    created_at: 0,
                    updated_at: 0,
                    kind: ItemKind::AssistantMessage {
                        text: text.into(),
                        phase: Phase::Final,
                    },
                }
            })
            .collect(),
        runs: Vec::new(),
        more: true,
        work: Vec::new(),
    };
    view.apply_page(Fetch::Tail, page(41..=80));
    assert!(view.can_buffer_history());
    view.handle(&Input::ScrolledAway {
        anchor: 41,
        through: 47,
    });
    view.handle(&Input::TopReached);
    view.apply_page(Fetch::Older { before: 41 }, page(1..=40));
    for position in 1..=47 {
        assert!(
            view.item(&ItemId(format!("reply-{position}"))).is_some(),
            "row {position} should remain reachable without another fetch"
        );
    }
    assert_eq!(view.window().oldest, Some(1));
    assert_eq!(view.window().gap, None);
}
