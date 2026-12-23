use super::diagram::Diagram;
use super::fence::Fence;
use super::presenter::PresenterError;
use super::visual::{PreparedInline, prepare_inline, raw_source};
use super::{Block, CodeFence, IndexedLeafContent, LeafContext, Span};
use crate::ui::rich::{self, RichFence};
use crate::ui::theme::ArtisanTheme;
use aqua_text::document::{SelectionSource, SelectionSourceId};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RichIdentity {
    pub(super) id: u64,
    pub(super) language: Option<String>,
    pub(super) fence: u64,
    pub(super) ready: bool,
}

pub(super) struct RichBlock {
    pub(super) identity: RichIdentity,
    pub(super) prepared: RichFence,
}

pub(super) enum LeafBody {
    Flow,
    Code {
        fence: Fence,
        note: Option<editor_core::Problem>,
    },
    Rich(Rc<RichBlock>),
    Diagram {
        diagram: Rc<Diagram>,
        source: OnceCell<Fence>,
    },
}

pub(super) fn fence_key(fence: &CodeFence) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    fence.hash(&mut hasher);
    hasher.finish()
}

pub(super) trait Keeper {
    fn kept(&self, fence: u64) -> Option<Rc<RichBlock>>;
    fn identity(&self, fence: &CodeFence, ready: bool) -> u64;
    fn diagram(&self, source: &std::sync::Arc<str>) -> Rc<Diagram>;
    fn fence(&self, code: &CodeFence) -> Fence;
}

impl LeafBody {
    pub(super) fn prepare(content: Option<&IndexedLeafContent>, keeper: &dyn Keeper) -> Self {
        let Some(IndexedLeafContent::Block(Block::Code(code))) = content else {
            return Self::Flow;
        };
        if code.closed && code.language.as_deref() == Some("mermaid") {
            return Self::Diagram {
                diagram: keeper.diagram(&code.source),
                source: OnceCell::new(),
            };
        }
        let key = fence_key(code);
        if let Some(kept) = keeper.kept(key) {
            return Self::Rich(kept);
        }
        let note = match rich::prepare(code.language.as_deref(), &code.source, code.closed) {
            Some(prepared @ (RichFence::Ready(_) | RichFence::Pending { .. })) => {
                let ready = matches!(prepared, RichFence::Ready(_));
                return Self::Rich(Rc::new(RichBlock {
                    identity: RichIdentity {
                        id: keeper.identity(code, ready),
                        language: code.language.clone(),
                        fence: key,
                        ready,
                    },
                    prepared,
                }));
            }
            Some(RichFence::Invalid { note }) => Some(note),
            None => None,
        };
        Self::Code {
            fence: keeper.fence(code),
            note,
        }
    }

    pub(super) fn unshown(
        content: Option<&IndexedLeafContent>,
        drawing: Option<&Rc<Diagram>>,
    ) -> Self {
        let Some(IndexedLeafContent::Block(Block::Code(code))) = content else {
            return Self::Flow;
        };
        let drawn = if code.closed && code.language.as_deref() == Some("mermaid") {
            drawing
                .filter(|diagram| diagram.source() == &code.source)
                .and_then(|diagram| diagram.drawn())
                .unwrap_or_else(|| super::diagram::parses(&code.source))
        } else {
            matches!(
                rich::prepare(code.language.as_deref(), &code.source, code.closed),
                Some(RichFence::Ready(_) | RichFence::Pending { .. })
            )
        };
        if drawn {
            Self::Flow
        } else {
            Self::Code {
                fence: Fence::plain(&code.source),
                note: None,
            }
        }
    }

    pub(super) fn fence(&self) -> Option<&Fence> {
        match self {
            Self::Code { fence, .. } => Some(fence),
            Self::Diagram { diagram, source } => diagram
                .failed()
                .then(|| source.get_or_init(|| Fence::plain(diagram.source()))),
            Self::Flow | Self::Rich(_) => None,
        }
    }

    pub(super) fn arrivals(&self) -> usize {
        match self {
            Self::Code { fence, .. } => usize::from(fence.colored()),
            Self::Diagram { diagram, .. } => diagram.arrivals(),
            Self::Flow | Self::Rich(_) => 0,
        }
    }
}

type Themed = (ArtisanTheme, Vec<Rc<PreparedInline>>);

#[derive(Default)]
pub(super) struct InlineTexts(RefCell<Option<Themed>>);

impl InlineTexts {
    fn keep(&self, theme: &ArtisanTheme, texts: Vec<Rc<PreparedInline>>) {
        self.0.replace(Some((*theme, texts)));
    }

    pub(super) fn themed(
        &self,
        content: &IndexedLeafContent,
        theme: &ArtisanTheme,
        sources: &[SelectionSource],
    ) -> Vec<Rc<PreparedInline>> {
        if let Some((known, texts)) = &*self.0.borrow()
            && known == theme
        {
            return texts.clone();
        }
        let texts: Vec<_> = flow_texts(content)
            .zip(sources)
            .map(|((_, spans), source)| {
                Rc::new(prepare_inline(
                    spans,
                    theme,
                    source.id,
                    source.order.clone(),
                    std::sync::Arc::clone(&source.separator),
                ))
            })
            .collect();
        self.keep(theme, texts.clone());
        texts
    }
}

fn flow_texts(content: &IndexedLeafContent) -> impl Iterator<Item = (Option<usize>, &[Span])> {
    let (whole, cells, columns) = match content {
        IndexedLeafContent::Block(
            Block::Paragraph { spans, .. } | Block::Heading { spans, .. },
        ) => (Some(spans.as_slice()), [].as_slice(), 0),
        IndexedLeafContent::TableRow {
            cells, alignments, ..
        } => (None, cells.as_slice(), alignments.len()),
        IndexedLeafContent::Block(
            Block::Code(_) | Block::Html { .. } | Block::List { .. } | Block::Table(_),
        ) => (None, [].as_slice(), 0),
    };
    whole.map(|spans| (None, spans)).into_iter().chain(
        cells
            .iter()
            .take(columns)
            .enumerate()
            .map(|(column, cell)| (Some(column), cell.spans.as_slice())),
    )
}

pub(super) struct LeafParts<'a> {
    pub(super) context: &'a LeafContext,
    pub(super) table_continues: bool,
    pub(super) content: &'a IndexedLeafContent,
    pub(super) body: &'a LeafBody,
    pub(super) texts: &'a InlineTexts,
}

impl LeafParts<'_> {
    pub(super) fn selection(
        &self,
        theme: &ArtisanTheme,
        order: &[u64],
        source_id: &mut dyn FnMut(usize) -> SelectionSourceId,
    ) -> Result<Vec<SelectionSource>, PresenterError> {
        match self.content {
            IndexedLeafContent::Block(Block::Html { source }) => {
                Ok(vec![raw_source(source, source_id(0), order.to_vec(), "\n")])
            }
            IndexedLeafContent::Block(Block::Code(_)) => Ok(self
                .body
                .fence()
                .map_or_else(Vec::new, |fence| fence.sources(order, source_id, 0))),
            IndexedLeafContent::Block(Block::List { .. } | Block::Table(_)) => {
                Err(PresenterError::Unavailable("projected nested flow"))
            }
            IndexedLeafContent::Block(Block::Paragraph { .. } | Block::Heading { .. })
            | IndexedLeafContent::TableRow { .. } => {
                let paragraph = if self.context.lists.is_empty() {
                    "\n\n"
                } else {
                    "\n"
                };
                let texts: Vec<_> = flow_texts(self.content)
                    .enumerate()
                    .map(|(index, (column, spans))| {
                        let mut order = order.to_vec();
                        order.extend(column.map(|column| column as u64));
                        let separator = match column {
                            None => paragraph,
                            Some(0) => "\n",
                            Some(_) => "\t",
                        };
                        Rc::new(prepare_inline(
                            spans,
                            theme,
                            source_id(index),
                            order,
                            separator,
                        ))
                    })
                    .collect();
                let sources = texts.iter().map(|text| text.source.clone()).collect();
                self.texts.keep(theme, texts);
                Ok(sources)
            }
        }
    }
}
