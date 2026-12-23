use super::stored::frames::{Arrival, FrameRequest, FrameUpdate, Frames, Route, frame_around};
use super::stored::{DELIVERIES, RANGE_BYTES, StoredOwner, StoredSource};
use aqua_text::document::{SelectionSource, SelectionSourceId};
use artisan_api::{SourceIndexFormat, SourceLeafDescriptor};
use editor_core::delivery::Delivery;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

const MAX_NATIVE_SOURCE: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub enum LiteralPreparation {
    Pending,
    Ready(Arc<LiteralLeaf>),
    Failed(String),
}

pub struct LiteralLeaf {
    text: Arc<str>,
}

impl std::fmt::Debug for LiteralLeaf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiteralLeaf").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct LiteralSelection {
    source: SelectionSource,
    _leaf: Arc<LiteralLeaf>,
}
impl LiteralSelection {
    pub fn source(&self) -> &SelectionSource {
        &self.source
    }
}

fn selection_source(
    text: Arc<str>,
    id: SelectionSourceId,
    order: Vec<u64>,
    separator: &str,
) -> SelectionSource {
    SelectionSource {
        id,
        order,
        text,
        separator: Arc::from(separator),
        copies: Vec::new(),
    }
}
fn visible_text(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
}

impl LiteralLeaf {
    pub fn visible_text(&self) -> &str {
        visible_text(&self.text)
    }
    pub fn needs_native_window(&self) -> bool {
        self.visible_text().len() > MAX_NATIVE_SOURCE
    }
    pub fn selection(
        self: &Arc<Self>,
        id: SelectionSourceId,
        order: Vec<u64>,
        separator: &str,
    ) -> LiteralSelection {
        LiteralSelection {
            source: selection_source(Arc::clone(&self.text), id, order, separator),
            _leaf: Arc::clone(self),
        }
    }
}

struct LiteralFrames {
    source: StoredSource,
    frames: Frames,
    waiting: BTreeSet<u64>,
    failed: BTreeMap<u64, String>,
}

impl LiteralFrames {
    fn new(source: StoredSource) -> Self {
        Self {
            source,
            frames: Frames::default(),
            waiting: BTreeSet::new(),
            failed: BTreeMap::new(),
        }
    }

    fn leaf(&self, descriptor: &SourceLeafDescriptor) -> Option<LiteralPreparation> {
        if let Some(cause) = self.failed.get(&descriptor.ordinal) {
            return Some(LiteralPreparation::Failed(cause.clone()));
        }
        let text = self.frames.source(descriptor)?;
        Some(LiteralPreparation::Ready(Arc::new(LiteralLeaf {
            text: Arc::from(text.text()),
        })))
    }
}

pub struct LiteralOwner {
    sources: HashMap<String, LiteralFrames>,
    delivery: Delivery<Arrival>,
}

impl std::fmt::Debug for LiteralOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiteralOwner").finish_non_exhaustive()
    }
}

impl Default for LiteralOwner {
    fn default() -> Self {
        Self {
            sources: HashMap::new(),
            delivery: Delivery::new(DELIVERIES),
        }
    }
}

impl LiteralOwner {
    pub fn wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.delivery.wake_mailbox()
    }

    pub fn clear(&mut self) {
        self.sources.clear();
    }

    fn forget_stale(&mut self, owner: &StoredOwner) {
        self.sources
            .retain(|_, frames| owner.source_is_current(&frames.source));
    }

    pub fn prepare(
        &mut self,
        owner: &StoredOwner,
        source: &StoredSource,
        ordinal: usize,
    ) -> LiteralPreparation {
        self.forget_stale(owner);
        if source.format() != SourceIndexFormat::Literal {
            return LiteralPreparation::Failed(
                "Raw literal leaves require a literal source index".to_owned(),
            );
        }
        let Some(descriptor) = owner.descriptor(source, ordinal) else {
            return LiteralPreparation::Pending;
        };
        let literal = self
            .sources
            .entry(source.owner.clone())
            .or_insert_with(|| LiteralFrames::new(source.clone()));
        if let Some(leaf) = literal.leaf(descriptor) {
            return leaf;
        }
        literal.waiting.insert(descriptor.ordinal);
        if literal.frames.covers(descriptor.ordinal) {
            return LiteralPreparation::Pending;
        }
        let descriptors = frame_around(descriptor, u64::from(RANGE_BYTES), false, |leaf| {
            (!literal.frames.covers(leaf))
                .then(|| {
                    owner
                        .descriptor(source, usize::try_from(leaf).ok()?)
                        .cloned()
                })
                .flatten()
        });
        let requested = literal.frames.request(
            &FrameRequest {
                descriptors: &descriptors,
                metadata: None,
                source: source.source_ref(),
            },
            &Route {
                provider: &source.provider,
                owner: &source.owner,
                revision: source.revision(),
                sender: self.delivery.sender(),
            },
        );
        match requested {
            Ok(()) => literal
                .leaf(descriptor)
                .unwrap_or(LiteralPreparation::Pending),
            Err(cause) => LiteralPreparation::Failed(cause),
        }
    }

    pub fn retire_outside(&mut self, owner: &str, window: &std::ops::Range<usize>) {
        let window = window.start as u64..window.end as u64;
        if let Some(literal) = self.sources.get_mut(owner) {
            literal
                .frames
                .retain(|leaves| leaves.start < window.end && window.start < leaves.end);
            literal.waiting.retain(|leaf| window.contains(leaf));
            literal.failed.retain(|leaf, _| window.contains(leaf));
        }
    }

    pub fn drain(&mut self, owner: &StoredOwner) -> bool {
        self.forget_stale(owner);
        let mut changed = false;
        for arrival in self.delivery.drain() {
            let Some(literal) = self
                .sources
                .get_mut(&arrival.owner)
                .filter(|literal| literal.source.revision() == arrival.revision)
            else {
                continue;
            };
            let update = literal.frames.accept(
                arrival,
                &Route {
                    provider: &literal.source.provider,
                    owner: &literal.source.owner,
                    revision: literal.source.revision(),
                    sender: self.delivery.sender(),
                },
            );
            match update {
                FrameUpdate::Waiting => {}
                FrameUpdate::Ready(leaves) => {
                    literal.waiting.retain(|leaf| !leaves.contains(leaf));
                    changed = true;
                }
                FrameUpdate::Failed { leaves, cause } => {
                    let failed: Vec<u64> = literal.waiting.range(leaves).copied().collect();
                    for leaf in failed {
                        literal.waiting.remove(&leaf);
                        literal.failed.insert(leaf, cause.clone());
                    }
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
#[path = "../../../tests/markdown/literal_owner.rs"]
mod tests;
