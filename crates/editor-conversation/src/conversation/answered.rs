use artisan_api::{Collection, Item, ItemKind, Question, QuestionAnswer};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Given(String),
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Answered {
    Text,
    Replies(Vec<Reply>),
}

#[must_use]
pub(super) fn answered(item: &Item) -> Option<Answered> {
    let ItemKind::Question {
        questions,
        answers,
        answer_text,
        ..
    } = &item.kind
    else {
        return None;
    };
    if answer_text.is_some() {
        return Some(Answered::Text);
    }
    let (Collection::Inline(questions), Some(Collection::Inline(answers))) = (questions, answers)
    else {
        return None;
    };
    if questions.len() != answers.len() {
        return None;
    }
    let replies = questions
        .iter()
        .zip(answers)
        .map(|(question, answer)| reply(question, answer.as_ref()))
        .collect::<Option<Vec<_>>>()?;
    replies
        .iter()
        .any(|reply| matches!(reply, Reply::Given(_)))
        .then_some(Answered::Replies(replies))
}

fn reply(question: &Question, answer: Option<&QuestionAnswer>) -> Option<Reply> {
    match answer {
        None => Some(Reply::Skipped),
        Some(QuestionAnswer::Text { text }) => Some(Reply::Given(text.trim().to_owned())),
        Some(QuestionAnswer::Choices {
            ids: Collection::Inline(ids),
        }) => {
            let options = question.options.inline()?;
            ids.iter()
                .map(|id| {
                    options
                        .iter()
                        .find(|option| &option.id == id)
                        .map(|option| option.label.as_str())
                })
                .collect::<Option<Vec<_>>>()
                .map(|labels| Reply::Given(labels.join(", ")))
        }
        Some(QuestionAnswer::Choices {
            ids: Collection::Stored(_),
        }) => None,
    }
}
