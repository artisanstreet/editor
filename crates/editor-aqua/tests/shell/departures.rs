use editor_aqua::core::{HostId, Screen};
use editor_aqua::shell::departures::{Departures, Standing};
use editor_aqua::shell::lost::GRACE;
use std::time::{Duration, Instant};

fn host(id: &str) -> HostId {
    HostId(id.to_owned())
}

fn thread(on: &str) -> Screen {
    Screen::Thread {
        host: host(on),
        thread: artisan_api::ThreadId::from("thread"),
    }
}

fn new_thread(on: &str) -> Screen {
    Screen::NewThread {
        host: host(on),
        project: None,
    }
}

fn observe(departures: &mut Departures, hosts: &[(&str, Standing)], now: Instant) {
    departures.observe(
        hosts.iter().map(|(id, standing)| (host(id), *standing)),
        now,
    );
}

fn moved(departures: &mut Departures, start: Instant) {
    let hosts = [("desk", Standing::Out), ("studio", Standing::Live)];
    observe(departures, &hosts, start);
    observe(departures, &hosts, start + GRACE);
    assert_eq!(
        departures.next(&thread("desk"), false),
        Some(new_thread("studio"))
    );
}

#[test]
fn a_drop_shorter_than_the_grace_moves_nothing() {
    let start = Instant::now();
    let mut departures = Departures::default();
    let hosts = [("desk", Standing::Out), ("studio", Standing::Live)];
    observe(&mut departures, &hosts, start);
    observe(
        &mut departures,
        &hosts,
        start + GRACE.saturating_sub(Duration::from_millis(1)),
    );
    assert_eq!(departures.next(&thread("desk"), false), None);
    assert!(departures.gone().is_empty());
    let back = [("desk", Standing::Live), ("studio", Standing::Live)];
    observe(&mut departures, &back, start + GRACE);
    observe(&mut departures, &hosts, start + GRACE * 2);
    assert_eq!(
        departures.next(&thread("desk"), false),
        None,
        "a second drop starts its own grace"
    );
}

#[test]
fn the_last_computer_and_one_still_connecting_keep_their_thread() {
    let start = Instant::now();
    for hosts in [
        [("desk", Standing::Out), ("studio", Standing::Out)],
        [("desk", Standing::Waiting), ("studio", Standing::Live)],
    ] {
        let mut departures = Departures::default();
        observe(&mut departures, &hosts, start);
        observe(&mut departures, &hosts, start + GRACE * 10);
        assert_eq!(departures.next(&thread("desk"), false), None);
        assert!(departures.gone().is_empty());
    }
}

#[test]
fn losing_computers_one_by_one_still_returns_to_the_first_thread() {
    let start = Instant::now();
    let mut departures = Departures::default();
    moved(&mut departures, start);
    let hosts = [
        ("desk", Standing::Out),
        ("studio", Standing::Out),
        ("tower", Standing::Live),
    ];
    observe(&mut departures, &hosts, start + GRACE);
    observe(&mut departures, &hosts, start + GRACE * 2);
    assert_eq!(
        departures.next(&new_thread("studio"), false),
        Some(new_thread("tower"))
    );
    observe(
        &mut departures,
        &[("desk", Standing::Live), ("tower", Standing::Live)],
        start + GRACE * 3,
    );
    assert_eq!(
        departures.next(&new_thread("tower"), false),
        Some(thread("desk"))
    );
}

#[test]
fn a_returning_computer_never_pulls_the_reader_off_what_they_turned_to() {
    let start = Instant::now();
    let back = [("desk", Standing::Live), ("studio", Standing::Live)];
    for (shown, drafting) in [(thread("studio"), false), (new_thread("studio"), true)] {
        let mut departures = Departures::default();
        moved(&mut departures, start);
        observe(&mut departures, &back, start + GRACE * 2);
        assert_eq!(departures.next(&shown, drafting), None);
        assert_eq!(
            departures.next(&new_thread("studio"), false),
            None,
            "the move is forgotten once the reader settles in"
        );
    }
}
