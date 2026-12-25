use super::fold::{Row, Slot};
use super::presentation::BodyKey;
use artisan_api::ItemId;
use editor_ui::markdown::ShapedSource;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyProjection {
    pub version: u64,
    pub revision: u64,
    pub leaves: Range<usize>,
}

#[derive(Debug, Clone, Copy)]
pub enum ShapeText<'a> {
    Inline(&'a str),
    Live(&'a ropey::Rope),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeRevision {
    Saved(artisan_api::Seq),
    Live { epoch: u64, bytes: usize },
}

#[derive(Debug, Clone, Copy)]
pub struct ShapeSource<'a> {
    pub(crate) text: ShapeText<'a>,
    pub(crate) revision: ShapeRevision,
    pub(crate) message: bool,
    pub(crate) seq: u64,
    pub(crate) running: bool,
}

impl ShapeSource<'_> {
    fn text(&self) -> Cow<'_, str> {
        match self.text {
            ShapeText::Inline(text) => Cow::Borrowed(text),
            ShapeText::Live(rope) => Cow::Owned(rope.to_string()),
        }
    }

    fn appended_to(&self, shape: &BodyShape) -> Option<String> {
        match (shape.revision, self.revision, self.text) {
            (
                ShapeRevision::Live { epoch, bytes },
                ShapeRevision::Live {
                    epoch: next_epoch,
                    bytes: next_bytes,
                },
                ShapeText::Live(rope),
            ) if epoch == next_epoch
                && bytes <= next_bytes
                && shape.message == self.message
                && !self.message =>
            {
                Some(rope.byte_slice(bytes..).chunks().collect())
            }
            (
                ShapeRevision::Saved(_) | ShapeRevision::Live { .. },
                ShapeRevision::Saved(_) | ShapeRevision::Live { .. },
                ShapeText::Inline(_) | ShapeText::Live(_),
            ) => None,
        }
    }
}

struct BodyShape {
    revision: ShapeRevision,
    message: bool,
    source: Arc<ShapedSource>,
}

#[derive(Default)]
pub struct Projections {
    bodies: HashMap<BodyKey, BodyProjection>,
    shapes: HashMap<BodyKey, BodyShape>,
}

impl std::fmt::Debug for Projections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Projections").finish_non_exhaustive()
    }
}

fn block_version(signature: u64, seq: u64, running: bool, block: usize, count: usize) -> u64 {
    let mut hash = DefaultHasher::new();
    signature.hash(&mut hash);
    seq.hash(&mut hash);
    block.hash(&mut hash);
    (block + 1 == count).hash(&mut hash);
    (running && block + 1 == count).hash(&mut hash);
    hash.finish()
}

impl Projections {
    pub(crate) fn resident_bytes(&self) -> usize {
        self.bodies.capacity() * size_of::<(BodyKey, BodyProjection)>()
            + self.shapes.capacity() * size_of::<(BodyKey, BodyShape)>()
    }

    pub(crate) fn leaf_count(&self, key: &BodyKey) -> Option<usize> {
        if let Some(shape) = self.shapes.get(key) {
            return Some(shape.source.len());
        }
        let leaves = &self.bodies.get(key)?.leaves;
        (leaves.start == 0).then_some(leaves.end)
    }

    pub(crate) fn clear(&mut self) {
        self.bodies.clear();
        self.shapes.clear();
    }

    pub fn publish(&mut self, key: BodyKey, projection: BodyProjection) -> bool {
        if self.shapes.contains_key(&key) || self.bodies.get(&key) == Some(&projection) {
            return false;
        }
        self.bodies.insert(key, projection);
        true
    }

    pub(crate) fn shape_of(&self, key: &BodyKey) -> Option<&Arc<ShapedSource>> {
        self.shapes.get(key).map(|shape| &shape.source)
    }

    fn shape(&mut self, key: &BodyKey, source: &ShapeSource<'_>) -> Option<Arc<ShapedSource>> {
        if let Some(shape) = self
            .shapes
            .get(key)
            .filter(|shape| shape.revision == source.revision && shape.message == source.message)
        {
            return Some(Arc::clone(&shape.source));
        }
        let previous = self.shapes.remove(key);
        let known = previous.as_ref();
        let shaped = if let Some((shape, appended)) =
            known.and_then(|shape| Some((shape, source.appended_to(shape)?)))
        {
            shape.source.append(&appended)
        } else {
            let text = source.text();
            let command = source
                .message
                .then(|| artisan_mentions::leading_command(&text))
                .flatten()
                .and_then(|range| text.get(range));
            known.map_or_else(
                || ShapedSource::new(&text, command),
                |previous| previous.source.extend(&text, command),
            )
        };
        let shaped = match shaped {
            Ok(shaped) => Arc::new(shaped),
            Err(error) => {
                tracing::warn!(item = %key.item, slot = ?key.slot, %error, "shape message body; showing it as one block");
                return None;
            }
        };
        self.shapes.insert(
            key.clone(),
            BodyShape {
                revision: source.revision,
                message: source.message,
                source: Arc::clone(&shaped),
            },
        );
        Some(shaped)
    }

    pub fn expand<'a>(
        &mut self,
        rows: Vec<(Row, u64)>,
        mut literal: impl FnMut(&ItemId, Slot) -> Option<String>,
        mut source: impl FnMut(&ItemId, Slot) -> Option<ShapeSource<'a>>,
    ) -> Vec<(Row, u64)> {
        let mut retained = HashSet::new();
        let mut shaped = HashSet::new();
        let mut result = Vec::new();
        for (row, version) in rows {
            let Row::Text { id, slot, run, .. } = &row else {
                result.push((row, version));
                continue;
            };
            let key = BodyKey {
                item: id.clone(),
                slot: *slot,
            };
            retained.insert(key.clone());
            if slot.literal()
                && let Some(text) = literal(id, *slot)
            {
                for block in 0..super::fold::plain_ranges(&text).len() {
                    result.push((
                        Row::Text {
                            id: id.clone(),
                            slot: *slot,
                            block,
                            run: run.clone(),
                        },
                        version,
                    ));
                }
                continue;
            }
            let shape_source = if slot.literal() {
                None
            } else {
                source(id, *slot)
            };
            if let Some(source) = shape_source
                && let Some(shape) = self.shape(&key, &source).filter(|shape| !shape.is_empty())
            {
                shaped.insert(key.clone());
                let count = shape.len();
                for (block, signature) in shape.signatures().iter().enumerate() {
                    result.push((
                        Row::Text {
                            id: id.clone(),
                            slot: *slot,
                            block,
                            run: run.clone(),
                        },
                        block_version(*signature, source.seq, source.running, block, count),
                    ));
                }
                continue;
            }
            let Some(shape) = self
                .bodies
                .get(&key)
                .filter(|shape| shape.version == version && !shape.leaves.is_empty())
            else {
                result.push((row, version));
                continue;
            };
            let mut hash = DefaultHasher::new();
            version.hash(&mut hash);
            shape.revision.hash(&mut hash);
            let projected_version = hash.finish();
            for block in shape.leaves.clone() {
                result.push((
                    Row::Text {
                        id: id.clone(),
                        slot: *slot,
                        block,
                        run: run.clone(),
                    },
                    projected_version,
                ));
            }
        }
        self.bodies.retain(|key, _| retained.contains(key));
        self.shapes.retain(|key, _| shaped.contains(key));
        result
    }
}

#[cfg(test)]
#[path = "../../tests/conversation/projection.rs"]
mod tests;
