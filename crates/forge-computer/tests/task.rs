use super::{
    Act, Aim, Drawn, Next, Outcome, System, Target, Whereabouts, must_keep_the_focus,
    needs_a_place, needs_foreground, order, settled,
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
    assert!(foreground(
        Drawn::Native,
        &Act::Keys(Chord::parse("Enter").expect("a key"))
    ));
    assert!(foreground(
        Drawn::Native,
        &Act::Type {
            text: "a".to_owned(),
            into: None
        }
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
        within: None,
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
        System::Windows,
        TARGET,
        Ground::Foreground,
        &Act::Scroll {
            aim: Aim::Element {
                token: "t".to_owned(),
                at: Whereabouts::Centre(Point { x: 3.0, y: 4.0 }),
                pressable: true,
            },
            within: Some("list".to_owned()),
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
    let (tool, arguments) = order(
        System::Windows,
        TARGET,
        Ground::Background,
        &Act::Keys(chord),
    );
    assert_eq!(
        (tool, &arguments["keys"]),
        ("hotkey", &json!(["ctrl", "s"]))
    );
}

#[test]
fn windows_scrolls_the_list_around_a_row_by_pages_without_the_pointer() {
    let scroll = |within: Option<&str>, amount| Act::Scroll {
        aim: Aim::Element {
            token: "row".to_owned(),
            at: Whereabouts::Centre(Point { x: 3.0, y: 4.0 }),
            pressable: true,
        },
        within: within.map(str::to_owned),
        direction: Direction::Down,
        amount,
    };
    let known = scroll(Some("list"), 5);
    assert!(!needs_foreground(System::Windows, Drawn::Native, &known));
    assert!(needs_foreground(
        System::Windows,
        Drawn::Native,
        &scroll(None, 5)
    ));
    assert_eq!(
        order(System::Windows, TARGET, Ground::Background, &known).1,
        json!({"pid":7,"window_id":1,"delivery_mode":"background","element_token":"list","direction":"down","amount":2})
    );
    assert_eq!(
        order(System::Linux, TARGET, Ground::Background, &known).1["x"],
        json!(3.0)
    );
}

#[test]
fn a_click_that_later_keys_rely_on_really_moves_the_focus() {
    let press = click(Aim::Pixel(Point { x: 1.0, y: 1.0 }), Button::Left);
    let kept = |system, next| must_keep_the_focus(system, next, &press);
    assert!(kept(System::Windows, Next::GoesToFocus));
    assert!(!kept(System::Windows, Next::Anything));
    assert!(!kept(System::Macos, Next::GoesToFocus));
    assert!(kept(System::Linux, Next::ChoosesFromIt));
}

#[test]
fn linux_leaves_only_what_an_app_presses_itself_to_the_background() {
    let front = |aim, button| needs_foreground(System::Linux, Drawn::Native, &click(aim, button));
    let element = |pressable| Aim::Element {
        token: "box".to_owned(),
        at: Whereabouts::Centre(Point { x: 3.0, y: 4.0 }),
        pressable,
    };
    assert!(!front(element(true), Button::Left));
    assert!(front(element(true), Button::Right));
    assert!(front(element(false), Button::Left));
    assert!(front(Aim::Pixel(Point { x: 3.0, y: 4.0 }), Button::Left));
}

#[test]
fn a_value_is_set_on_a_mac_without_naming_a_way_its_driver_refuses() {
    let act = Act::Set {
        token: "field".to_owned(),
        value: "New".to_owned(),
    };
    assert_eq!(
        order(System::Macos, TARGET, Ground::Background, &act).1,
        json!({"pid":7,"window_id":1,"element_token":"field","value":"New"})
    );
}

#[test]
fn repeated_right_clicks_use_the_counted_button_command() {
    for system in [System::Windows, System::Linux, System::Macos] {
        for count in 1..=3 {
            let (name, arguments) = order(
                system,
                TARGET,
                Ground::Foreground,
                &Act::Click {
                    aim: Aim::Pixel(Point { x: 3.0, y: 7.0 }),
                    button: Button::Right,
                    count,
                },
            );
            if count == 1 {
                assert_eq!(name, "right_click");
            } else {
                assert_eq!(name, "click");
                assert_eq!(arguments["button"], "right");
                assert_eq!(arguments["count"], count);
            }
        }
    }
}
