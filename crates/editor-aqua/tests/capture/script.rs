use aqua_core::Point;
use editor_aqua::capture::script::{Step, StepError, parse};
use std::path::PathBuf;

fn step_error(text: &str) -> StepError {
    let error = parse(text).expect_err("the script should be rejected");
    let source = std::error::Error::source(&error).expect("a script error names its step error");
    match source.downcast_ref::<StepError>() {
        Some(StepError::Frames { word }) => StepError::Frames { word: word.clone() },
        Some(StepError::Arguments { expected }) => StepError::Arguments { expected },
        other => panic!("unexpected step error: {other:?}"),
    }
}

#[test]
fn a_film_rolls_holds_glides_and_cuts() {
    let steps = parse("film reels/engines\nhold 24\nglide 640 705.5 42\nclick 640 705\ncut\n")
        .expect("the film script parses");
    assert_eq!(
        steps,
        vec![
            Step::Film(PathBuf::from("reels/engines")),
            Step::Hold(24),
            Step::Glide(Point::new(640.0, 705.5), 42),
            Step::Click(
                Point::new(640.0, 705.0),
                editor_aqua::capture::script::Button::Left
            ),
            Step::Cut,
        ]
    );
}

#[test]
fn frame_counts_are_whole_and_bounded() {
    for word in ["0", "1.5", "-3", "36001", "many"] {
        assert!(
            matches!(step_error(&format!("hold {word}")), StepError::Frames { word: rejected } if rejected == word),
            "hold {word} should be rejected as a frame count"
        );
    }
    assert!(matches!(
        step_error("glide 10 20 0"),
        StepError::Frames { .. }
    ));
    assert_eq!(
        parse("hold 36000").expect("the longest hold parses"),
        vec![Step::Hold(36_000)]
    );
}

#[test]
fn film_steps_need_their_arguments() {
    assert!(matches!(
        step_error("glide 10 20"),
        StepError::Arguments {
            expected: "<x> <y> <frames>"
        }
    ));
    assert!(matches!(
        step_error("hold"),
        StepError::Arguments {
            expected: "<frames>"
        }
    ));
    parse("film").unwrap_err();
}
