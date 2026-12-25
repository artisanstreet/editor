use crate::ui::text::slice::slice;
use pulldown_cmark::{CodeBlockKind, Event, Tag};
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

type Events<'a> = Vec<(Event<'a>, Range<usize>)>;

pub(super) fn stable<'a>(source: &str, mut events: Events<'a>) -> Option<Events<'a>> {
    if let Some((Event::Start(Tag::CodeBlock(kind)), _)) = events.first() {
        if let CodeBlockKind::Fenced(_) = kind {
            if !source.contains('\n') {
                return None;
            }
            if super::super::fence_language(kind)
                .is_some_and(|language| language.starts_with("artisan-") || language == "mermaid")
                && !super::super::fence_is_closed(source)
            {
                return None;
            }
        }
        return Some(events);
    }
    let line = source.trim_start();
    if matches!(line, "-" | "+" | "~" | "~~") || pending_table(line, &events) {
        return None;
    }
    if source.trim_end_matches([' ', '\t', '\r']).ends_with("\n\n") {
        return Some(events);
    }
    let end = stable_end(source, &events);
    if end == source.len() {
        return Some(events);
    }
    let end = slice(source, ..end)
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .len();
    let mut visible = false;
    events.retain_mut(|(event, range)| {
        if matches!(event, Event::Start(_) | Event::End(_)) {
            return true;
        }
        if range.start >= end {
            return false;
        }
        if range.end > end
            && let Event::Text(text) = event
        {
            *text = slice(text, ..end - range.start).to_owned().into();
            range.end = end;
        }
        visible = true;
        true
    });
    visible.then_some(events)
}

fn pending_table(source: &str, events: &Events<'_>) -> bool {
    if !source.starts_with('|')
        || events
            .iter()
            .any(|(event, _)| matches!(event, Event::Start(Tag::Table(_))))
    {
        return false;
    }
    source.split_once('\n').is_none_or(|(_, separator)| {
        separator
            .chars()
            .all(|ch| matches!(ch, ' ' | '\t' | '\r' | '|' | ':' | '-'))
    })
}

fn stable_end(source: &str, events: &Events<'_>) -> usize {
    let mut end = source.len();
    for (event, range) in events {
        let Event::Text(text) = event else { continue };
        if slice(source, range.clone()) != text.as_ref() {
            continue;
        }
        for (index, marker) in text.match_indices(['*', '_', '`', '[', '!', '\\']) {
            let at = range.start + index;
            if pending(source, at, marker) {
                return at;
            }
        }
        if range.end == source.len()
            && source.ends_with(|ch: char| ch.is_alphanumeric() || ch == '_')
            && let Some((index, space)) = source.rmatch_indices(char::is_whitespace).next()
        {
            let start = index + space.len();
            let word = slice(source, start..);
            if word.chars().count() < 48
                && word
                    .chars()
                    .all(|ch| (ch.is_alphanumeric() || ch == '_') && ch.width() == Some(1))
            {
                end = start;
            }
        }
    }
    end
}

fn pending(source: &str, at: usize, marker: &str) -> bool {
    let before = slice(source, ..at);
    if before
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count()
        % 2
        == 1
    {
        return false;
    }
    let after = slice(source, at + 1..);
    match marker {
        "`" => true,
        "\\" | "!" => after.is_empty() || (marker == "!" && after.starts_with('[')),
        "[" => after.find(']').is_none_or(|end| {
            let rest = slice(after, end + 1..);
            rest.is_empty() || rest.starts_with('(')
        }),
        "*" | "_" => {
            let rest = after.trim_start_matches(marker);
            if rest.starts_with(char::is_whitespace) {
                return false;
            }
            !before.ends_with(char::is_alphanumeric)
                || (marker == "*" && (after.is_empty() || after.starts_with('*')))
        }
        _ => unreachable!("invariant: only Markdown delimiters are inspected"),
    }
}
