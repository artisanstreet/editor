use artisan_folders::{Reply, Request, wire};
use std::io::Cursor;

#[test]
fn interrupted_and_oversized_replies_are_never_shown_as_empty_directories() {
    let mut cut = Cursor::new(br#"{"result":"listing","folders":[]}"#);
    assert!(
        matches!(
            wire::receive::<Reply>(&mut cut),
            Err(wire::ReadError::Truncated)
        ),
        "a closed transport did not finish the frame"
    );
    let mut long = std::io::BufReader::new(std::io::repeat(b'a'));
    assert!(
        matches!(
            wire::receive::<Reply>(&mut long),
            Err(wire::ReadError::TooLarge)
        ),
        "a missing newline must not buffer an unbounded response"
    );
    let mut path = Cursor::new(b"{\"action\":\"list\",\"folder\":\"../../etc\"}\n");
    assert!(
        matches!(
            wire::receive::<Request>(&mut path),
            Err(wire::ReadError::Decode(_))
        ),
        "browsing accepts only issued numeric IDs"
    );
}
