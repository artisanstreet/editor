use crate::conversation::fold::Row;
use crate::conversation::presentation::MarkdownOwners;
use crate::conversation::view::transcript::{RowSnapshot, TranscriptObservations};
use aqua_core::Rect;
use aqua_text::document::SelectionDocumentId;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const FRAMES: u16 = 1_000;

fn divider(active: &Rc<Cell<bool>>) -> RowSnapshot {
    RowSnapshot {
        row: Row::Unread,
        version: 1,
        end: 0.0,
        item_seq: None,
        source: None,
        active: Rc::clone(active),
        revealed: true,
        preparing: false,
        reveal_ready: None,
        live: None,
        stored: None,
    }
}

#[test]
fn a_transcript_whose_frames_never_complete_keeps_one_observation_per_row() {
    let observations = TranscriptObservations::default();
    let markdown = Rc::new(RefCell::new(MarkdownOwners::new(SelectionDocumentId(1))));
    let active = Rc::new(Cell::new(true));
    for frame in 0..FRAMES {
        let (height, painted) = observations.callbacks(divider(&active), Rc::clone(&markdown));
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            w: 600.0,
            h: 20.0 + f32::from(frame),
        };
        height(bounds);
        painted(bounds);
    }

    let events = observations.drain();
    let heights: Vec<f32> = events.heights.iter().map(|seen| seen.height).collect();
    assert_eq!(
        heights,
        vec![20.0 + f32::from(FRAMES - 1)],
        "a row laid out again while hidden keeps only its latest height"
    );
    let painted: Vec<f32> = events.painted.iter().map(|seen| seen.bounds.h).collect();
    assert_eq!(
        painted,
        vec![20.0 + f32::from(FRAMES - 1)],
        "a row painted again while hidden keeps only its latest paint"
    );
}
