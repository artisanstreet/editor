use super::{Order, WAITING_LIMIT, queue};
use artisan_api::desktop::shared::{
    At, Button, ButtonChange, ControlCommand, DisplayId, Event, Modifiers,
};
use std::num::NonZeroU8;

fn at(x: u32) -> At {
    At {
        display: DisplayId::stable("one"),
        x,
        y: 8,
    }
}

const fn moved(at: At) -> Order {
    Order::Input(Event::Move { at })
}

fn pressed(at: At) -> Order {
    Order::Input(Event::Button {
        at,
        button: Button::Left,
        change: ButtonChange::Down {
            clicks: NonZeroU8::MIN,
        },
        modifiers: Modifiers::NONE,
    })
}

#[test]
fn fast_motion_keeps_only_its_latest_point_on_each_side_of_a_press() {
    let mut orders = Vec::new();
    for x in 0..1000 {
        queue(&mut orders, moved(at(x)));
    }
    queue(&mut orders, pressed(at(999)));
    queue(&mut orders, moved(at(1000)));
    queue(&mut orders, moved(at(1001)));
    assert_eq!(orders, [moved(at(999)), pressed(at(999)), moved(at(1001))]);
}

#[test]
fn input_that_cannot_be_sent_is_released_instead_of_replayed_late() {
    let mut orders = Vec::new();
    queue(&mut orders, Order::Control(ControlCommand::Request));
    for x in 0..u32::try_from(WAITING_LIMIT).expect("a small limit") {
        queue(&mut orders, pressed(at(x)));
    }
    assert_eq!(
        orders,
        [
            Order::Control(ControlCommand::Request),
            Order::Input(Event::ReleaseAll)
        ]
    );
}
