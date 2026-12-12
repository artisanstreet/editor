use super::{DisclosureState, Row, RowKey, ThreadView, fold};
use artisan_api::{ItemId, ThreadId};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use test_support::items::{item, read_tool};

#[test]
fn a_tool_chain_reveals_rows_in_order_and_reverses_without_losing_its_height() {
    let thread = ThreadId("thread".into());
    let (mut view, _) = ThreadView::open(thread.clone());
    for (seq, id) in [(1, "a"), (2, "b")] {
        assert!(view.apply_item(item(id, thread.clone(), seq, read_tool(id)), None));
    }
    let rows = |view: &ThreadView| {
        let folded = fold::fold(view, None, None);
        fold::expanded(view, folded.rows, &folded.runs)
    };
    let first = ItemId("a".into());
    let header = RowKey::Chain(first.clone());
    let closed = rows(&view);
    let now = Instant::now();
    let mut state = DisclosureState::default();
    state.start_disclosure(&closed, &HashMap::new(), header.clone(), true, now);
    view.ui.make_mut().entry(first).or_default().chain_open = Some(true);
    let opened = state.retain_disclosure_rows(rows(&view));
    state.index_disclosure_rows(&opened);
    let heights: HashMap<_, _> = opened
        .iter()
        .filter(|(row, _)| matches!(row, Row::WorkEntry { .. }))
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
    state.start_disclosure(&opened, &heights, header, false, at(115));
    let closing = state.retain_disclosure_rows(closed);
    state.index_disclosure_rows(&closing);
    state.advance_disclosures(&closing, &heights, None, at(115), false);
    assert_eq!(before, state.disclosure_clips);
    state.advance_disclosures(&closing, &heights, None, at(120), false);
    assert!(state.disclosure_clips[&RowKey::Item(ItemId("a".into()))].height > top.height);
    state.advance_disclosures(&closing, &heights, None, at(160), false);
    assert!(state.disclosure_clips[&RowKey::Item(ItemId("a".into()))].height < top.height);
    let done = state.advance_disclosures(&closing, &heights, None, at(170), true);
    assert!(done.refold && !done.active);
    assert!(state.disclosure_clips.is_empty());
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
