use super::*;
use artisan_api::QuestionOption;

fn question(text: &str, multi_select: bool, labels: &[&str]) -> Question {
    Question {
        id: text.to_owned(),
        header: None,
        text: text.into(),
        multi_select,
        options: labels
            .iter()
            .enumerate()
            .map(|(index, label)| QuestionOption {
                id: format!("option-{index}"),
                label: (*label).to_owned(),
                description: None,
            })
            .collect::<Vec<_>>()
            .into(),
    }
}

fn asked() -> AgentQuestion {
    AgentQuestion {
        id: ItemId::from("question"),
        blocking: true,
        questions: vec![
            question("Who opens the PR?", false, &["You", "The other agent"]),
            question("Which targets?", true, &["Linux", "Windows", "macOS"]),
            question("Anything else?", false, &[]),
        ],
    }
}

fn choices(ids: &[&str]) -> Option<QuestionAnswer> {
    Some(QuestionAnswer::Choices {
        ids: ids
            .iter()
            .map(|id| (*id).to_owned())
            .collect::<Vec<_>>()
            .into(),
    })
}

#[test]
fn labels_become_choices_and_other_words_stay_text() {
    let answers = chosen_answers(
        &asked(),
        vec![
            Some(GivenAnswer::One(" the other agent ".into())),
            Some(GivenAnswer::Several(vec!["Linux".into(), "macOS".into()])),
            Some(GivenAnswer::One("Keep it small".into())),
        ],
    )
    .unwrap();
    assert_eq!(
        answers,
        [
            choices(&["option-1"]),
            choices(&["option-0", "option-2"]),
            Some(QuestionAnswer::Text {
                text: "Keep it small".into()
            }),
        ]
    );
}

#[test]
fn an_answer_that_does_not_fit_the_question_is_refused_with_the_reason() {
    let refusal = |given| chosen_answers(&asked(), given).unwrap_err().to_string();
    assert!(refusal(vec![None]).contains("3 parts"));
    assert!(
        refusal(vec![
            None,
            Some(GivenAnswer::Several(vec!["BSD".into()])),
            None
        ])
        .contains("BSD")
    );
    assert!(
        refusal(vec![
            Some(GivenAnswer::Several(vec![
                "You".into(),
                "The other agent".into()
            ])),
            None,
            None
        ])
        .contains("multiple")
    );
}
