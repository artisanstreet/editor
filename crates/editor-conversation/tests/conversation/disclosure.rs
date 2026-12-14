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
    assert!(done.refold && !state.active());
    assert!(state.disclosure_clips.is_empty());
}

#[test]
fn a_long_chain_reveals_at_the_same_pace_while_hidden_rows_await_measurement() {
    let thread = ThreadId("thread".into());
    let (mut view, _) = ThreadView::open(thread.clone());
    for seq in 1..=32 {
        let id = format!("file-{seq}");
        assert!(view.apply_item(item(id.clone(), thread.clone(), seq, read_tool(id)), None));
    }
    let first = ItemId::from("file-1");
    let now = Instant::now();
    let mut state = DisclosureState::default();
    let folded = fold::fold(&view, None, None);
    let closed = fold::expanded(&view, folded.rows, &folded.runs);
    state.start_disclosure(
        &closed,
        &HashMap::new(),
        RowKey::Chain(first.clone()),
        true,
        now,
    );
    view.ui
        .make_mut()
        .entry(first.clone())
        .or_default()
        .chain_open = Some(true);
    let folded = fold::fold(&view, None, None);
    let opened = state.retain_disclosure_rows(fold::expanded(&view, folded.rows, &folded.runs));
    state.index_disclosure_rows(&opened);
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
        .filter(|(row, _)| matches!(row, Row::WorkEntry { .. }))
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

#[test]
fn only_images_disclose_in_a_chain_and_closing_retains_just_the_preview() {
    use artisan_api::{ItemKind, MessageDirection, ToolKind};
    let thread = ThreadId("thread".into());
    let (mut view, _) = ThreadView::open(thread.clone());
    let tool = |tool| ItemKind::Tool {
        tool,
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    let image = ItemId::from("image");
    let peer = tool(ToolKind::AgentMessage {
        recipient: "main".into(),
        direction: MessageDirection::Report,
        text: "background detail".into(),
        target: None,
        summary: None,
    });
    for (seq, id, kind) in [
        (1, "read", read_tool("src/main.rs")),
        (2, "image", read_tool("assets/first.PNG")),
        (3, "report", peer),
        (
            4,
            "view",
            tool(ToolKind::ViewImage {
                path: "second".into(),
            }),
        ),
    ] {
        assert!(view.apply_item(item(id, thread.clone(), seq, kind), None));
        view.ui.make_mut().entry(id.into()).or_default().expanded = Some(true);
    }
    view.ui
        .make_mut()
        .entry("read".into())
        .or_default()
        .chain_open = Some(true);
    let rows = |view: &ThreadView| {
        let folded = fold::fold(view, None, None);
        fold::expanded(view, folded.rows, &folded.runs)
    };
    let opened = rows(&view);
    let previews = |rows: &[(Row, u64)]| {
        rows.iter()
            .filter_map(|(row, _)| {
                if let Row::Text { id, slot, .. } = row {
                    slot.inline_text(view.item(id)?).map(str::to_owned)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(previews(&opened), ["assets/first.PNG", "second"]);
    let key = RowKey::Text(
        image.clone(),
        fold::Slot::Text(fold::TextSection::ToolImage),
        0,
    );
    let mut state = DisclosureState::default();
    let heights = HashMap::from([(key.clone(), 200.0)]);
    let start = Instant::now();
    state.start_disclosure(&opened, &heights, RowKey::Item(image.clone()), false, start);
    view.ui.make_mut().entry(image).or_default().expanded = Some(false);
    let closed = rows(&view);
    assert_eq!(closed.len() + 1, opened.len());
    let closing = state.retain_disclosure_rows(closed);
    state.index_disclosure_rows(&closing);
    state.advance_disclosures(
        &closing,
        &heights,
        None,
        start + Duration::from_millis(150),
        false,
    );
    assert_eq!(state.disclosure_clips.len(), 1);
    let clip = state.disclosure_clips[&key];
    assert!(clip.height > 0.0 && clip.height < 200.0);
    assert!(clip.opacity > 0.0 && clip.opacity < 1.0);
}
