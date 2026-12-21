use artisan_mentions::{MentionKind, image_mark, image_marks};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Position {
    pub(crate) byte: usize,
    order: usize,
}

pub(crate) fn pending(text: &str, marks: &[char]) -> HashMap<char, Vec<Position>> {
    let mut positions = HashMap::<char, Vec<Position>>::new();
    write_marks(text, marks, |mark, position| {
        positions.entry(mark).or_default().push(position);
    });
    positions
}

#[must_use]
pub fn written(text: &str, marks: &[char]) -> String {
    write_marks(text, marks, |_, _| {})
}

fn separate_before(before: char) -> bool {
    before.is_alphanumeric() || before == '!'
}

fn separate_after(after: char) -> bool {
    after.is_alphanumeric() || matches!(after, '(' | '[')
}

pub(crate) fn insert(message: &mut String, at: usize, index: usize) -> usize {
    let (before, after) = message.split_at(at);
    let mut token = image_mark(index);
    if before
        .chars()
        .next_back()
        .is_some_and(|c| separate_before(c) || c == ']')
    {
        token.insert(0, ' ');
    }
    if after.chars().next().is_some_and(separate_after) {
        token.push(' ');
    }
    message.insert_str(at, &token);
    token.len()
}

fn write_marks(text: &str, marks: &[char], mut missing: impl FnMut(char, Position)) -> String {
    let mut message = String::with_capacity(text.len());
    let mut after_mark = false;
    for (order, character) in text.char_indices() {
        if !is_mark(character) {
            if after_mark && separate_after(character) {
                message.push(' ');
            }
            message.push(character);
            after_mark = false;
            continue;
        }
        let Some(index) = marks.iter().position(|mark| *mark == character) else {
            missing(
                character,
                Position {
                    byte: message.len(),
                    order,
                },
            );
            continue;
        };
        if after_mark || message.chars().next_back().is_some_and(separate_before) {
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

pub(crate) fn additions(current: &str, restored: &str, adopted: &[char]) -> Vec<(usize, String)> {
    let mut existing = current.char_indices().peekable();
    let mut added = Vec::<(usize, String)>::new();
    for character in restored.chars() {
        while existing
            .peek()
            .is_some_and(|(_, mark)| is_mark(*mark) && !restored.contains(*mark))
        {
            existing.next();
        }
        if existing.next_if(|(_, old)| *old == character).is_some() {
            continue;
        }
        if character != ' ' && !adopted.contains(&character) {
            return Vec::new();
        }
        let at = existing.peek().map_or(current.len(), |(byte, _)| *byte);
        match added.last_mut() {
            Some((previous, text)) if *previous == at => text.push(character),
            Some(_) | None => added.push((at, character.to_string())),
        }
    }
    added.retain(|(_, text)| text.contains(is_mark));
    added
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
