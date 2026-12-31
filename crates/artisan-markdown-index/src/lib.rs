use std::ops::Range;
use std::sync::{Arc, LazyLock};

use pulldown_cmark::{Alignment, TagEnd};
pub use pulldown_cmark::{Event, Tag};

use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum TableAlignment {
    Unset,
    Left,
    Center,
    Right,
}
impl From<Alignment> for TableAlignment {
    fn from(a: Alignment) -> Self {
        match a {
            Alignment::None => Self::Unset,
            Alignment::Left => Self::Left,
            Alignment::Center => Self::Center,
            Alignment::Right => Self::Right,
        }
    }
}
pub const PARSE_OPTIONS: pulldown_cmark::Options =
    pulldown_cmark::Options::ENABLE_TASKLISTS.union(pulldown_cmark::Options::ENABLE_TABLES);

mod build;
mod definitions;
mod gallery;
mod resume;
mod spine;
mod text;
mod window;

use definitions::Definition;
use resume::{Point, Points, Resume};
pub use spine::Spine;
use std::borrow::Cow;
use text::SourceText;
use window::{Prelude, Window};

#[derive(Debug, thiserror::Error)]
pub enum BuildIndexError {
    #[error("Markdown nesting exceeds 96 tags")]
    NestingTooDeep,
}

#[derive(Debug, thiserror::Error)]
pub enum ReplayLeafError {
    #[error(
        "the fetched Markdown source at {fetched_start} ({fetched_bytes} bytes) does not cover leaf {leaf:?}"
    )]
    IncompleteRange {
        leaf: Range<usize>,
        fetched_start: usize,
        fetched_bytes: usize,
    },
    #[error("the Markdown token {token:?} in leaf {leaf:?} is text stored as structure")]
    TextStoredAsStructure {
        leaf: Range<usize>,
        token: Range<usize>,
    },
    #[error("the Markdown token {token:?} lies outside its leaf {leaf:?}")]
    TokenOutsideLeaf {
        leaf: Range<usize>,
        token: Range<usize>,
    },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ListLevel {
    pub source_start: usize,
    pub number: Option<u64>,
    pub task: Option<bool>,
    pub first: bool,
}

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct LeafContext {
    pub lists: Vec<ListLevel>,
    pub quote_depth: usize,
    pub table_alignments: Vec<TableAlignment>,
    pub table_source: Option<usize>,
    pub spacing: Vec<LeafSpacing>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum BlockShape {
    Paragraph,
    Heading(u8),
    Code,
    Html,
    List,
    Table,
}
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum LeafSpacing {
    Sibling {
        previous: Option<BlockShape>,
        current: BlockShape,
        in_item: bool,
    },
    Item,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
enum Kind {
    Paragraph,
    Heading,
    Code,
    Html,
    TableRow { header: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Text {
    Range(Range<usize>),
    Decoded(Arc<str>),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Token {
    Structural(#[serde(with = "event_serde")] Arc<Event<'static>>),
    Text(Text),
    Code(Text),
    Html(Text),
    InlineHtml(Text),
}
impl Token {
    fn structural(event: Event<'_>) -> Self {
        static COMMON: LazyLock<Vec<Arc<Event<'static>>>> = LazyLock::new(|| {
            [
                Event::Start(Tag::Paragraph),
                Event::End(TagEnd::Paragraph),
                Event::SoftBreak,
                Event::HardBreak,
                Event::Start(Tag::Strong),
                Event::End(TagEnd::Strong),
                Event::Start(Tag::Emphasis),
                Event::End(TagEnd::Emphasis),
                Event::Start(Tag::TableCell),
                Event::End(TagEnd::TableCell),
                Event::Start(Tag::TableRow),
                Event::End(TagEnd::TableRow),
                Event::Start(Tag::TableHead),
                Event::End(TagEnd::TableHead),
                Event::End(TagEnd::Link),
                Event::End(TagEnd::Image),
                Event::End(TagEnd::CodeBlock),
                Event::End(TagEnd::HtmlBlock),
            ]
            .map(Arc::new)
            .to_vec()
        });
        Self::Structural(
            COMMON
                .iter()
                .find(|common| ***common == event)
                .map_or_else(|| Arc::new(event.into_static()), Arc::clone),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexedEvent {
    token: Token,
    range: Range<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexedLeaf {
    range: Range<usize>,
    context: usize,
    kind: Kind,
    events: Vec<IndexedEvent>,
}
impl IndexedLeaf {
    pub fn source_range(&self) -> Range<usize> {
        self.range.clone()
    }
}

#[derive(Clone, Debug)]
struct LeafEntry {
    leaf: Arc<IndexedLeaf>,
    context: Arc<LeafContext>,
}

#[derive(Clone, Debug, Default)]
pub struct MarkdownIndex {
    text: SourceText,
    leaves: Spine<LeafEntry>,
    items: Spine<ItemStart>,
    lists: Spine<ListShape>,
    definitions: Arc<[Definition]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListMark {
    start: Option<u64>,
    source_start: usize,
    ordinal: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marker {
    indent: usize,
    delimiter: u8,
}

#[derive(Clone, Copy, Debug)]
struct ItemStart {
    line_start: usize,
    first_leaf: usize,
    list: ListMark,
    marker: Marker,
}

#[derive(Clone, Copy, Debug)]
struct ListShape {
    source_start: usize,
    loose: Option<bool>,
}

const ITEM_ATTEMPTS: usize = 2;

struct Rebuilt {
    point: Point,
    parsed: build::Parsed,
    tail: Arc<str>,
}

enum Attempt {
    Rebuilt(Rebuilt),
    Unsuitable,
    Affects { leaf: usize },
}

impl MarkdownIndex {
    pub fn build(source: &str) -> Result<Self, BuildIndexError> {
        let parsed = build::build_from(Window::whole(source), Resume::Start, &[])?
            .expect("invariant: a build from the start resumes no container");
        Ok(Self::default().merged(Rebuilt {
            point: Point {
                kept: 0,
                boundary: 0,
                resume: Resume::Start,
            },
            parsed,
            tail: Arc::from(source),
        }))
    }

    pub fn visit_records<E>(
        source: &str,
        mut write: impl FnMut(LeafRecord) -> Result<(), E>,
        invalid: impl FnOnce(BuildIndexError) -> E,
    ) -> Result<(), E> {
        build::visit_records(source, &mut write, invalid)
    }

    pub fn append(&self, appended: &str) -> Result<(Self, usize), BuildIndexError> {
        if appended.is_empty() {
            return Ok((self.clone(), self.len()));
        }
        let mut points = Points::new(self);
        let mut items = 0;
        while let Some(point) = points.next() {
            if matches!(point.resume, Resume::Item { .. }) {
                items += 1;
                if items == ITEM_ATTEMPTS {
                    points.skip_items();
                }
            }
            match self.attempt(point, appended)? {
                Attempt::Rebuilt(rebuilt) => return Ok((self.merged(rebuilt), point.kept)),
                Attempt::Unsuitable => {}
                Attempt::Affects { leaf } => points.limit(leaf),
            }
        }
        Ok((Self::build(&self.text.tail(0, appended))?, 0))
    }

    fn attempt(&self, point: Point, appended: &str) -> Result<Attempt, BuildIndexError> {
        let tail = self.text.tail(point.boundary, appended);
        let known = self
            .definitions
            .partition_point(|definition| definition.start < point.boundary);
        let (known, replaced) = self.definitions.split_at(known);
        let parsed = match point.resume {
            Resume::Rows { table } => {
                let Some(header) = self.table_header(table) else {
                    return Ok(Attempt::Unsuitable);
                };
                let text = header + &tail;
                let prelude = Prelude {
                    start: table,
                    bytes: text.len() - tail.len(),
                };
                let window = Window::after_prelude(&text, point.boundary, prelude);
                build::build_from(window, point.resume, known)?
                    .and_then(|parsed| without_header(parsed, table))
            }
            Resume::Start | Resume::After(_) | Resume::Item { .. } => {
                build::build_from(Window::at(&tail, point.boundary), point.resume, known)?
            }
        };
        let Some(parsed) = parsed else {
            return Ok(Attempt::Unsuitable);
        };
        if definitions::redefined(known, &parsed.definitions) {
            return Ok(Attempt::Unsuitable);
        }
        if let Resume::Item { list, .. } = point.resume
            && !self.continues_alike(&parsed, list)
        {
            return Ok(Attempt::Unsuitable);
        }
        let changed = definitions::changed_labels(replaced, &parsed.definitions);
        if let Some(leaf) = self.first_reference(point.kept, &changed) {
            return Ok(Attempt::Affects { leaf });
        }
        Ok(Attempt::Rebuilt(Rebuilt {
            point,
            parsed,
            tail: Arc::from(tail),
        }))
    }

    fn table_header(&self, table: usize) -> Option<String> {
        let (_, delimiter) = self.text.line_after(table)?;
        let (_, rows) = self.text.line_after(delimiter)?;
        self.text
            .slice(table..rows)
            .filter(|header| {
                header
                    .split('\n')
                    .all(|line| !line.trim_end_matches('\r').contains('\r'))
            })
            .map(Cow::into_owned)
    }

    fn first_reference(&self, kept: usize, labels: &[&str]) -> Option<usize> {
        if labels.is_empty() {
            return None;
        }
        self.leaves.iter().take(kept).position(|entry| {
            let context = &entry.context;
            self.text
                .slice(entry.leaf.range.clone())
                .is_none_or(|text| {
                    definitions::may_refer(
                        &text,
                        labels,
                        context.quote_depth > 0 || !context.lists.is_empty(),
                    )
                })
        })
    }

    fn continues_alike(&self, parsed: &build::Parsed, mark: ListMark) -> bool {
        let before = self
            .lists
            .iter()
            .rev()
            .find(|list| list.source_start == mark.source_start)
            .and_then(|list| list.loose);
        let after = parsed
            .lists
            .iter()
            .find(|list| list.source_start == mark.source_start)
            .and_then(|list| list.loose);
        before.is_some() && before == after
    }

    fn merged(&self, rebuilt: Rebuilt) -> Self {
        let Rebuilt {
            point,
            parsed,
            tail,
        } = rebuilt;
        let mut next = self.clone();
        next.text.replace_from(point.boundary, tail);
        next.leaves.truncate(point.kept);
        next.leaves
            .extend(parsed.leaves.into_iter().map(|built| LeafEntry {
                leaf: Arc::new(built.leaf),
                context: built.context,
            }));
        next.items.truncate(
            self.items
                .partition_point(|item| item.first_leaf < point.kept),
        );
        next.items
            .extend(parsed.items.into_iter().map(|item| ItemStart {
                first_leaf: item.first_leaf + point.kept,
                ..item
            }));
        next.lists.truncate(
            self.lists
                .partition_point(|list| list.source_start < point.boundary),
        );
        let known = next.lists.last().map(|list| list.source_start);
        next.lists.extend(
            parsed
                .lists
                .into_iter()
                .filter(|list| Some(list.source_start) != known),
        );
        let settled = self
            .definitions
            .partition_point(|definition| definition.start < point.boundary);
        if settled < self.definitions.len() || !parsed.definitions.is_empty() {
            let mut definitions = self.definitions.split_at(settled).0.to_vec();
            for definition in parsed.definitions {
                if !definitions
                    .iter()
                    .any(|known| known.label == definition.label)
                {
                    definitions.push(definition);
                }
            }
            next.definitions = definitions.into();
        }
        next
    }

    pub fn record(&self, ordinal: usize) -> Option<LeafRecord> {
        let view = self.view(ordinal)?;
        Some(LeafRecord {
            leaf: view.leaf.clone(),
            context: view.context.clone(),
            table_continues: view.table_continues,
        })
    }

    pub fn view(&self, ordinal: usize) -> Option<LeafView<'_>> {
        let LeafEntry { leaf, context } = self.leaves.get(ordinal)?;
        Some(LeafView {
            leaf,
            context,
            table_continues: context.table_source.is_some()
                && self
                    .context(ordinal + 1)
                    .and_then(|context| context.table_source)
                    == context.table_source,
        })
    }

    pub fn len(&self) -> usize {
        self.leaves.len()
    }

    pub fn is_empty(&self) -> bool {
        self.leaves.is_empty()
    }

    pub fn source_bytes(&self) -> usize {
        self.text.len()
    }

    pub fn source(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        self.text.slice(range)
    }

    pub fn begins(&self, text: &str) -> bool {
        self.text.begins(text)
    }

    pub fn leaf(&self, ordinal: usize) -> Option<&IndexedLeaf> {
        self.leaves.get(ordinal).map(|entry| entry.leaf.as_ref())
    }

    pub fn context(&self, ordinal: usize) -> Option<&LeafContext> {
        self.leaves.get(ordinal).map(|entry| entry.context.as_ref())
    }
}

fn without_header(mut parsed: build::Parsed, table: usize) -> Option<build::Parsed> {
    let header = parsed.leaves.first()?;
    if header.leaf.kind != (Kind::TableRow { header: true })
        || header.context.table_source != Some(table)
    {
        return None;
    }
    parsed.leaves.remove(0);
    for item in &mut parsed.items {
        item.first_leaf -= 1;
    }
    Some(parsed)
}

fn resolve_text<'a>(
    text: &'a Text,
    exact: &'a str,
    leaf: &Range<usize>,
) -> Result<pulldown_cmark::CowStr<'a>, ReplayLeafError> {
    let value = match text {
        Text::Range(range) => local_range(range, leaf)
            .and_then(|local| exact.get(local))
            .ok_or_else(|| ReplayLeafError::TokenOutsideLeaf {
                leaf: leaf.clone(),
                token: range.clone(),
            })?,
        Text::Decoded(value) => value.as_ref(),
    };
    Ok(value.into())
}

fn local_range(range: &Range<usize>, leaf: &Range<usize>) -> Option<Range<usize>> {
    Some(range.start.checked_sub(leaf.start)?..range.end.checked_sub(leaf.start)?)
}

fn local_slice(range: &Range<usize>, exact: &str, leaf: &Range<usize>) -> Option<Range<usize>> {
    local_range(range, leaf).filter(|local| exact.get(local.clone()).is_some())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LeafRecord {
    pub leaf: IndexedLeaf,
    pub context: LeafContext,
    pub table_continues: bool,
}
impl LeafRecord {
    pub fn literal(range: Range<usize>) -> Self {
        Self {
            leaf: IndexedLeaf {
                range: range.clone(),
                context: 0,
                kind: Kind::Paragraph,
                events: vec![IndexedEvent {
                    token: Token::Text(Text::Range(range.clone())),
                    range,
                }],
            },
            context: LeafContext::default(),
            table_continues: false,
        }
    }

    pub const fn view(&self) -> LeafView<'_> {
        LeafView {
            leaf: &self.leaf,
            context: &self.context,
            table_continues: self.table_continues,
        }
    }

    pub const fn is_table_header(&self) -> Option<bool> {
        self.view().is_table_header()
    }

    pub fn exact_source<'a>(
        &self,
        start: usize,
        source: &'a str,
    ) -> Result<&'a str, ReplayLeafError> {
        self.view().exact_source(start, source)
    }

    pub fn replay(
        &self,
        start: usize,
        source: &str,
    ) -> Result<Vec<(Event<'static>, Range<usize>)>, ReplayLeafError> {
        let events = self.view().replay(start, source)?;
        Ok(events
            .into_iter()
            .map(|(event, range)| (event.into_static(), range))
            .collect())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LeafView<'a> {
    pub leaf: &'a IndexedLeaf,
    pub context: &'a LeafContext,
    pub table_continues: bool,
}

impl<'a> LeafView<'a> {
    pub const fn is_table_header(&self) -> Option<bool> {
        match self.leaf.kind {
            Kind::TableRow { header } => Some(header),
            Kind::Paragraph | Kind::Heading | Kind::Code | Kind::Html => None,
        }
    }

    pub fn exact_source<'s>(
        &self,
        start: usize,
        source: &'s str,
    ) -> Result<&'s str, ReplayLeafError> {
        local_range(&self.leaf.range, &(start..start))
            .and_then(|local| source.get(local))
            .ok_or_else(|| ReplayLeafError::IncompleteRange {
                leaf: self.leaf.range.clone(),
                fetched_start: start,
                fetched_bytes: source.len(),
            })
    }

    pub fn link_targets(&self) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.leaf.events.iter().filter_map(|event| {
            let Token::Structural(structure) = &event.token else {
                return None;
            };
            let Event::Start(
                Tag::Link {
                    dest_url, title, ..
                }
                | Tag::Image {
                    dest_url, title, ..
                },
            ) = structure.as_ref()
            else {
                return None;
            };
            Some((dest_url.as_ref(), title.as_ref()))
        })
    }

    pub fn replay(
        &self,
        start: usize,
        source: &'a str,
    ) -> Result<Vec<(Event<'a>, Range<usize>)>, ReplayLeafError> {
        let leaf = self.leaf;
        let exact = self.exact_source(start, source)?;
        let mut events = Vec::with_capacity(leaf.events.len() + 2);
        if let Kind::TableRow { .. } = leaf.kind {
            let alignments = self
                .context
                .table_alignments
                .iter()
                .map(|a| match a {
                    TableAlignment::Unset => Alignment::None,
                    TableAlignment::Left => Alignment::Left,
                    TableAlignment::Center => Alignment::Center,
                    TableAlignment::Right => Alignment::Right,
                })
                .collect();
            events.push((Event::Start(Tag::Table(alignments)), 0..0));
        }
        for event in &leaf.events {
            let value = match &event.token {
                Token::Structural(structure) => match structure.as_ref() {
                    Event::Text(_) | Event::Code(_) | Event::Html(_) | Event::InlineHtml(_) => {
                        return Err(ReplayLeafError::TextStoredAsStructure {
                            leaf: leaf.range.clone(),
                            token: event.range.clone(),
                        });
                    }
                    structure @ (Event::Start(_)
                    | Event::End(_)
                    | Event::InlineMath(_)
                    | Event::DisplayMath(_)
                    | Event::FootnoteReference(_)
                    | Event::SoftBreak
                    | Event::HardBreak
                    | Event::Rule
                    | Event::TaskListMarker(_)) => structure.clone(),
                },
                Token::Text(value) => Event::Text(resolve_text(value, exact, &leaf.range)?),
                Token::Code(value) => Event::Code(resolve_text(value, exact, &leaf.range)?),
                Token::Html(value) => Event::Html(resolve_text(value, exact, &leaf.range)?),
                Token::InlineHtml(value) => {
                    Event::InlineHtml(resolve_text(value, exact, &leaf.range)?)
                }
            };
            let range = local_slice(&event.range, exact, &leaf.range).ok_or_else(|| {
                ReplayLeafError::TokenOutsideLeaf {
                    leaf: leaf.range.clone(),
                    token: event.range.clone(),
                }
            })?;
            events.push((value, range));
        }
        if matches!(leaf.kind, Kind::TableRow { .. }) {
            events.push((Event::End(TagEnd::Table), 0..exact.len()));
        }
        Ok(events)
    }
}

mod event_serde {
    use pulldown_cmark::Event;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub(crate) fn serialize<S: Serializer>(
        event: &Arc<Event<'static>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        event.as_ref().serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<Event<'static>>, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let event = Event::deserialize(&value).map_err(serde::de::Error::custom)?;
        Ok(Arc::new(event.into_static()))
    }
}
