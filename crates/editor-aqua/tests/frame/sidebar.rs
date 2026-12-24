use editor_aqua::frame::sidebar::{Event, Sidebar};
use editor_aqua::shell::layout::Size;
use editor_aqua::ui::form::Form;
use std::time::Instant;

fn desktop(width: f32) -> Size {
    Size {
        width,
        height: 900.0,
    }
}

#[test]
fn narrow_windows_force_collapse_and_restore_the_preferred_open_state() {
    use editor_aqua::frame::sidebar::{COLLAPSED_WIDTH, OPEN_WIDTH};
    let mut sidebar = Sidebar::default();
    let now = Instant::now();
    sidebar.fit(desktop(1200.0), None, now, true);
    assert!(sidebar.open());
    sidebar.fit(desktop(900.0), None, now, true);
    assert!(!sidebar.open());
    test_support::assert_near!(sidebar.width(now), COLLAPSED_WIDTH);
    (sidebar.emit())(Event::Toggle);
    sidebar.take_events(now, true);
    assert!(!sidebar.open());
    sidebar.fit(desktop(980.0), None, now, true);
    assert!(!sidebar.open());
    sidebar.fit(desktop(1000.0), None, now, true);
    assert!(sidebar.open());
    test_support::assert_near!(sidebar.width(now), OPEN_WIDTH);
    (sidebar.emit())(Event::Toggle);
    sidebar.take_events(now, true);
    sidebar.fit(desktop(720.0), None, now, true);
    sidebar.fit(desktop(1200.0), None, now, true);
    assert!(!sidebar.open());
    test_support::assert_near!(sidebar.width(now), COLLAPSED_WIDTH);
}

#[test]
fn responsive_collapse_keeps_room_for_the_thread_during_interrupted_motion() {
    use editor_aqua::frame::sidebar::{COLLAPSED_WIDTH, OPEN_WIDTH, RESIZE};
    use std::time::Duration;
    let mut sidebar = Sidebar::default();
    let now = Instant::now();
    sidebar.fit(desktop(720.0), None, now, false);
    assert!(!sidebar.open());
    assert!(sidebar.animating());
    assert!(720.0 - sidebar.width(now) - 12.0 >= 600.0);
    let halfway = now + RESIZE.duration / 2;
    let interrupted_width = sidebar.width(halfway);
    sidebar.fit(desktop(1200.0), None, halfway, false);
    assert!(sidebar.open());
    test_support::assert_near!(sidebar.width(halfway), interrupted_width);
    sidebar.fit(
        desktop(720.0),
        None,
        halfway + Duration::from_millis(10),
        false,
    );
    assert!(!sidebar.open());
    assert!(720.0 - sidebar.width(halfway) - 12.0 >= 600.0);
    let settled = now + Duration::from_secs(2);
    sidebar.tick(settled, false);
    test_support::assert_near!(sidebar.width(settled), COLLAPSED_WIDTH);
    sidebar.fit(desktop(1200.0), None, settled, true);
    test_support::assert_near!(sidebar.width(settled), OPEN_WIDTH);
    assert!(!sidebar.animating());
    sidebar.fit(desktop(720.0), None, settled, false);
    sidebar.fit(desktop(720.0), None, settled, true);
    test_support::assert_near!(sidebar.width(settled), COLLAPSED_WIDTH);
    assert!(!sidebar.animating());
}

const PORTRAIT: Size = Size {
    width: 390.0,
    height: 664.0,
};
const LANDSCAPE: Size = Size {
    width: 750.0,
    height: 340.0,
};

#[test]
fn a_phone_sheet_fills_the_window_and_the_sidebar_slides_over_it() {
    let mut sidebar = Sidebar::default();
    let now = Instant::now();
    for (window, form) in [(PORTRAIT, Form::Narrow), (LANDSCAPE, Form::Short)] {
        sidebar.fit(window, None, now, true);
        assert_eq!(sidebar.form(), form);
        assert!(sidebar.sheet_width(window.width, now) > window.width - 16.0);
        assert!(sidebar.width(now) < window.width);
        assert_eq!(sidebar.drawer(now), Some(0.0));
        (sidebar.emit())(Event::Toggle);
        sidebar.take_events(now, true);
        assert_eq!(sidebar.drawer(now), Some(1.0));
        (sidebar.emit())(Event::Drawer(false));
        sidebar.take_events(now, true);
        assert_eq!(sidebar.drawer(now), Some(0.0));
    }
}

#[test]
fn opening_commands_from_the_account_menu_retracts_the_drawer_after_a_theme_change() {
    use editor_aqua::frame::menu::{Event as MenuEvent, Spot};
    for size in [PORTRAIT, LANDSCAPE] {
        let mut sidebar = Sidebar::default();
        let now = Instant::now();
        sidebar.fit(size, None, now, true);
        let emit = sidebar.emit();
        emit(Event::Toggle);
        emit(Event::Account(MenuEvent::Pick(Spot::Trigger)));
        emit(Event::Account(MenuEvent::Pick(Spot::Theme)));
        sidebar.take_events(now, true);
        assert_eq!(sidebar.drawer(now), Some(1.0));
        emit(Event::Account(MenuEvent::Pick(Spot::Commands)));
        sidebar.take_events(now, true);
        assert_eq!(sidebar.drawer(now), Some(0.0));
    }
}

#[test]
fn tilting_the_phone_keeps_an_open_drawer_and_a_desktop_window_drops_it() {
    let mut sidebar = Sidebar::default();
    let now = Instant::now();
    sidebar.fit(PORTRAIT, None, now, true);
    (sidebar.emit())(Event::Drawer(true));
    sidebar.take_events(now, true);
    sidebar.fit(LANDSCAPE, None, now, true);
    assert_eq!(sidebar.drawer(now), Some(1.0));
    sidebar.fit(desktop(1200.0), None, now, true);
    assert_eq!(sidebar.drawer(now), None);
    assert!(sidebar.open());
    sidebar.fit(PORTRAIT, None, now, true);
    assert_eq!(sidebar.drawer(now), Some(0.0));
}
