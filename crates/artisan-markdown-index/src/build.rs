use super::definitions::{self, Definition};
use super::window::Window;
use super::{
    Arc, BlockShape, BuildIndexError, Event, IndexedEvent, IndexedLeaf, ItemStart, Kind,
    LeafContext, LeafRecord, LeafSpacing, ListLevel, ListMark, ListShape, Marker, PARSE_OPTIONS,
    Resume, TableAlignment, Tag, TagEnd, Text, Token,
};
use pulldown_cmark::{BrokenLink, Parser};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Clone)]
struct OpenList {
    start: Option<u64>,
    source_start: usize,
    ordinal: u64,
    top: bool,
    loose: Option<bool>,
}

impl OpenList {
    const fn mark(&self) -> ListMark {
        ListMark {
            start: self.start,
            source_start: self.source_start,
            ordinal: self.ordinal,
        }
    }
}
struct OpenItem {
    task: Option<bool>,
    first: bool,
    source_start: usize,
    previous: Option<BlockShape>,
}
struct ActiveLeaf {
    leaf: IndexedLeaf,
    context: Arc<LeafContext>,
    implicit: bool,
}

impl ActiveLeaf {
    fn closed(mut self) -> BuiltLeaf {
        self.leaf.events.push(IndexedEvent {
            token: Token::structural(Event::End(TagEnd::Paragraph)),
            range: self.leaf.range.clone(),
        });
        BuiltLeaf {
            leaf: self.leaf,
            context: self.context,
        }
    }
}

pub(crate) struct BuiltLeaf {
    pub(crate) leaf: IndexedLeaf,
    pub(crate) context: Arc<LeafContext>,
}

#[derive(Default)]
pub(crate) struct Parsed {
    pub(crate) leaves: Vec<BuiltLeaf>,
    pub(crate) items: Vec<ItemStart>,
    pub(crate) lists: Vec<ListShape>,
    pub(crate) definitions: Vec<Definition>,
}

#[derive(Default)]
struct ContextPool(HashMap<Arc<LeafContext>, usize>);

impl ContextPool {
    fn intern(&mut self, context: LeafContext) -> (usize, Arc<LeafContext>) {
        if let Some((known, id)) = self.0.get_key_value(&context) {
            return (*id, Arc::clone(known));
        }
        let id = self.0.len();
        let context = Arc::new(context);
        self.0.insert(Arc::clone(&context), id);
        (id, context)
    }
}

pub(crate) fn build(source: &str) -> Result<Parsed, BuildIndexError> {
    Ok(build_from(Window::whole(source), Resume::Start, &[])?
        .expect("invariant: a build from the start resumes no container"))
}

pub(crate) fn build_from(
    window: Window<'_>,
    resume: Resume,
    known: &[Definition],
) -> Result<Option<Parsed>, BuildIndexError> {
    parse(
        window,
        resume,
        known,
        Destination::Retain,
        std::convert::identity,
    )
}

pub(crate) fn visit_records<E>(
    source: &str,
    write: &mut dyn FnMut(LeafRecord) -> Result<(), E>,
    invalid: impl FnOnce(BuildIndexError) -> E,
) -> Result<(), E> {
    parse(
        Window::whole(source),
        Resume::Start,
        &[],
        Destination::Write(write),
        invalid,
    )?;
    Ok(())
}

enum Destination<'a, E> {
    Retain,
    Write(&'a mut dyn FnMut(LeafRecord) -> Result<(), E>),
}

impl<E> Destination<'_, E> {
    fn drain(&mut self, parsed: &mut Parsed, keep: usize) -> Result<(), E> {
        let Self::Write(write) = self else {
            return Ok(());
        };
        while parsed.leaves.len() > keep {
            let BuiltLeaf { leaf, context } = parsed.leaves.remove(0);
            let table_continues = context.table_source.is_some()
                && parsed
                    .leaves
                    .first()
                    .and_then(|next| next.context.table_source)
                    == context.table_source;
            write(LeafRecord {
                leaf,
                context: Arc::unwrap_or_clone(context),
                table_continues,
            })?;
        }
        Ok(())
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass over the parser's events, keeping list, table and leaf state together"
)]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "pulldown-cmark's events and tags: only the ones named here shape the index"
)]
fn parse<E>(
    window: Window<'_>,
    resume: Resume,
    known: &[Definition],
    mut destination: Destination<'_, E>,
    invalid: impl FnOnce(BuildIndexError) -> E,
) -> Result<Option<Parsed>, E> {
    let mut result = Parsed::default();
    let mut contexts = ContextPool::default();
    let mut decoded = HashSet::<Arc<str>>::new();
    let mut lists = Vec::<OpenList>::new();
    let mut items = Vec::<OpenItem>::new();
    let mut alignments = Vec::<TableAlignment>::new();
    let mut quote_depth = 0;
    let (mut root_previous, mut continued) = match resume {
        Resume::Start | Resume::Rows { .. } => (None, None),
        Resume::After(shape) => (Some(shape), None),
        Resume::Item { list, marker } => (Some(BlockShape::List), Some((list, marker))),
    };
    let mut spacing = Vec::new();
    let mut table_source = None;
    let mut depth = 0usize;
    let mut active: Option<ActiveLeaf> = None;
    let parser = Parser::new_with_broken_link_callback(
        window.text(),
        PARSE_OPTIONS,
        Some(|link: BrokenLink<'_>| definitions::resolve(known, &link)),
    );
    result.definitions = parser
        .reference_definitions()
        .iter()
        .map(|(label, definition)| Definition {
            label: definitions::folded(label),
            start: window.absolute(definition.span.start),
            destination: Arc::from(definition.dest.as_ref()),
            title: Arc::from(definition.title.as_deref().unwrap_or_default()),
        })
        .collect();
    result
        .definitions
        .sort_unstable_by_key(|definition| definition.start);
    for (event, range) in parser
        .into_offset_iter()
        .map(|(event, range)| (definitions::as_defined(event), window.absolute_range(range)))
    {
        if let Some((list, marker)) = continued
            && !continues_at(window, &event, &range, list, marker)
        {
            return Ok(None);
        }
        destination.drain(&mut result, 1)?;
        if let Event::Start(_) = &event {
            depth += 1;
            if depth > 96 {
                return Err(invalid(BuildIndexError::NestingTooDeep));
            }
        } else if let Event::End(_) = &event {
            depth = depth.saturating_sub(1);
        }

        let boundary = matches!(
            &event,
            Event::Start(
                Tag::Paragraph
                    | Tag::Heading { .. }
                    | Tag::CodeBlock(_)
                    | Tag::HtmlBlock
                    | Tag::List(_)
                    | Tag::BlockQuote(_)
                    | Tag::Table(_)
            ) | Event::End(TagEnd::Item)
                | Event::Rule
        );
        if boundary && let Some(implicit) = active.take_if(|a| a.implicit) {
            result.push_paragraph(implicit.closed(), window);
            for item in &mut items {
                item.first = false;
            }
        }

        if active.is_none()
            && matches!(&event, Event::End(TagEnd::Item))
            && let Some(source_start) = items
                .last()
                .filter(|item| item.previous.is_none())
                .map(|item| item.source_start)
        {
            let (context_id, context) = contexts.intern(leaf_context(
                &lists,
                &items,
                quote_depth,
                &alignments,
                table_source,
                std::mem::take(&mut spacing),
            ));
            let leaf_range = source_start..range.end;
            result.leaves.push(BuiltLeaf {
                leaf: IndexedLeaf {
                    range: leaf_range.clone(),
                    context: context_id,
                    kind: Kind::Paragraph,
                    events: vec![
                        IndexedEvent {
                            token: Token::structural(Event::Start(Tag::Paragraph)),
                            range: leaf_range.clone(),
                        },
                        IndexedEvent {
                            token: Token::structural(Event::End(TagEnd::Paragraph)),
                            range: leaf_range,
                        },
                    ],
                },
                context,
            });
            for item in &mut items {
                item.first = false;
            }
        }
        if active.is_none() {
            match &event {
                Event::Start(Tag::List(start)) => {
                    let top = lists.is_empty() && quote_depth == 0;
                    let list = continued.take().map(|(list, _)| list).map_or_else(
                        || {
                            record_spacing(
                                &mut root_previous,
                                &mut items,
                                &mut spacing,
                                BlockShape::List,
                            );
                            OpenList {
                                start: *start,
                                source_start: range.start,
                                ordinal: 0,
                                top,
                                loose: None,
                            }
                        },
                        |mark| OpenList {
                            start: mark.start,
                            source_start: mark.source_start,
                            ordinal: mark.ordinal,
                            top,
                            loose: None,
                        },
                    );
                    lists.push(list);
                    continue;
                }
                Event::Start(Tag::Item) => {
                    if lists.last().is_some_and(|list| list.ordinal > 0) {
                        spacing.push(LeafSpacing::Item);
                    }
                    if matches!(destination, Destination::Retain)
                        && let [list] = lists.as_slice()
                        && list.top
                        && let Some(line_start) = marker_line(window, range.start)
                        && let Some(marker) = window.from(line_start).and_then(marker_of)
                    {
                        result.items.push(ItemStart {
                            line_start,
                            first_leaf: result.leaves.len(),
                            list: list.mark(),
                            marker,
                        });
                    }
                    items.push(OpenItem {
                        task: None,
                        first: true,
                        source_start: range.start,
                        previous: None,
                    });
                    continue;
                }
                Event::End(TagEnd::Item) => {
                    items.pop();
                    if let Some(list) = lists.last_mut() {
                        list.ordinal += 1;
                    }
                    continue;
                }
                Event::End(TagEnd::List(_)) => {
                    if let Some(list) = lists.pop().filter(|list| list.top)
                        && matches!(destination, Destination::Retain)
                    {
                        result.lists.push(ListShape {
                            source_start: list.source_start,
                            loose: list.loose,
                        });
                    }
                    continue;
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    quote_depth += 1;
                    continue;
                }
                Event::End(TagEnd::BlockQuote(_)) => {
                    quote_depth = quote_depth.saturating_sub(1);
                    continue;
                }
                Event::Start(Tag::Table(a)) => {
                    record_spacing(
                        &mut root_previous,
                        &mut items,
                        &mut spacing,
                        BlockShape::Table,
                    );
                    table_source = Some(range.start);
                    alignments = a.iter().copied().map(Into::into).collect();
                    continue;
                }
                Event::End(TagEnd::Table) => {
                    table_source = None;
                    alignments.clear();
                    continue;
                }
                Event::TaskListMarker(checked) => {
                    if let Some(item) = items.last_mut() {
                        item.task = Some(*checked);
                    }
                    continue;
                }
                _ => {}
            }
            let kind = match &event {
                Event::Start(Tag::Heading { .. }) => Some(Kind::Heading),
                Event::Start(Tag::CodeBlock(_)) => Some(Kind::Code),
                Event::Start(Tag::HtmlBlock) | Event::Html(_) => Some(Kind::Html),
                Event::Start(Tag::TableHead) => Some(Kind::TableRow { header: true }),
                Event::Start(Tag::TableRow) => Some(Kind::TableRow { header: false }),
                Event::Text(_)
                | Event::Code(_)
                | Event::InlineHtml(_)
                | Event::Start(
                    Tag::Paragraph
                    | Tag::Emphasis
                    | Tag::Strong
                    | Tag::Link { .. }
                    | Tag::Image { .. },
                ) => Some(Kind::Paragraph),
                _ => None,
            };
            let Some(kind) = kind else {
                continue;
            };
            let shape = match kind {
                Kind::Paragraph => Some(BlockShape::Paragraph),
                Kind::Heading => Some(BlockShape::Heading(match &event {
                    Event::Start(Tag::Heading { level, .. }) => *level as u8,
                    _ => 1,
                })),
                Kind::Code => Some(BlockShape::Code),
                Kind::Html => Some(BlockShape::Html),
                Kind::TableRow { .. } => None,
            };
            if let Some(shape) = shape {
                record_spacing(&mut root_previous, &mut items, &mut spacing, shape);
            }
            let (context_id, context) = contexts.intern(leaf_context(
                &lists,
                &items,
                quote_depth,
                &alignments,
                table_source,
                std::mem::take(&mut spacing),
            ));
            let implicit =
                kind == Kind::Paragraph && !matches!(&event, Event::Start(Tag::Paragraph));
            if kind == Kind::Paragraph
                && quote_depth == 0
                && items.len() == 1
                && let [list] = lists.as_mut_slice()
            {
                list.loose.get_or_insert(!implicit);
            }
            let mut leaf = IndexedLeaf {
                range: range.clone(),
                context: context_id,
                kind,
                events: Vec::new(),
            };
            if implicit {
                leaf.events.push(IndexedEvent {
                    token: Token::structural(Event::Start(Tag::Paragraph)),
                    range: range.start..range.start,
                });
            }
            active = Some(ActiveLeaf {
                leaf,
                context,
                implicit,
            });
        }
        let Some(current) = active.as_mut() else {
            continue;
        };
        if let Event::TaskListMarker(checked) = &event {
            if let Some(item) = items.last_mut() {
                item.task = Some(*checked);
            }
            let mut context = LeafContext::clone(&current.context);
            if let Some(level) = context.lists.last_mut() {
                level.task = Some(*checked);
            }
            (current.leaf.context, current.context) = contexts.intern(context);
        }
        current.leaf.range.start = current.leaf.range.start.min(range.start);
        current.leaf.range.end = current.leaf.range.end.max(range.end);
        let finishes = match (&event, current.leaf.kind) {
            (Event::End(TagEnd::Paragraph), Kind::Paragraph)
            | (Event::End(TagEnd::Heading(_)), Kind::Heading)
            | (Event::End(TagEnd::CodeBlock), Kind::Code)
            | (Event::End(TagEnd::HtmlBlock), Kind::Html)
            | (Event::End(TagEnd::TableHead), Kind::TableRow { header: true })
            | (Event::End(TagEnd::TableRow), Kind::TableRow { header: false }) => true,
            (Event::Html(_), Kind::Html) if current.leaf.events.is_empty() => true,
            _ => false,
        };
        let token = match event {
            Event::Text(text) => Token::Text(intern_text(text.as_ref(), window, &mut decoded)),
            Event::Code(text) => Token::Code(intern_text(text.as_ref(), window, &mut decoded)),
            Event::Html(text) => Token::Html(intern_text(text.as_ref(), window, &mut decoded)),
            Event::InlineHtml(text) => {
                Token::InlineHtml(intern_text(text.as_ref(), window, &mut decoded))
            }
            other => Token::structural(other),
        };
        current.leaf.events.push(IndexedEvent { token, range });
        if finishes && let Some(done) = active.take() {
            result.push_paragraph(
                BuiltLeaf {
                    leaf: done.leaf,
                    context: done.context,
                },
                window,
            );
            for item in &mut items {
                item.first = false;
            }
        }
    }
    if let Some(current) = active {
        let done = if current.implicit {
            current.closed()
        } else {
            BuiltLeaf {
                leaf: current.leaf,
                context: current.context,
            }
        };
        result.push_paragraph(done, window);
    }
    if continued.is_some() {
        return Ok(None);
    }
    destination.drain(&mut result, 0)?;
    Ok(Some(result))
}

fn continues_at(
    window: Window<'_>,
    event: &Event<'_>,
    range: &Range<usize>,
    list: ListMark,
    marker: Marker,
) -> bool {
    matches!(event, Event::Start(Tag::List(first)) if first.is_some() == list.start.is_some())
        && marker_line(window, range.start) == Some(window.start())
        && window.from(window.start()).and_then(marker_of) == Some(marker)
}

fn marker_of(line: &str) -> Option<Marker> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = line.get(indent..)?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let delimiter = *rest.as_bytes().get(digits)?;
    let valid = if digits == 0 {
        matches!(delimiter, b'-' | b'*' | b'+')
    } else {
        matches!(delimiter, b'.' | b')')
    };
    valid.then_some(Marker { indent, delimiter })
}

fn marker_line(window: Window<'_>, marker: usize) -> Option<usize> {
    let before = window.before(marker)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    before
        .get(line_start..)
        .is_some_and(|indent| indent.len() <= 3 && indent.bytes().all(|byte| byte == b' '))
        .then_some(window.start() + line_start)
}

fn record_spacing(
    root: &mut Option<BlockShape>,
    items: &mut [OpenItem],
    spacing: &mut Vec<LeafSpacing>,
    shape: BlockShape,
) {
    let in_item = !items.is_empty();
    let previous = if let Some(item) = items.last_mut() {
        item.previous.replace(shape)
    } else {
        root.replace(shape)
    };
    spacing.push(LeafSpacing::Sibling {
        previous,
        current: shape,
        in_item,
    });
}
fn leaf_context(
    lists: &[OpenList],
    items: &[OpenItem],
    quote_depth: usize,
    alignments: &[TableAlignment],
    table_source: Option<usize>,
    spacing: Vec<LeafSpacing>,
) -> LeafContext {
    LeafContext {
        lists: lists
            .iter()
            .zip(items.iter())
            .map(|(list, item)| ListLevel {
                source_start: list.source_start,
                number: list.start.map(|start| start.saturating_add(list.ordinal)),
                task: item.task,
                first: item.first,
            })
            .collect(),
        quote_depth,
        table_alignments: alignments.to_vec(),
        table_source,
        spacing,
    }
}

fn intern_text(text: &str, window: Window<'_>, decoded: &mut HashSet<Arc<str>>) -> Text {
    if let Some(range) = window.locate(text) {
        return Text::Range(range);
    }
    if let Some(known) = decoded.get(text) {
        return Text::Decoded(Arc::clone(known));
    }
    let text: Arc<str> = Arc::from(text);
    decoded.insert(Arc::clone(&text));
    Text::Decoded(text)
}
