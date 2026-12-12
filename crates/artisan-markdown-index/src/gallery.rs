use super::{
    Event, IndexedEvent, IndexedLeaf, Kind, LeafContext, MarkdownIndex, Tag, TagEnd, Text, Token,
};
use artisan_api::media::{MediaKind, MediaLink};

const LIMIT: usize = 16;

fn count(leaf: &IndexedLeaf, source: &str) -> Option<usize> {
    if leaf.kind != Kind::Paragraph {
        return None;
    }
    let mut labels = 0;
    let mut images = 0;
    for event in &leaf.events {
        match &event.token {
            Token::Structural(Event::Start(
                tag @ (Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. }),
            )) => {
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
            Token::Structural(Event::End(TagEnd::Image | TagEnd::Link)) => labels -= 1,
            _ if labels != 0 => {}
            Token::Structural(
                Event::Start(Tag::Paragraph | Tag::Emphasis | Tag::Strong)
                | Event::End(TagEnd::Paragraph | TagEnd::Emphasis | TagEnd::Strong)
                | Event::SoftBreak
                | Event::HardBreak,
            ) => {}
            Token::Text(text) => {
                let content = match text {
                    Text::Range(range) => source.get(range.clone())?,
                    Text::Decoded(text) => text,
                };
                if !content.trim().is_empty() {
                    return None;
                }
            }
            Token::Structural(_) | Token::Code(_) | Token::Html(_) | Token::InlineHtml(_) => {
                return None;
            }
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
    pub(crate) fn gallery_tail(&self, kept: usize, source: &str) -> bool {
        kept.checked_sub(1)
            .and_then(|at| self.leaves.get(at))
            .and_then(|leaf| count(leaf, source))
            .is_some_and(|images| images < LIMIT)
    }

    pub(crate) fn push_paragraph(&mut self, mut leaf: IndexedLeaf, source: &str) {
        if let Some(previous) = self.leaves.last_mut()
            && let Some(gap) = source.get(previous.range.end..leaf.range.start)
            && neighbors(
                &self.contexts[previous.context],
                &self.contexts[leaf.context],
                gap,
            )
            && let Some(new) = count(&leaf, source)
            && count(previous, source).is_some_and(|old| old + new <= LIMIT)
        {
            previous
                .events
                .pop()
                .expect("invariant: a complete image paragraph has a closing event");
            previous.events.push(IndexedEvent {
                token: Token::Structural(Event::SoftBreak),
                range: previous.range.end..leaf.range.start,
            });
            previous.range.end = leaf.range.end;
            previous.events.extend(leaf.events.drain(1..));
            if self
                .items
                .last()
                .is_some_and(|item| item.first_leaf == self.leaves.len())
            {
                self.items.pop();
            }
        } else {
            self.leaves.push(leaf);
        }
    }
}
