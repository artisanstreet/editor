use super::*;

fn gated(engines: &[EngineId]) -> Vec<ModelRow> {
    engines
        .iter()
        .flat_map(|engine| [ModelRow::Engine(*engine), ModelRow::Gate(*engine)])
        .collect()
}

const VIEWPORT: f32 = 300.0;

fn spied_after_jump(rows: &[ModelRow], engine: EngineId, reduced: bool) -> Option<EngineId> {
    let layout = ListLayout::new(&ArtisanTheme::resolved(), rows);
    let max = layout.max_scroll(VIEWPORT);
    let mut scroll = ModelScroll::default();
    scroll.open(0.0);
    let mut kept = scroll.offset(0.0, max, Instant::now(), reduced);
    scroll.jump(engine, layout.anchor(rows, engine, VIEWPORT).unwrap());
    let start = Instant::now();
    for step in 0..=20 {
        kept = scroll.offset(kept, max, start + JUMP_DURATION * step / 10, reduced);
    }
    assert!(!scroll.jumping(), "the jump settles");
    scroll
        .target()
        .or_else(|| layout.spied(rows, kept, VIEWPORT))
}

#[test]
fn a_jump_to_a_middle_engine_that_cannot_reach_the_top_keeps_that_engine_selected() {
    let rows = gated(&[EngineId::Claude, EngineId::Codex, EngineId::OpenCode]);
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    let anchor = layout.anchor(&rows, EngineId::Codex, VIEWPORT).unwrap();
    assert_eq!(
        anchor,
        layout.max_scroll(VIEWPORT),
        "ChatGPT's section can only scroll as far as the end of the list"
    );
    assert_eq!(
        spied_after_jump(&rows, EngineId::Codex, false),
        Some(EngineId::Codex)
    );
    assert_eq!(
        spied_after_jump(&rows, EngineId::Codex, true),
        Some(EngineId::Codex)
    );
}

#[test]
fn scrolling_after_a_jump_hands_the_selection_back_to_the_scroll_position() {
    let rows = gated(&[EngineId::Claude, EngineId::Codex, EngineId::OpenCode]);
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    let max = layout.max_scroll(VIEWPORT);
    let mut scroll = ModelScroll::default();
    scroll.open(0.0);
    scroll.jump(
        EngineId::Codex,
        layout.anchor(&rows, EngineId::Codex, VIEWPORT).unwrap(),
    );
    let landed = scroll.offset(0.0, max, Instant::now(), true);
    assert_eq!(scroll.target(), Some(EngineId::Codex));
    scroll.offset(landed - 40.0, max, Instant::now(), true);
    assert_eq!(scroll.target(), None);
}

#[test]
fn moving_within_a_section_keeps_the_picker_and_crossing_an_engine_switches_once() {
    let rows = gated(&[EngineId::Claude, EngineId::Codex, EngineId::OpenCode]);
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    let mut scroll = ModelScroll::default();
    let now = Instant::now();
    let height = 100.0;
    let codex = layout.anchor(&rows, EngineId::Codex, height).unwrap();
    scroll.open(0.0);
    for (offset, expected) in [
        (0.0, ListUpdate::Unchanged),
        (2.0, ListUpdate::Unchanged),
        (codex, ListUpdate::EngineChanged),
        (codex, ListUpdate::Unchanged),
        (codex + 2.0, ListUpdate::Unchanged),
        (0.0, ListUpdate::EngineChanged),
    ] {
        assert_eq!(
            scroll.advance(&layout, &rows, height, offset, now, false),
            expected
        );
    }
}

#[test]
fn the_picker_finishes_its_last_jump_frame_and_yields_to_a_reader_interrupting_it() {
    let rows = gated(&[EngineId::Claude, EngineId::Codex, EngineId::OpenCode]);
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    let height = 100.0;
    let mut scroll = ModelScroll::default();
    let now = Instant::now();
    let target = layout.anchor(&rows, EngineId::OpenCode, height).unwrap();
    scroll.open(0.0);
    scroll.jump(EngineId::OpenCode, target);
    scroll.offset(0.0, layout.max_scroll(height), now, false);
    let ListUpdate::ScrollTo(middle) =
        scroll.advance(&layout, &rows, height, 0.0, now + JUMP_DURATION / 4, false)
    else {
        panic!("a jump should move the list without replacing its rows");
    };
    assert!(middle > 0.0 && middle < target);
    let mut forward = scroll;
    let reader = middle + 40.0;
    test_support::assert_near!(
        forward.offset(reader, reader + 100.0, now + JUMP_DURATION / 2, false),
        reader
    );
    assert!(!forward.jumping());
    let mut interrupted = scroll;
    let end = now + JUMP_DURATION;
    assert_eq!(
        scroll.advance(&layout, &rows, height, middle, end, false),
        ListUpdate::ScrollTo(target)
    );
    assert_eq!(
        scroll.advance(&layout, &rows, height, target, end, false),
        ListUpdate::Unchanged
    );
    assert_eq!(
        interrupted.advance(&layout, &rows, height, 0.0, end, false),
        ListUpdate::EngineChanged
    );
    assert!(!interrupted.jumping());
}

#[test]
fn a_jump_back_to_the_first_engine_does_not_leave_a_fraction_of_scroll() {
    let rows = gated(&[EngineId::Claude, EngineId::Codex, EngineId::OpenCode]);
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    let now = Instant::now();
    let mut scroll = ModelScroll::default();
    scroll.open(0.125);
    scroll.jump(EngineId::Claude, 0.0);
    assert_eq!(
        scroll.advance(&layout, &rows, 100.0, 0.125, now, false),
        ListUpdate::ScrollTo(0.0)
    );
    assert!(!scroll.jumping());
}
