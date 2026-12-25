use super::{Beat, Ground, OutOfReach, beats};
use crate::{
    command::{Button, Direction},
    keys::Chord,
    screen::{Area, Point},
    task::{Act, Aim, Whereabouts},
};
use artisan_api::desktop::shared::{
    At, ButtonChange, Display, DisplayId, Displays, Event, Extent, KeyChange, Position, Rotation,
    Scale, Wheel,
};

fn display(name: &str, x: i32, (width, height): (u32, u32), percent: u16) -> Display {
    Display {
        id: DisplayId::stable(name),
        name: name.to_owned(),
        position: Position { x, y: 0 },
        pixels: Extent { width, height },
        scale: Scale::try_from(percent).expect("a scale"),
        rotation: Rotation::Upright,
    }
}

fn desk() -> Displays {
    let left = display("left", 0, (1280, 800), 100);
    let right = display("right", 1280, (2560, 1440), 133);
    Displays::new(left.id, vec![left, right]).expect("two displays")
}

const fn window(x: f64) -> Area {
    Area {
        x,
        y: 100.0,
        width: 400.0,
        height: 300.0,
    }
}

fn plan(act: &Act, window: Area, picture: (f64, f64)) -> Result<Vec<Beat>, OutOfReach> {
    beats(
        act,
        &Ground {
            window,
            picture,
            above: &[],
            displays: &desk(),
        },
    )
}

const fn click(x: f64, y: f64, count: u8) -> Act {
    Act::Click {
        aim: Aim::Pixel(Point { x, y }),
        button: Button::Left,
        count,
    }
}

fn first_place(beats: &[Beat]) -> At {
    beats
        .iter()
        .flat_map(|beat| &beat.events)
        .find_map(|event| {
            if let Event::Button { at, .. } = event {
                Some(*at)
            } else {
                None
            }
        })
        .expect("a click presses a button")
}

fn events(beats: Vec<Beat>) -> Vec<Event> {
    beats.into_iter().flat_map(|beat| beat.events).collect()
}

fn told(act: &Act) -> Vec<String> {
    events(plan(act, window(0.0), (400.0, 300.0)).unwrap())
        .into_iter()
        .map(|event| {
            if let Event::Key { key, change, .. } = event {
                let way = if change == KeyChange::Down { "+" } else { "-" };
                format!("{way}{:x}", key.usage())
            } else if let Event::Text(text) = event {
                text.as_str().to_owned()
            } else {
                panic!("typing is made of keys and text, not {event:?}")
            }
        })
        .collect()
}

#[test]
fn a_place_in_an_enlarged_picture_lands_on_the_right_pixel_of_a_scaled_display() {
    let at = first_place(&plan(&click(400.0, 300.0, 1), window(1400.0), (800.0, 600.0)).unwrap());
    assert_eq!(at.display, DisplayId::stable("right"));
    assert_eq!((at.x, at.y), (426, 333));
}

#[test]
fn a_place_outside_every_display_is_refused() {
    let reach = plan(&click(10.0, 10.0, 1), window(-900.0), (400.0, 300.0));
    assert_eq!(reach, Err(OutOfReach::OffScreen));
}

#[test]
fn an_element_without_a_place_is_refused() {
    let act = Act::Click {
        aim: Aim::Element {
            token: "t".to_owned(),
            at: Whereabouts::Unknown,
            pressable: true,
        },
        button: Button::Left,
        count: 1,
    };
    assert_eq!(
        plan(&act, window(0.0), (400.0, 300.0)),
        Err(OutOfReach::NoPlace)
    );
}

#[test]
fn a_double_click_counts_its_presses() {
    let pressed: Vec<u8> = events(plan(&click(5.0, 5.0, 2), window(0.0), (400.0, 300.0)).unwrap())
        .into_iter()
        .filter_map(|event| {
            if let Event::Button {
                change: ButtonChange::Down { clicks },
                ..
            } = event
            {
                Some(clicks.get())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(pressed, [1, 2]);
}

#[test]
fn a_shortcut_types_its_letter_while_the_modifiers_are_held() {
    let act = Act::Keys(Chord::parse("ctrl+shift+a").expect("a chord"));
    assert_eq!(told(&act), ["+e0", "+e1", "a", "-e1", "-e0"]);
}

#[test]
fn line_breaks_and_tabs_become_keys_between_the_text() {
    let act = Act::Type {
        text: "one\r\ntwo\tthree".to_owned(),
        into: None,
    };
    assert_eq!(
        told(&act),
        ["one", "+28", "-28", "two", "+2b", "-2b", "three"]
    );
}

#[test]
fn a_drag_holds_the_button_from_start_to_end() {
    let act = Act::Drag {
        from: Point { x: 0.0, y: 10.0 },
        to: Point { x: 100.0, y: 10.0 },
    };
    let told = events(plan(&act, window(0.0), (400.0, 300.0)).unwrap());
    let place = |event: &Event| {
        if let Event::Move { at } | Event::Button { at, .. } = event {
            at.x
        } else {
            panic!("a drag only moves and presses, not {event:?}")
        }
    };
    let along: Vec<u32> = told.iter().map(place).collect();
    assert!(along.is_sorted());
    assert_eq!((along.first(), along.last()), (Some(&0), Some(&100)));
    assert!(matches!(told[1], Event::Button { .. }));
    assert!(matches!(told.last(), Some(Event::Button { .. })));
}

#[test]
fn scrolling_down_turns_the_wheel_once_per_step() {
    let act = Act::Scroll {
        aim: Aim::Pixel(Point { x: 5.0, y: 5.0 }),
        within: None,
        direction: Direction::Down,
        amount: 3,
    };
    let turned: Vec<Wheel> = events(plan(&act, window(0.0), (400.0, 300.0)).unwrap())
        .into_iter()
        .filter_map(|event| {
            if let Event::Wheel { by, .. } = event {
                Some(by)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(turned, [Wheel::Notches120 { x: 0, y: 120 }; 3]);
}

#[test]
fn a_place_under_a_window_that_stays_on_top_is_never_clicked() {
    let on_top = Area {
        x: 100.0,
        y: 100.0,
        width: 50.0,
        height: 50.0,
    };
    let beats = |x| {
        beats(
            &click(x, 20.0, 1),
            &Ground {
                window: window(100.0),
                picture: (400.0, 300.0),
                above: &[on_top],
                displays: &desk(),
            },
        )
    };
    assert_eq!(beats(20.0), Err(OutOfReach::Covered));
    beats(80.0).expect("a place beside the other window");
}
