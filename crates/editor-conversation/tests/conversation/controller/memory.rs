use super::reset_tests::{finish_tail, fixture_at};
use super::*;
use editor_core::Clock;

#[test]
fn a_parked_thread_counts_its_streaming_text() {
    let (_directory, _listener, mut core, mut conversation) = fixture_at(Clock::system());
    finish_tail(&mut conversation, &mut core);
    let mut view = conversation.view.take().unwrap();
    let streamed = "token ".repeat(512 * 1024);
    view.live.make_mut().insert(
        artisan_api::LiveTarget::Text {
            item_id: ItemId("current".into()),
        },
        thread::LiveText {
            epoch: 1,
            text: Arc::new(ropey::Rope::from_str(&streamed)),
        },
    );
    let parked = ParkedThread {
        view,
        projections: std::mem::take(&mut conversation.projections),
        row_heights: std::mem::take(&mut conversation.row_heights),
        _hold: None,
    };
    assert!(parked.bytes() >= streamed.len(), "{}", parked.bytes());
}
