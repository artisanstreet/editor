use super::spine::Spine;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Debug)]
struct Segment {
    start: usize,
    shown: usize,
    text: Arc<str>,
}

impl Segment {
    fn text(&self) -> &str {
        self.text
            .get(..self.shown)
            .expect("invariant: a segment ends on a character boundary")
    }

    fn end(&self) -> usize {
        self.start + self.shown
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SourceText {
    segments: Spine<Segment>,
}

impl SourceText {
    pub(crate) fn len(&self) -> usize {
        self.segments.last().map_or(0, Segment::end)
    }

    fn from(&self, offset: usize) -> impl Iterator<Item = Option<&str>> {
        let first = self
            .segments
            .partition_point(|segment| segment.end() <= offset);
        (first..self.segments.len()).map(move |at| {
            let segment = self.segments.get(at)?;
            segment.text().get(offset.saturating_sub(segment.start)..)
        })
    }

    pub(crate) fn begins(&self, text: &str) -> bool {
        text.len() >= self.len()
            && self
                .segments
                .iter()
                .all(|segment| text.get(segment.start..segment.end()) == Some(segment.text()))
    }

    pub(crate) fn slice(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        let mut joined = String::new();
        let mut missing = range.end - range.start;
        for part in self.from(range.start) {
            let part = part?;
            if missing <= part.len() {
                let part = part.get(..missing)?;
                if joined.is_empty() {
                    return Some(Cow::Borrowed(part));
                }
                joined.push_str(part);
                return Some(Cow::Owned(joined));
            }
            missing -= part.len();
            joined.push_str(part);
        }
        (missing == 0).then_some(Cow::Owned(joined))
    }

    pub(crate) fn tail(&self, offset: usize, appended: &str) -> String {
        let mut tail = String::with_capacity(self.len() - offset + appended.len());
        for part in self.from(offset) {
            tail.push_str(
                part.expect("invariant: the indexed tail starts at a character boundary"),
            );
        }
        tail.push_str(appended);
        tail
    }

    pub(crate) fn line_after(&self, start: usize) -> Option<(Cow<'_, str>, usize)> {
        let mut joined = String::new();
        for part in self.from(start) {
            let part = part?;
            match part.find('\n') {
                Some(newline) => {
                    let line = part.get(..newline)?;
                    let next = start + joined.len() + newline + 1;
                    return Some((
                        if joined.is_empty() {
                            Cow::Borrowed(line)
                        } else {
                            joined.push_str(line);
                            Cow::Owned(joined)
                        },
                        next,
                    ));
                }
                None => joined.push_str(part),
            }
        }
        None
    }

    pub(crate) fn line_ended_at(&self, offset: usize) -> bool {
        offset
            .checked_sub(1)
            .and_then(|at| self.slice(at..offset))
            .is_some_and(|last| last == "\n")
    }

    pub(crate) fn replace_from(&mut self, offset: usize, text: Arc<str>) {
        let kept = self
            .segments
            .partition_point(|segment| segment.start < offset);
        self.segments.truncate(kept);
        if let Some(last) = self.segments.last()
            && last.end() > offset
        {
            let clipped = Segment {
                shown: offset - last.start,
                ..last.clone()
            };
            self.segments.truncate(kept - 1);
            self.segments.push(clipped);
        }
        if !text.is_empty() {
            self.segments.push(Segment {
                start: offset,
                shown: text.len(),
                text,
            });
        }
    }
}
