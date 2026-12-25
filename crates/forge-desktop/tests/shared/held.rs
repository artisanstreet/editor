use super::{Held, Step};
use crate::shared::Action;
use artisan_api::desktop::shared::{
    At, Button, ButtonChange, DisplayId, Event, KeyChange, Modifiers, PhysicalKey,
};
use std::num::NonZeroU8;

fn key(usage: u16) -> PhysicalKey {
    PhysicalKey::try_from(usage).expect("a keyboard key")
}

fn press(usage: u16, change: KeyChange, modifiers: Modifiers) -> Event {
    Event::Key {
        key: key(usage),
        change,
        modifiers,
    }
}

fn keys(steps: Vec<Step>) -> Vec<(u16, KeyChange)> {
    steps
        .into_iter()
        .filter_map(|step| match step {
            Step::Act(Action::Key { key, change }) => Some((key.usage(), change)),
            Step::Act(_) | Step::SecureAttention => None,
        })
        .collect()
}

#[test]
fn control_click_holds_control_around_the_click_and_lets_it_go_with_the_next_plain_key() {
    let mut held = Held::default();
    let at = At {
        display: DisplayId::stable("one"),
        x: 4,
        y: 5,
    };
    let click = |change| Event::Button {
        at,
        button: Button::Left,
        change,
        modifiers: Modifiers::CONTROL,
    };
    let down = held.follow(click(ButtonChange::Down {
        clicks: NonZeroU8::MIN,
    }));
    assert!(matches!(
        down.as_slice(),
        [
            Step::Act(Action::Key {
                change: KeyChange::Down,
                ..
            }),
            Step::Act(Action::Button { .. })
        ]
    ));
    assert!(keys(held.follow(click(ButtonChange::Up))).is_empty());
    assert_eq!(
        keys(held.follow(press(0x04, KeyChange::Down, Modifiers::NONE))),
        [(0xe0, KeyChange::Up), (0x04, KeyChange::Down)]
    );
}

#[test]
fn a_modifier_the_viewer_really_holds_is_not_pressed_twice_or_released_early() {
    let mut held = Held::default();
    assert_eq!(
        keys(held.follow(press(0xe5, KeyChange::Down, Modifiers::SHIFT))),
        [(0xe5, KeyChange::Down)]
    );
    assert_eq!(
        keys(held.follow(press(0x04, KeyChange::Down, Modifiers::SHIFT))),
        [(0x04, KeyChange::Down)]
    );
    assert_eq!(
        keys(held.follow(press(0x04, KeyChange::Up, Modifiers::SHIFT))),
        [(0x04, KeyChange::Up)]
    );
    let released: Vec<_> = held.release().into_iter().map(Step::Act).collect();
    assert_eq!(keys(released), [(0xe5, KeyChange::Up)]);
    assert!(held.is_empty());
}

#[test]
fn a_repeated_key_is_released_once() {
    let mut held = Held::default();
    held.follow(press(0x04, KeyChange::Down, Modifiers::NONE));
    assert_eq!(
        keys(held.follow(press(0x04, KeyChange::Down, Modifiers::NONE))),
        [(0x04, KeyChange::Repeat)]
    );
    held.follow(press(0x04, KeyChange::Up, Modifiers::NONE));
    assert!(keys(held.follow(press(0x04, KeyChange::Up, Modifiers::NONE))).is_empty());
}
