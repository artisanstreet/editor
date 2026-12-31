use super::{ComposerQuestionnaire, QuestionnairePanel};
use artisan_api::{Collection, ItemId, Question};

fn asked(item: &str) -> (ItemId, Collection<Question>) {
    (ItemId(item.into()), Collection::Inline(Vec::new()))
}

#[test]
fn a_changed_question_list_is_not_mistaken_for_the_held_one() {
    let mut panel = QuestionnairePanel::default();
    let first = asked("first");
    let mut text = String::new();
    panel.set_questionnaires(
        vec![ComposerQuestionnaire {
            item: first.0.clone(),
            questions: first.1.clone(),
        }],
        &mut text,
    );
    let second = asked("second");
    assert!(panel.holds(std::iter::once((&first.0, &first.1))));
    assert!(!panel.holds(std::iter::once((&second.0, &second.1))));
    assert!(!panel.holds([(&first.0, &first.1), (&second.0, &second.1)].into_iter()));
    assert!(!panel.holds(std::iter::empty()));
}

fn survey(label: &str) -> Vec<ComposerQuestionnaire> {
    vec![ComposerQuestionnaire {
        item: "form".into(),
        questions: Collection::Inline(vec![Question {
            id: "question".into(),
            header: None,
            text: label.into(),
            multi_select: false,
            options: Collection::default(),
        }]),
    }]
}

#[test]
fn replacing_a_question_discards_only_its_answers_and_errors() {
    let mut panel = QuestionnairePanel::default();
    let mut text = "unfinished message".to_owned();
    panel.set_questionnaires(survey("A"), &mut text);
    text.push_str("for A");
    panel.error = Some(editor_core::Problem::new("rejected"));
    panel.set_questionnaires(survey("B"), &mut text);
    assert!(text.is_empty());
    assert!(panel.error.is_none());
    panel.set_questionnaires(Vec::new(), &mut text);
    assert_eq!(text, "unfinished message");
}

#[test]
fn an_earlier_dismissal_cannot_settle_a_replacement_with_the_same_id() {
    let mut panel = QuestionnairePanel::default();
    let mut text = "message".to_owned();
    panel.set_questionnaires(survey("A"), &mut text);
    let (item, _) = panel.dismiss(&mut text).unwrap();
    let old = panel.attempt;
    panel.set_questionnaires(survey("B"), &mut text);
    assert!(!panel.settled(&item, old, None, &mut text));
    assert_eq!(panel.active(), survey("B").first());
    panel.dismiss(&mut text).unwrap();
    assert!(!panel.settled(&item, old, None, &mut text));
    assert!(panel.settled(&item, panel.attempt, None, &mut text));
    assert_eq!(text, "message");
    panel.set_questionnaires(survey("C"), &mut text);
    assert_eq!(panel.active(), survey("C").first());
}
