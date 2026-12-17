use artisan_api::{Item, ItemId, ItemKind, ItemsPage, Seq, Status, ThreadId};
use editor_aqua::conversation::thread::ThreadView;
use editor_aqua::conversation::viewport::{Effect, Fetch, Input};
use std::ops::RangeInclusive;

fn item(position: Seq, seq: u64) -> Item {
    Item {
        id: ItemId(format!("item-{position}")),
        thread_id: ThreadId("thread".into()),
        position,
        seq,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::UserMessage {
            text: "text".into(),
            images: Vec::new(),
            steer: false,
            from_agent: None,
            sender: None,
        },
    }
}

fn page(positions: RangeInclusive<Seq>, seq: u64, more: bool) -> ItemsPage {
    ItemsPage {
        items: positions.map(|position| item(position, seq)).collect(),
        runs: Vec::new(),
        more,
        work: Vec::new(),
    }
}

fn send(view: &mut ThreadView, input: &Input) -> Vec<Effect> {
    let mut effects = Vec::new();
    view.viewport.handle_with_context(input, &mut effects);
    effects
}

fn positions(view: &ThreadView) -> Vec<Seq> {
    view.items.keys().copied().collect()
}

fn history() -> ThreadView {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    view.apply_page(Fetch::Tail, page(11..=20, 1, true));
    assert_eq!(
        send(&mut view, &Input::TopReached),
        [Effect::Fetch(Fetch::Older { before: 11 })]
    );
    view.apply_page(Fetch::Older { before: 11 }, page(1..=10, 1, false));
    view
}

#[test]
fn a_refresh_keeps_older_history_and_replaces_the_tail_it_overlaps() {
    let mut view = history();
    assert_eq!(
        send(&mut view, &Input::Resume),
        [Effect::Fetch(Fetch::Refresh)]
    );

    view.apply_page(Fetch::Refresh, page(15..=22, 2, true));

    assert_eq!(positions(&view), (1..=22).collect::<Vec<_>>());
    assert_eq!(view.item(&ItemId("item-14".into())).unwrap().seq, 1);
    assert_eq!(view.item(&ItemId("item-16".into())).unwrap().seq, 2);
    assert_eq!(view.viewport.oldest, Some(1));
    assert!(view.viewport.exhausted);
}

#[test]
fn a_refresh_that_skips_past_the_parked_items_starts_over_from_the_tail() {
    let mut view = history();
    send(&mut view, &Input::Resume);

    view.apply_page(Fetch::Refresh, page(31..=40, 1, true));

    assert_eq!(positions(&view), (31..=40).collect::<Vec<_>>());
    assert_eq!(view.viewport.oldest, Some(31));
    assert!(!view.viewport.exhausted);
}

#[test]
fn a_late_refresh_never_reverts_an_item_a_live_update_already_changed() {
    let mut view = history();
    assert!(view.apply_item(item(20, 5), Some(std::time::Instant::now())));
    send(&mut view, &Input::Resume);

    view.apply_page(Fetch::Refresh, page(15..=20, 2, true));

    assert_eq!(
        view.item(&ItemId("item-20".into())).unwrap().seq,
        5,
        "the page was read before the live update and must not undo it"
    );
    assert_eq!(view.item(&ItemId("item-19".into())).unwrap().seq, 2);
}

#[test]
fn a_late_refresh_keeps_items_that_arrived_after_it_was_read() {
    let mut view = history();
    assert!(view.apply_item(item(21, 3), Some(std::time::Instant::now())));
    send(&mut view, &Input::Resume);

    view.apply_page(Fetch::Refresh, page(15..=20, 2, false));

    assert_eq!(positions(&view), (1..=21).collect::<Vec<_>>());
}

#[test]
fn the_first_page_never_reverts_an_item_a_live_update_delivered_while_it_loaded() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    assert!(view.apply_item(item(5, 9), Some(std::time::Instant::now())));

    view.apply_page(Fetch::Tail, page(1..=10, 1, false));

    assert_eq!(view.item(&ItemId("item-5".into())).unwrap().seq, 9);
    assert_eq!(positions(&view), (1..=10).collect::<Vec<_>>());
}

#[test]
fn a_live_thread_releases_old_history_and_stays_on_the_page_being_read() {
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    view.apply_page(Fetch::Tail, page(1..=40, 1, false));
    for position in 41..=4000 {
        view.apply_item(item(position, position), None);
    }
    let oldest = view.viewport.oldest.unwrap();
    assert!(!view.viewport.exhausted);
    assert!(oldest > 3800);
    assert_eq!(positions(&view), (oldest..=4000).collect::<Vec<_>>());

    for _ in 0..12 {
        let before = view.viewport.oldest.unwrap();
        send(
            &mut view,
            &Input::ScrolledAway {
                anchor: before,
                through: before + 8,
            },
        );
        send(&mut view, &Input::TopReached);
        view.apply_page(
            Fetch::Older { before },
            page(before - 40..=before - 1, 1, true),
        );
        assert_eq!(view.viewport.oldest, Some(before - 40));
        assert!(view.items.contains_key(&(before + 8)));
        assert!(view.items.len() <= 200);
    }
    let reading = positions(&view);
    let after = view.viewport.gap.unwrap();
    for position in 4001..=5000 {
        assert!(!view.apply_item(item(position, position), None));
    }
    assert_eq!(positions(&view), reading);
    assert_eq!(view.viewport.gap, Some(after));
    assert_eq!(
        send(&mut view, &Input::BottomReached),
        [Effect::Fetch(Fetch::Newer { after })]
    );
    for _ in 0..20 {
        let after = view.viewport.gap.unwrap();
        send(
            &mut view,
            &Input::ScrolledAway {
                anchor: after - 8,
                through: after,
            },
        );
        send(&mut view, &Input::BottomReached);
        view.apply_page(
            Fetch::Newer { after },
            page(after + 1..=after + 40, 1, true),
        );
        assert!(view.items.contains_key(&(after - 8)));
        assert_eq!(view.viewport.gap, Some(after + 40));
        assert!(view.items.len() <= 200);
    }
    send(
        &mut view,
        &Input::Jump(editor_aqua::conversation::viewport::Jump::Latest),
    );
    view.apply_page(Fetch::Tail, page(4961..=5000, 2, true));
    assert_eq!(positions(&view), (4961..=5000).collect::<Vec<_>>());
    assert!(view.viewport.state().is_following());
}

#[test]
fn a_reader_who_turns_around_before_a_page_arrives_keeps_the_visible_messages() {
    for earlier in [true, false] {
        let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
        view.apply_page(Fetch::Tail, page(41..=200, 1, true));
        let (request, incoming, end) = if earlier {
            send(
                &mut view,
                &Input::ScrolledAway {
                    anchor: 41,
                    through: 47,
                },
            );
            send(&mut view, &Input::TopReached);
            (Fetch::Older { before: 41 }, 1..=40, 200)
        } else {
            send(
                &mut view,
                &Input::ScrolledAway {
                    anchor: 194,
                    through: 200,
                },
            );
            send(&mut view, &Input::EvictedNewer { last: 200 });
            send(&mut view, &Input::BottomReached);
            (Fetch::Newer { after: 200 }, 201..=240, 240)
        };
        let response = page(incoming, 1, false);
        for count in [1, 8, 40, 120, 121, 159] {
            for anchor in 41..=201 - count {
                let mut reader = view.clone();
                let through = anchor + count - 1;
                send(&mut reader, &Input::ScrolledAway { anchor, through });
                reader.apply_page(request, response.clone());
                let retained = positions(&reader);
                let first = *retained.first().unwrap();
                let last = *retained.last().unwrap();
                assert!(
                    first <= anchor && through <= last,
                    "reading {anchor}..={through} after {request:?}, retained {first}..={last}"
                );
                assert!(retained.len() <= 160);
                assert!(retained.windows(2).all(|pair| pair[0] + 1 == pair[1]));
                assert!(!reader.viewport.in_flight);
                assert_eq!(reader.viewport.oldest, Some(first));
                assert_eq!(reader.viewport.gap, (last < end).then_some(last));
            }
        }
    }
}

#[test]
fn paging_through_one_large_folded_row_still_slides_the_window() {
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    view.apply_page(Fetch::Tail, page(1961..=2000, 1, true));
    for before in (1001..=1961).rev().step_by(40) {
        let through = *view.items.keys().next_back().unwrap();
        send(
            &mut view,
            &Input::ScrolledAway {
                anchor: before,
                through,
            },
        );
        send(&mut view, &Input::TopReached);
        view.apply_page(
            Fetch::Older { before },
            page(before - 40..=before - 1, 1, true),
        );
        assert_eq!(view.viewport.oldest, Some(before - 40));
        assert!(view.items.contains_key(&before));
        assert!(view.items.len() <= 160);
    }
    let after = view.viewport.gap.unwrap();
    send(&mut view, &Input::BottomReached);
    view.apply_page(
        Fetch::Newer { after },
        page(after + 1..=after + 40, 1, true),
    );
    assert!(view.items.contains_key(&after));
    assert_eq!(view.viewport.gap, Some(after + 40));
    assert!(view.items.len() <= 160);
}

#[test]
fn a_live_update_during_forward_paging_does_not_bridge_missing_history() {
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    view.apply_page(Fetch::Tail, page(1..=40, 1, true));
    send(
        &mut view,
        &Input::ScrolledAway {
            anchor: 32,
            through: 40,
        },
    );
    send(&mut view, &Input::EvictedNewer { last: 40 });
    send(&mut view, &Input::BottomReached);
    view.apply_item(item(4000, 4001), None);
    view.apply_item(item(60, 4002), None);
    view.apply_page(Fetch::Newer { after: 40 }, page(41..=80, 1, true));
    assert_eq!(positions(&view), (1..=80).collect::<Vec<_>>());
    assert_eq!(view.items[&60].seq, 4002);
    assert_eq!(view.viewport.gap, Some(80));
    send(&mut view, &Input::BottomReached);
    view.apply_item(item(101, 4003), None);
    view.apply_page(Fetch::Newer { after: 80 }, page(81..=100, 1, false));
    assert_eq!(positions(&view), (1..=101).collect::<Vec<_>>());
    assert_eq!(view.viewport.gap, None);
}

#[test]
fn an_old_tool_completion_while_opening_cannot_extend_the_tail_across_a_gap() {
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    view.apply_item(item(7, 1002), None);
    view.apply_item(item(1001, 1003), None);
    view.apply_page(Fetch::Tail, page(961..=1000, 1000, true));
    assert_eq!(positions(&view), (961..=1001).collect::<Vec<_>>());
    assert_eq!(view.viewport.oldest, Some(961));
}
