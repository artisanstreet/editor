use super::{LeafContext, MarkdownIndexError};
use artisan_markdown_index::{LeafView, MarkdownIndex, Spine};
use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

#[derive(Clone, Debug, Default)]
pub struct ShapedSource {
    command: Option<String>,
    index: MarkdownIndex,
    signatures: Spine<u64>,
}

impl ShapedSource {
    pub fn new(source: &str, command: Option<&str>) -> Result<Self, MarkdownIndexError> {
        Self {
            command: command.map(str::to_owned),
            index: MarkdownIndex::default(),
            signatures: Spine::default(),
        }
        .indexed(MarkdownIndex::build(source)?, 0)
    }

    pub fn extend(&self, source: &str, command: Option<&str>) -> Result<Self, MarkdownIndexError> {
        if self.command.as_deref() == command && self.index.begins(source) {
            self.append(crate::ui::text::slice::slice(source, self.source_bytes()..))
        } else {
            Self::new(source, command)
        }
    }

    pub fn append(&self, appended: &str) -> Result<Self, MarkdownIndexError> {
        if appended.is_empty() {
            return Ok(self.clone());
        }
        let (index, kept) = self.index.append(appended)?;
        self.indexed(index, kept)
    }

    fn indexed(&self, index: MarkdownIndex, kept: usize) -> Result<Self, MarkdownIndexError> {
        let continues = |index: &MarkdownIndex, leaf| {
            index
                .view(leaf)
                .map(|view| view.table_continues)
                .ok_or(MarkdownIndexError::MissingLeaf { leaf })
        };
        let unchanged = match kept.checked_sub(1) {
            Some(last) if continues(&self.index, last)? != continues(&index, last)? => last,
            Some(_) | None => kept,
        };
        let mut signatures = self.signatures.clone();
        signatures.truncate(unchanged);
        for leaf in signatures.len()..index.len() {
            let view = index
                .view(leaf)
                .ok_or(MarkdownIndexError::MissingLeaf { leaf })?;
            let source = index
                .source(view.leaf.source_range())
                .ok_or(MarkdownIndexError::MissingLeaf { leaf })?;
            let command = self.command.as_deref().filter(|_| leaf == 0);
            signatures.push(signature(&view, &source, command));
        }
        Ok(Self {
            command: self.command.clone(),
            index,
            signatures,
        })
    }

    #[must_use]
    pub const fn signatures(&self) -> &Spine<u64> {
        &self.signatures
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    #[must_use]
    pub fn source_bytes(&self) -> usize {
        self.index.source_bytes()
    }

    #[must_use]
    pub fn source(&self) -> Cow<'_, str> {
        self.text(0..self.source_bytes())
    }

    #[must_use]
    pub fn reads(&self, source: &str) -> bool {
        self.source_bytes() == source.len() && self.index.begins(source)
    }

    #[must_use]
    pub fn command(&self) -> Option<&str> {
        self.command.as_deref()
    }

    pub(super) fn text(&self, range: Range<usize>) -> Cow<'_, str> {
        self.index.source(range.clone()).unwrap_or_else(|| {
            unreachable!("invariant: a leaf keeps its source range {range:?} on text boundaries")
        })
    }

    pub(super) fn view(&self, leaf: usize) -> Option<LeafView<'_>> {
        self.index.view(leaf)
    }

    pub(super) fn context(&self, leaf: usize) -> Option<&LeafContext> {
        self.index.context(leaf)
    }

    pub(super) fn range(&self, leaf: usize) -> Option<Range<usize>> {
        Some(self.index.leaf(leaf)?.source_range())
    }
}

fn signature(view: &LeafView<'_>, source: &str, command: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    view.leaf.source_range().start.hash(&mut hasher);
    source.hash(&mut hasher);
    view.context.hash(&mut hasher);
    view.table_continues.hash(&mut hasher);
    command.hash(&mut hasher);
    for target in view.link_targets() {
        target.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
#[path = "../../../tests/markdown/shape.rs"]
mod tests;
