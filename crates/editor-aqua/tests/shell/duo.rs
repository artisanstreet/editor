#![expect(
    clippy::disallowed_types,
    reason = "the safe area comes from the platform, not from a spacing token"
)]

use aqua_protocol::{Band, BarEdge, Bend, ControlBar, Fold, Posture, ViewInsets};
use editor_aqua::frame::control_bar::{Control, ListPage, fitting, selected};
use editor_aqua::frame::sidebar::{Event, Sidebar};
use editor_aqua::frame::view::SHEET_PADDING;
use editor_aqua::shell::duo::{
    Clearance, Duo, OverlayInsets, entry_insets, overlay_insets, workspace_insets,
};
use editor_aqua::shell::layout::{SettingsSpace, Size, settings_layout};
use editor_aqua::ui::form::Form;
use std::time::Instant;
use test_support::assert_near;

const OPEN: Size = Size {
    width: 951.0,
    height: 669.0,
};
const UPRIGHT: Size = Size {
    width: 669.0,
    height: 951.0,
};
const CLOSED: Size = Size {
    width: 466.0,
    height: 678.0,
};
const SIDEWAYS: Size = Size {
    width: 678.0,
    height: 466.0,
};
const FOLD: Band = Band {
    start: 455.5,
    end: 495.5,
};

fn bar(edge: BarEdge, start: f64, end: f64) -> ControlBar {
    ControlBar {
        edge,
        width: 84.0,
        clear: Band { start, end },
    }
}

fn safe(left: f64, top: f64, right: f64) -> ViewInsets {
    ViewInsets {
        left,
        top,
        right,
        bottom: 34.0,
        ..ViewInsets::NONE
    }
}

fn open(bend: Bend) -> Duo {
    Duo::of(
        Posture {
            bar: Some(bar(BarEdge::Right, 124.0, 635.0)),
            fold: Some(Fold::Upright(FOLD, bend)),
        },
        safe(0.0, 0.0, 84.0),
    )
    .expect("an open Duo is a Duo")
}

fn upright(bend: Bend) -> Duo {
    Duo::of(
        Posture {
            bar: None,
            fold: Some(Fold::Level(FOLD, bend)),
        },
        safe(0.0, 82.0, 0.0),
    )
    .expect("an open Duo held upright is a Duo")
}

fn closed() -> Duo {
    Duo::of(
        Posture {
            bar: Some(bar(BarEdge::Right, 174.0, 644.0)),
            fold: None,
        },
        safe(0.0, 0.0, 84.0),
    )
    .expect("a closed Duo is a Duo")
}

fn page(left: f32, top: f32, right: f32) -> aqua_core::Insets {
    aqua_core::Insets {
        left,
        top,
        right,
        bottom: 34.0,
    }
}

#[test]
fn phones_without_a_fold_keep_the_phone_layout() {
    assert_eq!(Duo::of(Posture::PLAIN, safe(0.0, 47.0, 0.0)), None);
}

#[test]
fn bending_the_open_phone_puts_the_list_and_the_page_on_either_side_of_the_fold() {
    let now = Instant::now();
    let width = OPEN.width - 84.0;
    let window = Size { width, ..OPEN };
    let mut sidebar = Sidebar::default();
    sidebar.fit(window, Some(open(Bend::Flat)), now, false);
    assert_near!(sidebar.width(now), 320.0);
    assert_near!(
        sidebar.sheet_width(width, now),
        width - 320.0 - SHEET_PADDING
    );
    sidebar.fit(window, Some(open(Bend::Bent)), now, false);
    let sheet_start = width - SHEET_PADDING - sidebar.sheet_width(width, now);
    assert_near!(sheet_start, 495.5);
    assert!(sidebar.width(now) - SHEET_PADDING <= 455.5);
    sidebar.fit(window, Some(open(Bend::Flat)), now, false);
    assert_near!(sidebar.width(now), 320.0);
}

#[test]
fn the_list_stays_beside_the_page_when_open_and_becomes_a_page_when_closed() {
    let now = Instant::now();
    let mut sidebar = Sidebar::default();
    sidebar.fit(OPEN, Some(open(Bend::Flat)), now, true);
    (sidebar.emit())(Event::Toggle);
    sidebar.take_events(now, true);
    assert_eq!(sidebar.list_page(), ListPage::Docked);
    assert!(sidebar.open());
    let outer = Size {
        width: CLOSED.width - 84.0,
        ..CLOSED
    };
    sidebar.fit(outer, Some(closed()), now, true);
    assert_eq!(sidebar.list_page(), ListPage::Hidden);
    (sidebar.emit())(Event::Toggle);
    sidebar.take_events(now, true);
    assert_eq!(sidebar.list_page(), ListPage::Shown);
    assert_near!(sidebar.width(now), outer.width);
}

#[test]
fn a_keyboard_does_not_turn_the_closed_phone_sideways() {
    let above_keyboard = Size {
        width: CLOSED.width - 84.0,
        height: 360.0,
    };
    assert_eq!(
        closed().page_form(above_keyboard, above_keyboard.width),
        Form::Narrow
    );
    let sideways = Size {
        width: SIDEWAYS.width - 84.0,
        ..SIDEWAYS
    };
    assert_eq!(closed().page_form(sideways, sideways.width), Form::Short);
}

#[test]
fn menus_and_dialogs_open_on_one_side_of_the_fold() {
    let book = overlay_insets(page(0.0, 0.0, 84.0), OPEN, Some(open(Bend::Bent)));
    assert_near!(book.resting.left, 495.5);
    let left = book.beside.expect("the list keeps its own side");
    assert_near!(OPEN.width - left.right, 455.5);
    let resting = page(0.0, 82.0, 0.0);
    let tall = overlay_insets(resting, UPRIGHT, Some(upright(Bend::Bent)));
    assert_near!(tall.resting.top, 495.5);
    assert_near!(tall.resting.bottom, 34.0);
    let upper = tall.beside.expect("the upper half keeps its own menus");
    assert_near!(UPRIGHT.height - upper.bottom, 455.5);
    assert_eq!(
        overlay_insets(resting, UPRIGHT, Some(upright(Bend::Flat))),
        OverlayInsets::whole(resting)
    );
}

#[test]
fn a_keyboard_over_the_lower_half_keeps_every_menu_in_the_upper_one() {
    let keyboard = aqua_core::Insets {
        bottom: 380.0,
        ..page(0.0, 82.0, 0.0)
    };
    let above = overlay_insets(keyboard, UPRIGHT, Some(upright(Bend::Bent)));
    assert_near!(above.resting.top, 82.0);
    assert_near!(UPRIGHT.height - above.resting.bottom, 455.5);
    assert_eq!(above.beside, None);
}

#[test]
fn the_new_thread_box_rests_on_one_side_of_a_level_fold() {
    let duo = upright(Bend::Bent);
    let resting = duo.stage_clearance(917.0);
    assert!(resting.above > 0.0);
    assert_near!(resting.below, 0.0);
    let typing = duo.stage_clearance(571.0);
    assert_near!(typing.above, 0.0);
    assert!(typing.below > 0.0);
    assert_eq!(
        upright(Bend::Flat).stage_clearance(917.0),
        Clearance::default()
    );
    assert_eq!(
        open(Bend::Bent).stage_clearance(635.0),
        Clearance::default()
    );
}

#[test]
fn sign_in_centres_on_the_screen_and_moves_off_a_bent_fold() {
    let flat = entry_insets(page(0.0, 0.0, 84.0), OPEN, open(Bend::Flat));
    assert_near!(flat.left, flat.right);
    let bent = entry_insets(page(0.0, 0.0, 84.0), OPEN, open(Bend::Bent));
    assert_near!(OPEN.width - bent.right, 455.5);
    let outer = entry_insets(page(0.0, 0.0, 84.0), CLOSED, closed());
    assert_near!(outer.left, outer.right);
    assert_near!(outer.top, 174.0);
}

#[test]
fn the_upright_list_uses_the_space_beside_the_clock() {
    let safe = page(0.0, 82.0, 0.0);
    assert_near!(workspace_insets(safe, Some(upright(Bend::Flat))).top, 0.0);
    assert_near!(workspace_insets(safe, None).top, 82.0);
}

#[test]
fn the_control_bar_keeps_its_actions_when_the_keyboard_leaves_no_room() {
    let (actions, destinations) = fitting(closed(), 470.0);
    assert_eq!(actions, [Control::Threads, Control::New]);
    assert_eq!(
        destinations,
        [
            Control::Marketplace,
            Control::Computers,
            Control::Usage,
            Control::Settings,
        ]
    );
    let (actions, destinations) = fitting(closed(), 190.0);
    assert_eq!(actions, [Control::Threads, Control::New]);
    assert!(destinations.is_empty());
}

#[test]
fn the_control_bar_marks_the_thread_list_over_the_page_behind_it() {
    use editor_aqua::core::Screen;
    let lit = |list| {
        [Control::Threads, Control::Usage].map(|control| selected(control, &Screen::Usage, list))
    };
    assert_eq!(lit(ListPage::Hidden), [false, true]);
    assert_eq!(lit(ListPage::Docked), [false, true]);
    assert_eq!(lit(ListPage::Shown), [true, false]);
    let settings = Screen::Settings(editor_aqua::core::SettingsPage::General);
    assert!(selected(Control::Settings, &settings, ListPage::Shown));
    assert!(!selected(Control::Threads, &settings, ListPage::Shown));
}

#[test]
fn settings_split_at_the_fold_and_set_the_page_for_the_half_it_gets() {
    let window = Size {
        width: OPEN.width - 84.0,
        height: OPEN.height - 34.0,
    };
    let bent = settings_layout(SettingsSpace {
        window,
        fold: open(Bend::Bent).upright_fold(),
    });
    let left = (window.width - bent.size.width) / 2.0;
    assert_near!(left + bent.navigation_width, 455.5);
    assert_near!(left + bent.navigation_width + bent.fold_gap, 495.5);
    assert_eq!(bent.page_form(Form::Desktop), Form::Narrow);
    let flat = settings_layout(SettingsSpace {
        window,
        fold: open(Bend::Flat).upright_fold(),
    });
    assert_near!(flat.fold_gap, 0.0);
    assert_eq!(flat.page_form(Form::Desktop), Form::Desktop);
}

#[test]
fn the_thread_list_is_fully_opaque_at_every_width_the_phone_gives_it() {
    let now = Instant::now();
    let mut sidebar = Sidebar::default();
    for (window, duo) in [
        (OPEN, open(Bend::Flat)),
        (OPEN, open(Bend::Bent)),
        (UPRIGHT, upright(Bend::Flat)),
        (CLOSED, closed()),
    ] {
        sidebar.fit(window, Some(duo), now, true);
        assert_near!(sidebar.blend(now), 1.0);
    }
}

#[test]
fn sign_in_turns_wide_and_short_in_the_lower_half_of_a_bent_phone() {
    let lower = entry_insets(page(0.0, 82.0, 0.0), UPRIGHT, upright(Bend::Bent));
    let half = Size {
        width: UPRIGHT.width,
        height: UPRIGHT.height - lower.top - lower.bottom,
    };
    assert_eq!(upright(Bend::Bent).entry_form(half), Form::Short);
    assert_eq!(upright(Bend::Flat).entry_form(UPRIGHT), Form::Desktop);
    let sideways = Size {
        width: SIDEWAYS.width - 84.0,
        ..SIDEWAYS
    };
    assert_eq!(closed().entry_form(sideways), Form::Short);
}
