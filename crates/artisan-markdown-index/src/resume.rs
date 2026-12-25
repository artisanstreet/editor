use super::text::SourceText;
use super::{
    BlockShape, Event, IndexedLeaf, Kind, LeafEntry, ListMark, MarkdownIndex, Marker, Tag, Token,
};
use pulldown_cmark::CodeBlockKind;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Resume {
    Start,
    After(BlockShape),
    Item { list: ListMark, marker: Marker },
    Rows { table: usize },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Point {
    pub(crate) kept: usize,
    pub(crate) boundary: usize,
    pub(crate) resume: Resume,
}

pub(crate) struct Points<'a> {
    index: &'a MarkdownIndex,
    leaves: usize,
    items: usize,
}

impl<'a> Points<'a> {
    pub(crate) fn new(index: &'a MarkdownIndex) -> Self {
        Self {
            index,
            leaves: index.leaves.len(),
            items: index.items.len(),
        }
    }

    pub(crate) fn skip_items(&mut self) {
        self.items = 0;
    }

    pub(crate) fn limit(&mut self, kept: usize) {
        self.leaves = self.leaves.min(kept);
        self.items = self.items.min(
            self.index
                .items
                .partition_point(|item| item.first_leaf <= kept),
        );
    }

    fn follows(&self, kept: usize, boundary: usize) -> bool {
        let settled = kept
            .checked_sub(1)
            .and_then(|at| self.index.leaves.get(at))
            .is_none_or(|entry| !self.index.gallery_tail(&entry.leaf));
        settled
            && self
                .index
                .leaves
                .get(kept)
                .is_none_or(|next| next.leaf.range.start >= boundary)
    }

    fn next_item(&mut self) -> Option<Point> {
        while let Some(at) = self.items.checked_sub(1) {
            let item = self.index.items.get(at)?;
            if item.list.ordinal > 0
                && item.first_leaf > 0
                && self.follows(item.first_leaf, item.line_start)
                && self.index.text.line_after(item.line_start).is_some()
            {
                return Some(Point {
                    kept: item.first_leaf,
                    boundary: item.line_start,
                    resume: Resume::Item {
                        list: item.list,
                        marker: item.marker,
                    },
                });
            }
            self.items = at;
        }
        None
    }

    fn after_leaf(&self, kept: usize) -> Option<Point> {
        let LeafEntry { leaf, context } = self.index.leaves.get(kept - 1)?;
        if !context.lists.is_empty() || context.quote_depth > 1 {
            return None;
        }
        let quoted = context.quote_depth == 1;
        let text = &self.index.text;
        let (boundary, resume) = match leaf.kind {
            Kind::TableRow { header: false } if !quoted && text.line_ended_at(leaf.range.end) => (
                leaf.range.end,
                Resume::Rows {
                    table: context.table_source?,
                },
            ),
            Kind::Code if !quoted && closed_fence(leaf, text) => (
                after_line(text, leaf.range.end)?,
                Resume::After(BlockShape::Code),
            ),
            Kind::Paragraph | Kind::Heading => {
                let boundary = if quoted {
                    after_quoted_blank_line(text, leaf.range.end)?
                } else {
                    after_blank_line(text, leaf.range.end)?
                };
                (boundary, Resume::After(shape(leaf)?))
            }
            Kind::TableRow { .. } | Kind::Code | Kind::Html => return None,
        };
        self.follows(kept, boundary).then_some(Point {
            kept,
            boundary,
            resume,
        })
    }
}

impl Iterator for Points<'_> {
    type Item = Point;

    fn next(&mut self) -> Option<Point> {
        let item = self.next_item();
        let floor = item.map_or(0, |item| item.kept);
        while self.leaves > floor {
            let kept = self.leaves;
            self.leaves -= 1;
            if let Some(point) = self.after_leaf(kept) {
                return Some(point);
            }
        }
        if item.is_some() {
            self.items -= 1;
        }
        item
    }
}

fn shape(leaf: &IndexedLeaf) -> Option<BlockShape> {
    match (leaf.kind, leaf.events.first().map(|event| &event.token)) {
        (Kind::Paragraph, _) => Some(BlockShape::Paragraph),
        (Kind::Heading, Some(Token::Structural(structure))) => {
            let Event::Start(Tag::Heading { level, .. }) = structure.as_ref() else {
                return None;
            };
            Some(BlockShape::Heading(*level as u8))
        }
        _ => None,
    }
}

fn closed_fence(leaf: &IndexedLeaf, text: &SourceText) -> bool {
    let fenced = leaf.events.first().is_some_and(|event| {
        matches!(&event.token, Token::Structural(structure)
            if matches!(structure.as_ref(), Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_)))))
    });
    if !fenced {
        return false;
    }
    let Some(source) = text.slice(leaf.range.clone()) else {
        return false;
    };
    let run = |line: &str| {
        let line = line.trim_start_matches(' ');
        let marker = line
            .chars()
            .next()
            .filter(|first| matches!(first, '`' | '~'))?;
        Some((
            marker,
            line.chars().take_while(|next| *next == marker).count(),
        ))
    };
    let Some((opening, body)) = source.split_once('\n') else {
        return false;
    };
    let last = body
        .trim_end_matches('\n')
        .rsplit('\n')
        .next()
        .unwrap_or(body);
    let closing = last.trim_end_matches([' ', '\r']);
    let indent = last.len() - last.trim_start_matches(' ').len();
    match (run(opening), run(closing)) {
        (Some((opener, wanted)), Some((closer, count))) => {
            opener == closer
                && count >= wanted
                && indent <= 3
                && closing.trim_start_matches(' ').len() == count
        }
        _ => false,
    }
}

fn blank(line: &str) -> bool {
    line.trim_matches([' ', '\t', '\r']).is_empty()
}

fn after_line(text: &SourceText, end: usize) -> Option<usize> {
    if text.line_ended_at(end) {
        return Some(end);
    }
    let (rest, next) = text.line_after(end)?;
    blank(&rest).then_some(next)
}

fn after_blank_line(text: &SourceText, end: usize) -> Option<usize> {
    let (line, next) = text.line_after(after_line(text, end)?)?;
    blank(&line).then_some(next)
}

fn quoted(line: &str) -> Option<&str> {
    let line = line.trim_end_matches('\r');
    let rest = line.trim_start_matches(' ');
    (line.len() - rest.len() <= 3)
        .then(|| rest.strip_prefix('>'))
        .flatten()
}

fn after_quoted_blank_line(text: &SourceText, end: usize) -> Option<usize> {
    let (separator, next) = text.line_after(after_line(text, end)?)?;
    let (following, _) = text.line_after(next)?;
    let empty = |line: &str| quoted(line).map(|rest| rest.trim_matches([' ', '\t']).is_empty());
    (empty(&separator)? && !empty(&following)?).then_some(next)
}
