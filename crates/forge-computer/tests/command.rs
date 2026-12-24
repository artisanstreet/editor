use super::{Button, Call, Command, Request, Spot, Step};
use crate::screen::Point;
use serde_json::{Value, json};

fn parse(tool: &str, arguments: Value) -> Result<Command, String> {
    match Call::parse(tool, arguments)
        .map_err(|refused| refused.to_string())?
        .request
    {
        Request::Run(command) => Ok(command),
        Request::Handoff { message } => panic!("expected a command, got a handoff: {message}"),
    }
}

fn act(steps: &Value) -> Result<(Vec<Step>, bool), String> {
    match parse("act", json!({"window":"w3","steps":steps}))? {
        Command::Act { steps, picture, .. } => Ok((steps, picture)),
        other @ (Command::Windows { .. }
        | Command::Find { .. }
        | Command::Open { .. }
        | Command::Name { .. }
        | Command::Look { .. }
        | Command::Screen { .. }
        | Command::Clipboard(_)) => panic!("expected steps, got {other:?}"),
    }
}

#[test]
fn a_batch_reads_refs_and_points() {
    let (steps, picture) = act(&json!([
        {"do":"click","on":"e12"},
        {"do":"click","on":{"x":4,"y":5.5},"button":"right"}
    ]))
    .expect("two clicks");
    let Step::Click {
        on: second,
        button: Button::Right,
        count: 1,
    } = &steps[1]
    else {
        panic!("expected a right click, got {:?}", steps[1]);
    };
    assert_eq!(*second, Spot::At(Point { x: 4.0, y: 5.5 }));
    assert!(matches!(
        steps[0],
        Step::Click {
            on: Spot::Ref(_),
            ..
        }
    ));
    assert!(picture, "a step by coordinates returns a picture");
    let (_, picture) = act(&json!([{"do":"click","on":"e12"}])).expect("one click");
    assert!(!picture, "a step by ref needs no picture");
}

#[test]
fn one_bad_step_refuses_the_whole_batch() {
    for bad in [
        json!({"do":"keys","keys":"ctrl+nonsense"}),
        json!({"do":"click","on":"e1","count":9}),
        json!({"do":"wait"}),
        json!({"do":"wait","gone":true,"ms":5}),
        json!({"do":"type","text":""}),
        json!({"do":"menu","path":[]}),
    ] {
        let refused =
            act(&json!([{"do":"click","on":"e1"}, bad])).expect_err("a bad step is refused");
        assert!(
            refused.contains("step 2") && refused.contains("Nothing ran"),
            "{bad}: {refused}"
        );
    }
}

#[test]
fn mistyped_ids_say_where_ids_come_from() {
    let window = parse("look", json!({"window":"3"})).expect_err("not a window");
    assert!(window.contains("come from windows or open"), "{window}");
    act(&json!([{"do":"set","on":"Save","value":"x"}])).expect_err("a name is not a ref");
    act(&json!([{"do":"click","on":"e1","colour":"red"}])).expect_err("no such option");
}

#[test]
fn an_area_always_returns_a_picture_and_host_is_separate() {
    let call = Call::parse(
        "look",
        json!({"window":"w1","host":" Studio ","screenshot":false,"area":{"x":0,"y":0,"width":9,"height":9}}),
    )
    .expect("a look");
    assert_eq!(call.host.as_deref(), Some("Studio"));
    assert!(matches!(
        call.request,
        Request::Run(Command::Look { picture: true, .. })
    ));
    Call::parse("windows", json!({"host":7})).expect_err("a host is a name");
}

#[test]
fn a_command_survives_the_trip_to_another_computer() {
    let command = parse(
        "act",
        json!({"window":"w3","steps":[
            {"do":"drag","from":"e1","to":{"x":1,"y":2}},
            {"do":"wait","text":"Saved"},
            {"do":"scroll","on":"e2","direction":"down"}
        ]}),
    )
    .expect("steps");
    let sent = serde_json::to_string(&command).expect("encodes");
    assert_eq!(
        serde_json::from_str::<Command>(&sent).expect("decodes"),
        command
    );
}
