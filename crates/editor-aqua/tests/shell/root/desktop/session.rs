use super::{Error, Pixels};
use artisan_api::desktop::{Frame, Tile};

#[test]
fn one_pixel_damage_preserves_its_neighbours_and_rejects_overflow() {
    let mut pixels = Pixels {
        width: 3,
        height: 1,
        data: vec![42; 12],
    };
    let frame = |x| {
        Frame{clipboard:None, copies:vec![],width:3,height:1,tiles:vec![Tile{x,y:0,pixels:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".into()}]}
    };
    assert!(pixels.apply(frame(1)).unwrap());
    assert_eq!(pixels.data, [42, 42, 42, 42, 0, 0, 0, 255, 42, 42, 42, 42]);
    assert!(matches!(pixels.apply(frame(u32::MAX)), Err(Error::Invalid)));
    assert!(
        !pixels
            .apply(Frame {
                clipboard: None,
                copies: vec![],
                width: 3,
                height: 1,
                tiles: vec![]
            })
            .unwrap()
    );
    assert_eq!(pixels.data, [42, 42, 42, 42, 0, 0, 0, 255, 42, 42, 42, 42]);
}

#[test]
fn scrolling_reads_from_the_prior_frame_even_when_rectangles_overlap() {
    use artisan_api::desktop::CopyRows;
    let mut pixels = Pixels {
        width: 1,
        height: 4,
        data: (0..16).collect(),
    };
    let offsets = |source, y| CopyRows {
        x: 0,
        y,
        source,
        width: 1,
        height: 2,
    };
    pixels
        .apply(Frame {
            width: 1,
            height: 4,
            clipboard: None,
            copies: vec![offsets(2, 0), offsets(0, 2)],
            tiles: vec![],
        })
        .unwrap();
    assert_eq!(
        pixels.data,
        [8, 9, 10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4, 5, 6, 7]
    );
}

#[test]
fn fast_motion_coalesces_without_dropping_a_drag_boundary() {
    use artisan_api::desktop::{Button, Input, Keyboard, Poll, Quality};
    let packet = |events| Poll {
        capture: true,
        quality: Quality::Clarity,
        keyboard: Keyboard::Familiar,
        mbps: None,
        events,
    };
    let queue = super::Queue::new(packet(Vec::new()));
    for x in 0..1000 {
        queue.push(packet(vec![Input::Move { x, y: 8 }])).unwrap();
    }
    queue
        .push(packet(vec![Input::Click {
            x: 999,
            y: 8,
            button: Button::Left,
            down: true,
        }]))
        .unwrap();
    queue
        .push(packet(vec![Input::Move { x: 1000, y: 9 }]))
        .unwrap();
    assert!(matches!(
        queue.take().events.as_slice(),
        [
            Input::Move { x: 999, .. },
            Input::Click { down: true, .. },
            Input::Move { x: 1000, .. }
        ]
    ));
}

#[test]
fn a_small_scroll_updates_only_the_affected_texture() {
    use artisan_api::desktop::CopyRows;
    let mut pixels = Pixels {
        width: 1024,
        height: 2,
        data: vec![0; 8192],
    };
    pixels.data[6144] = 255;
    let patches = pixels
        .patches(Frame {
            width: 1024,
            height: 2,
            clipboard: None,
            copies: vec![CopyRows {
                x: 512,
                y: 0,
                source: 1,
                width: 256,
                height: 1,
            }],
            tiles: vec![],
        })
        .unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].origin, (512, 0));
    assert_eq!(patches[0].pixels.data[0], 255);
    assert_eq!(patches[0].pixels.data.len(), 4096);
}

#[test]
fn settings_keep_the_session_alive_without_fetching_frames_and_resume_immediately() {
    use super::Schedule;
    use artisan_api::desktop::{Input, Keyboard, Poll, Quality};
    use std::time::Duration;
    let start = web_time::Instant::now();
    let poll = |capture, events| Poll {
        capture,
        mbps: None,
        quality: Quality::Clarity,
        keyboard: Keyboard::Familiar,
        events,
    };
    let mut schedule = Schedule::Capture(start + Duration::from_millis(10));
    let pause = schedule
        .prepare(start, poll(false, vec![Input::Reset]))
        .unwrap();
    assert!(!pause.capture);
    assert!(
        schedule
            .prepare(start + Duration::from_millis(10), poll(false, vec![]))
            .is_none()
    );
    let keep_alive = schedule.deadline();
    assert!(keep_alive > start && keep_alive < start + Duration::from_secs(15));
    let refresh = schedule.prepare(keep_alive, poll(false, vec![])).unwrap();
    assert!(!refresh.capture);
    let resume = schedule
        .prepare(keep_alive, poll(true, vec![Input::Reset]))
        .unwrap();
    assert!(resume.capture);
}
