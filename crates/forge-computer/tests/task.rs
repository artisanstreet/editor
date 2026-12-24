use super::{
    Act, Aim, Drawn, Outcome, System, Target, Whereabouts, needs_a_place, needs_foreground, order,
    settled,
};
use crate::{
    command::{Button, Direction},
    driver::Answer,
    keys::Chord,
    screen::Point,
};
use forge_desktop::shared::{Effect, Ground, TaskFailure};
use serde_json::{Value, json};

const TARGET: Target = Target {
    process: 7,
    window: 1,
    drawn: Drawn::Native,
};

fn failed(code: &str) -> Answer {
    Answer::Failed {
        code: Some(code.to_owned()),
        text: "why".to_owned(),
        data: Value::Null,
    }
}

const fn click(aim: Aim, button: Button) -> Act {
    Act::Click {
        aim,
        button,
        count: 1,
    }
}

#[test]
fn windows_input_that_moves_the_real_pointer_counts_as_foreground() {
    let pixel = || Aim::Pixel(Point { x: 1.0, y: 1.0 });
    let named = || Aim::Element {
        token: "t".to_owned(),
        at: Whereabouts::Unknown,
        pressable: true,
    };
    let foreground = |drawn, act: &Act| needs_foreground(System::Windows, drawn, act);
    assert!(foreground(Drawn::Native, &click(named(), Button::Right)));
    assert!(foreground(Drawn::Web, &click(pixel(), Button::Left)));
    assert!(foreground(
        Drawn::Native,
        &Act::Menu(vec!["File".to_owned()])
    ));
    assert!(!foreground(Drawn::Native, &click(pixel(), Button::Left)));
    assert!(!foreground(Drawn::Web, &click(named(), Button::Left)));
}

#[test]
fn input_that_arrived_before_the_focus_came_back_late_does_not_stop_the_steps() {
    assert_eq!(
        settled(failed("sent_without_handback"), Ground::Foreground),
        Ok((
            Effect::Unconfirmed,
            Outcome::Done {
                data: Value::Null,
                picture: None
            }
        ))
    );
}

#[test]
fn an_element_at_a_false_place_can_be_pressed_but_not_pointed_at() {
    let named = |pressable| Aim::Element {
        token: "t".to_owned(),
        at: Whereabouts::Misreported,
        pressable,
    };
    assert!(!needs_a_place(&click(named(true), Button::Left)));
    assert!(needs_a_place(&click(named(false), Button::Left)));
    assert!(needs_a_place(&click(named(true), Button::Right)));
    assert!(needs_a_place(&Act::Scroll {
        aim: named(true),
        direction: Direction::Down,
        amount: 3,
    }));
}

#[test]
fn a_background_refusal_asks_for_the_foreground_only_once() {
    assert_eq!(
        settled(failed("background_unavailable"), Ground::Background),
        Err(TaskFailure::NeedsForeground)
    );
    assert_eq!(
        settled(failed("background_unavailable"), Ground::Foreground),
        Ok((Effect::Unconfirmed, Outcome::Refused("why".to_owned())))
    );
}

#[test]
fn failures_keep_the_difference_that_decides_a_retry() {
    for (code, outcome) in [
        ("stale_element_token", Outcome::Stale),
        ("type_text_incomplete", Outcome::Incomplete),
        ("security_prompt_protected", Outcome::Protected),
        ("other", Outcome::Refused("why".to_owned())),
    ] {
        assert_eq!(
            settled(failed(code), Ground::Background),
            Ok((Effect::Unconfirmed, outcome)),
            "{code}"
        );
    }
}

#[test]
fn an_action_is_confirmed_only_when_the_app_confirmed_it() {
    let done = |data: Value| {
        settled(
            Answer::Done {
                data,
                picture: None,
            },
            Ground::Background,
        )
        .expect("done")
        .0
    };
    assert_eq!(done(json!({"effect":"confirmed"})), Effect::Confirmed);
    assert_eq!(done(json!({"effect":"sent"})), Effect::Unconfirmed);
    assert_eq!(done(json!({})), Effect::Unconfirmed);
}

#[test]
fn scrolling_at_an_element_uses_its_middle_and_chords_go_together() {
    let (tool, arguments) = order(
        TARGET,
        Ground::Foreground,
        &Act::Scroll {
            aim: Aim::Element {
                token: "t".to_owned(),
                at: Whereabouts::Centre(Point { x: 3.0, y: 4.0 }),
                pressable: true,
            },
            direction: Direction::Down,
            amount: 5,
        },
    );
    assert_eq!(tool, "scroll");
    assert_eq!(
        arguments,
        json!({"pid":7,"window_id":1,"delivery_mode":"foreground","x":3.0,"y":4.0,"direction":"down","amount":5})
    );
    let chord = Chord::parse("ctrl+s").expect("a chord");
    let (tool, arguments) = order(TARGET, Ground::Background, &Act::Keys(chord));
    assert_eq!(
        (tool, &arguments["keys"]),
        ("hotkey", &json!(["ctrl", "s"]))
    );
}
