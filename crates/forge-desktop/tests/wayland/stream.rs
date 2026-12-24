use super::{Capture, Error, Feed, Size, Surface, packed};
use std::{io, sync::Arc};
use tokio::sync::watch;

#[test]
fn padded_rgbx_rows_convert_to_bgrx_without_copying_padding_or_reading_past_the_last_row() {
    let data = [
        1, 2, 3, 255, 4, 5, 6, 255, 88, 87, 86, 85, 7, 8, 9, 255, 10, 11, 12, 255,
    ];
    let resolution = Size::new(2, 2).expect("two rows");
    let surface = packed(&data, resolution, 12, true);
    assert_eq!(
        surface,
        [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
    );
    assert_eq!(
        packed(&data, resolution, 12, false),
        [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]
    );
}

#[test]
fn a_lost_capture_worker_cannot_leave_the_viewer_controlling_a_frozen_display() {
    let size = Size::new(1, 1).expect("one pixel");
    let (tx, feed) = watch::channel(Feed::Starting);
    let capture = Capture { node: 3, feed };
    let image = Arc::new(Surface::new(size, vec![100, 80, 60, 255]).expect("a frame"));
    tx.send_replace(Feed::Pixels(Arc::clone(&image)));
    assert!(Arc::ptr_eq(&capture.latest().expect("sharing"), &image));
    drop(tx);
    assert!(matches!(capture.latest(),Err(error) if matches!(*error,Error::Closed{node:3,..})));
}

#[test]
fn a_failed_stream_reports_the_pipewire_error_even_when_the_worker_already_exited() {
    let (tx, feed) = watch::channel(Feed::Starting);
    let capture = Capture { node: 8, feed };
    tx.send_replace(Feed::Closed(Arc::new(Error::Open {
        node: 8,
        source: io::ErrorKind::NotFound.into(),
    })));
    drop(tx);
    assert!(matches!(capture.latest(), Err(error) if matches!(*error,Error::Open{node:8,..})));
}
