use artisan_mentions::{MentionKind, image_mark, image_marks};
use std::collections::HashSet;

const FIRST: u32 = 0x0010_E000;
const COUNT: u64 = 0x1FFE;

#[must_use]
pub fn mark(key: u64) -> char {
    let offset = u32::try_from(key % COUNT).expect("invariant: a mark offset fits its range");
    char::from_u32(FIRST + offset).expect("invariant: image marks stay in a private-use plane")
}

#[must_use]
pub fn is_mark(character: char) -> bool {
    (u64::from(FIRST)..u64::from(FIRST) + COUNT).contains(&u64::from(u32::from(character)))
}

#[must_use]
pub fn marked(text: &str) -> HashSet<char> {
    text.chars()
        .filter(|character| is_mark(*character))
        .collect()
}

#[must_use]
pub fn written(text: &str, marks: &[char]) -> String {
    let mut message = String::with_capacity(text.len());
    let mut after_mark = false;
    for character in text.chars() {
        if !is_mark(character) {
            if after_mark && (character.is_alphanumeric() || matches!(character, '(' | '[')) {
                message.push(' ');
            }
            message.push(character);
            after_mark = false;
            continue;
        }
        let Some(index) = marks.iter().position(|mark| *mark == character) else {
            continue;
        };
        if after_mark
            || message
                .chars()
                .next_back()
                .is_some_and(|before| before.is_alphanumeric() || before == '!')
        {
            message.push(' ');
        }
        message.push_str(&image_mark(index));
        after_mark = true;
    }
    message
}

#[must_use]
pub fn drawn(message: &str, marks: &[Option<char>]) -> String {
    let mut text = String::with_capacity(message.len());
    let mut rest = 0;
    for found in image_marks(message, marks.len()) {
        let MentionKind::Image(index) = found.kind else {
            unreachable!("invariant: image marks only name images");
        };
        let Some(mark) = marks.get(index).copied().flatten() else {
            continue;
        };
        text.push_str(
            message
                .get(rest..found.range.start)
                .expect("invariant: image marks are ordered and start on char boundaries"),
        );
        text.push(mark);
        rest = found.range.end;
    }
    text.push_str(
        message
            .get(rest..)
            .expect("invariant: an image mark ends on a char boundary"),
    );
    text
}

#[must_use]
pub fn only_lists_images(message: &str, images: usize) -> bool {
    let listed = (0..images).map(image_mark).collect::<Vec<_>>();
    images > 0
        && message.split_whitespace().collect::<String>()
            == listed
                .iter()
                .flat_map(|mark| mark.split_whitespace())
                .collect::<String>()
}

#[cfg(test)]
#[path = "../../tests/composer/image_marks.rs"]
mod tests;
