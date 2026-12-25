use super::build::{BuiltLeaf, Parsed};
use super::window::Window;
use super::{
    Event, IndexedEvent, IndexedLeaf, Kind, LeafContext, MarkdownIndex, Tag, TagEnd, Text, Token,
};
use artisan_api::media::{MediaKind, MediaLink};
use std::borrow::Cow;
use std::ops::Range;

const LIMIT: usize = 16;

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "pulldown-cmark's events: only image labels and plain formatting keep a gallery"
)]
fn count<'a>(
    leaf: &IndexedLeaf,
    source: impl Fn(Range<usize>) -> Option<Cow<'a, str>>,
) -> Option<usize> {
    if leaf.kind != Kind::Paragraph {
        return None;
    }
    let mut labels = 0;
    let mut images = 0;
    for event in &leaf.events {
        let structure = match &event.token {
            Token::Structural(structure) => structure.as_ref(),
            Token::Text(text) if labels == 0 => {
                let blank = match text {
                    Text::Range(range) => source(range.clone())?.trim().is_empty(),
                    Text::Decoded(text) => text.trim().is_empty(),
                };
                if !blank {
                    return None;
                }
                continue;
            }
            Token::Code(_) | Token::Html(_) | Token::InlineHtml(_) if labels == 0 => return None,
            Token::Text(_) | Token::Code(_) | Token::Html(_) | Token::InlineHtml(_) => continue,
        };
        match structure {
            Event::Start(tag @ (Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. })) => {
                if labels == 0 {
                    let media = if matches!(tag, Tag::Image { .. }) {
                        MediaLink::image(dest_url)
                    } else {
                        MediaLink::parse(dest_url)
                    }?;
                    if media.kind != MediaKind::Image {
                        return None;
                    }
                    images += 1;
                    if images > LIMIT {
                        return None;
                    }
                }
                labels += 1;
            }
            Event::End(TagEnd::Image | TagEnd::Link) => labels -= 1,
            _ if labels != 0 => {}
            Event::Start(Tag::Paragraph | Tag::Emphasis | Tag::Strong)
            | Event::End(TagEnd::Paragraph | TagEnd::Emphasis | TagEnd::Strong)
            | Event::SoftBreak
            | Event::HardBreak => {}
            _ => return None,
        }
    }
    (images > 0).then_some(images)
}

fn neighbors(left: &LeafContext, right: &LeafContext, gap: &str) -> bool {
    if left.quote_depth != 0 || right.quote_depth != 0 {
        return false;
    }
    match (left.lists.as_slice(), right.lists.as_slice()) {
        ([], []) => gap.trim().is_empty(),
        ([a], [b]) => {
            a == b
                && a.first
                && a.task.is_none()
                && a.number.is_none()
                && matches!(gap.trim(), "-" | "*" | "+")
        }
        _ => false,
    }
}

impl MarkdownIndex {
    pub(crate) fn gallery_tail(&self, leaf: &IndexedLeaf) -> bool {
        count(leaf, |range| self.text.slice(range)).is_some_and(|images| images < LIMIT)
    }
}

impl Parsed {
    pub(crate) fn push_paragraph(&mut self, mut next: BuiltLeaf, window: Window<'_>) {
        let source = |range: Range<usize>| window.get(range).map(Cow::Borrowed);
        if let Some(previous) = self.leaves.last_mut()
            && let Some(gap) = window.get(previous.leaf.range.end..next.leaf.range.start)
            && neighbors(&previous.context, &next.context, gap)
            && let Some(new) = count(&next.leaf, source)
            && count(&previous.leaf, source).is_some_and(|old| old + new <= LIMIT)
        {
            let previous = &mut previous.leaf;
            previous
                .events
                .pop()
                .expect("invariant: a complete image paragraph has a closing event");
            previous.events.push(IndexedEvent {
                token: Token::structural(Event::SoftBreak),
                range: previous.range.end..next.leaf.range.start,
            });
            previous.range.end = next.leaf.range.end;
            previous.events.extend(next.leaf.events.drain(1..));
            if self
                .items
                .last()
                .is_some_and(|item| item.first_leaf == self.leaves.len())
            {
                self.items.pop();
            }
        } else {
            self.leaves.push(next);
        }
    }
}
