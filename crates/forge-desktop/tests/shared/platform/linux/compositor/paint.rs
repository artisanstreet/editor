use super::*;

fn middle(card: &Card, wanted: Choice) -> (f32, f32) {
    card.buttons()
        .into_iter()
        .find(|(choice, _)| *choice == wanted)
        .map(|(_, area)| (area.x + area.width / 2.0, area.y + area.height / 2.0))
        .unwrap()
}

#[test]
fn only_a_click_on_a_button_answers() {
    let prompt = Card::Prompt {
        name: "Ada's laptop".to_owned(),
    };
    for choice in [Choice::Allow, Choice::Decline] {
        let (x, y) = middle(&prompt, choice);
        assert_eq!(prompt.hit(x, y), Some(choice));
    }
    assert_eq!(prompt.hit(30.0, 30.0), None);
    let sharing = Card::Sharing { viewers: 2 };
    let (x, y) = middle(&sharing, Choice::Stop);
    assert_eq!(sharing.hit(x, y), Some(Choice::Stop));
    assert_eq!(sharing.hit(20.0, y), None);
}

#[test]
fn a_hostile_name_cannot_push_the_question_out_of_the_window() {
    let short = Card::Prompt {
        name: "Ada".to_owned(),
    };
    let long = Card::Prompt {
        name: "W".repeat(80),
    };
    assert!(long.size().1 <= short.size().1 + 2 * 20);
    let lines = Card::body(&"W".repeat(80));
    assert!(
        lines.iter().any(|line| line.contains("wants to see")),
        "{lines:?}"
    );
}
