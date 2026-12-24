use super::{DisclosureState, Row, RowKey, Shared, ThreadView, Turn, fold};
use artisan_api::{Item, ItemId, ItemKind, RunId, ThreadId};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use test_support::items::item;

fn step(id: &str, seq: u64) -> Item {
    Item {
        run_id: Some(RunId("run".into())),
        ..item(
            id,
            "thread",
            seq,
            ItemKind::AssistantMessage {
                text: id.into(),
                phase: artisan_api::Phase::Commentary,
            },
        )
    }
}

fn arrange(
    state: &mut DisclosureState,
    view: &ThreadView,
    heights: &HashMap<RowKey, f32>,
    now: Instant,
) -> Vec<(Row, u64)> {
    let folded = fold::fold(view, None, None);
    let sections = fold::sections(&folded.rows, &state.runs());
    let expanded = fold::expanded(view, folded.rows, &folded.runs);
    state.arrange(expanded, &sections, heights, now)
}

fn toggle(state: &mut DisclosureState, shown: &[(Row, u64)], open: bool, at: Instant) {
    state.toggle(
        Shared::new(shown.to_vec()),
        RunId("run".into()),
        if open { Turn::Open } else { Turn::Close },
        at,
    );
}

fn rows(view: &ThreadView) -> Vec<(Row, u64)> {
    let folded = fold::fold(view, None, None);
    fold::expanded(view, folded.rows, &folded.runs)
}

fn set_open(view: &mut ThreadView, open: bool) {
    view.work_open.make_mut().insert(RunId("run".into()), open);
}

#[test]
fn work_reveals_rows_in_order_and_reverses_without_losing_its_height() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    for (seq, id) in [(1, "a"), (2, "b")] {
        assert!(view.apply_item(step(id, seq), None));
    }
    set_open(&mut view, false);
    let closed = rows(&view);
    let now = Instant::now();
    let mut state = DisclosureState::default();
    toggle(&mut state, &closed, true, now);
    set_open(&mut view, true);
    let opened = arrange(&mut state, &view, &HashMap::new(), now);
    let heights: HashMap<_, _> = opened
        .iter()
        .filter(|(row, _)| row.member().is_some())
        .map(|(row, _)| (row.key(), 40.0))
        .collect();
    assert_eq!(heights.len(), 2);
    let at = |ms| now + Duration::from_millis(ms);
    state.advance_disclosures(&opened, &heights, None, at(115), false);
    let before = state.disclosure_clips.clone();
    let top = before[&RowKey::Item(ItemId("a".into()))];
    let bottom = before[&RowKey::Item(ItemId("b".into()))];
    assert!(top.height > 0.0 && top.height < 40.0);
    assert!(top.opacity > bottom.opacity);
    test_support::assert_near!(bottom.height, 0.0);
    toggle(&mut state, &opened, false, at(115));
    set_open(&mut view, false);
    let closing = arrange(&mut state, &view, &heights, at(115));
    state.advance_disclosures(&closing, &heights, None, at(115), false);
    assert_eq!(before, state.disclosure_clips);
    state.advance_disclosures(&closing, &heights, None, at(120), false);
    assert!(state.disclosure_clips[&RowKey::Item(ItemId("a".into()))].height > top.height);
    state.advance_disclosures(&closing, &heights, None, at(160), false);
    assert!(state.disclosure_clips[&RowKey::Item(ItemId("a".into()))].height < top.height);
    let done = state.advance_disclosures(&closing, &heights, None, at(170), true);
    assert!(done.refold && !state.active());
    assert!(state.disclosure_clips.is_empty());
}

#[test]
fn long_work_reveals_at_the_same_pace_while_hidden_rows_await_measurement() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    for seq in 1..=32 {
        assert!(view.apply_item(step(&format!("file-{seq}"), seq), None));
    }
    set_open(&mut view, false);
    let first = ItemId::from("file-1");
    let now = Instant::now();
    let mut state = DisclosureState::default();
    toggle(&mut state, &rows(&view), true, now);
    set_open(&mut view, true);
    let opened = arrange(&mut state, &view, &HashMap::new(), now);
    state.advance_disclosures(&opened, &HashMap::new(), None, now, false);
    let last = &opened.last().unwrap().0;
    let last_row = state.row_disclosure(last);
    assert!(
        last_row.hidden && last_row.clip.is_none(),
        "the end of the list should not be laid out on the opening frame"
    );
    let heights = HashMap::from([(RowKey::Item(first), 40.0)]);
    let halfway = now + Duration::from_millis(115);
    state.advance_disclosures(&opened, &heights, None, halfway, false);
    let visible = |state: &DisclosureState| {
        state
            .disclosure_clips
            .values()
            .map(|clip| clip.height)
            .sum::<f32>()
    };
    let partial = visible(&state);
    assert!(partial > 40.0 && state.row_disclosure(last).clip.is_none());
    let heights = opened
        .iter()
        .filter(|(row, _)| row.member().is_some())
        .map(|(row, _)| (row.key(), 40.0))
        .collect();
    state.advance_disclosures(&opened, &heights, None, halfway, false);
    test_support::assert_near!(visible(&state), partial);
    state.advance_disclosures(&opened, &heights, None, now + Duration::from_secs(1), false);
    test_support::assert_near!(state.row_disclosure(last).clip.unwrap().height, 40.0);
}

#[test]
fn rapid_toggles_keep_position_and_momentum_even_between_painted_frames() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut motion = super::Expansion::new(true, 0.0, start);
    for ms in [130, 155, 215, 289, 327, 469] {
        let before = motion.fraction(at(ms));
        let incoming = before - motion.fraction(at(ms - 1));
        motion = motion.retarget(!motion.open, at(ms));
        test_support::assert_near!(motion.fraction(at(ms)), before);
        let outgoing = motion.fraction(at(ms + 1)) - before;
        assert!((outgoing - incoming).abs() < 0.001);
    }
    assert!(motion.sample(at(900)).is_none());
    test_support::assert_near!(motion.fraction(at(900)), 1.0);
}
