use super::{RowFactory, RowFingerprint, RowSource};
use crate::conversation::fold::{Row, RowKey};
use crate::conversation::presentation::BodyKey;
use std::rc::Rc;
use std::sync::Arc;

impl RowFactory {
    pub(super) fn fingerprint(&self, index: usize, key: &RowKey) -> Option<u64> {
        if let Some((known, fingerprint)) = self.fingerprints.borrow().get(&index) {
            return fingerprint.filter(|_| known == key);
        }
        let row_key = self.row_key(index)?;
        let fingerprint = self.compute_fingerprint(index);
        self.fingerprints
            .borrow_mut()
            .insert(index, (row_key.clone(), fingerprint));
        fingerprint.filter(|_| &row_key == key)
    }

    fn compute_fingerprint(&self, index: usize) -> Option<u64> {
        let RowSource::Snapshots { snapshots, rows } = &self.rows else {
            return None;
        };
        let layout = snapshots.layout();
        let (row, _) = layout.rows.get(index)?;
        let snapshot = rows.get(index)?;
        let body_version = match row.semantic() {
            Row::Text {
                id, slot, block, ..
            } => {
                let key = BodyKey {
                    item: id.clone(),
                    slot: *slot,
                };
                let version = if self.loaded.contains_key(&key) {
                    None
                } else {
                    self.projection_versions.get(&key).copied()
                };
                let body = self.mention_epochs.get(&key).copied();
                let leaf = (key, *block);
                let marked = self.leaf_mention_epochs.get(&leaf).copied();
                let arrived = self.arrivals.get(&leaf).copied();
                match (body, marked, arrived) {
                    (None, None, None) => version,
                    changed => Some(redrawn(version, changed)),
                }
            }
            Row::Work { .. } | Row::WorkHeader(_)
                if row.run().is_some_and(|run| snapshots.run_is_live(run)) =>
            {
                Some((self.work.timestamp / 1_000).cast_unsigned())
            }
            Row::Projected { .. }
            | Row::Work { .. }
            | Row::WorkHeader(_)
            | Row::WorkEntry { .. }
            | Row::Chain { .. }
            | Row::Prompt(_)
            | Row::Compaction(_)
            | Row::Failure(..)
            | Row::Notice(..)
            | Row::Image(_)
            | Row::Unread
            | Row::Status(_)
            | Row::AgentResult(_)
            | Row::AgentStatus(..) => None,
        };
        RowFingerprint {
            disclosure: snapshot.disclosure,
            held: snapshot.held,
            body_version,
            style_epoch: self.style_epoch,
        }
        .value(&layout, index)
    }

    pub fn revision(&self, index: usize, key: &RowKey) -> Option<u64> {
        let fingerprint = self.fingerprint(index, key)?;
        (self.settled.borrow().get(key) == Some(&fingerprint)).then_some(fingerprint)
    }

    fn row_key(&self, index: usize) -> Option<RowKey> {
        let RowSource::Snapshots { snapshots, .. } = &self.rows else {
            return None;
        };
        snapshots.key(index)
    }

    pub(super) fn live_text(&self, rope: &Arc<ropey::Rope>) -> Rc<str> {
        let at = Arc::as_ptr(rope) as usize;
        Rc::clone(
            &self
                .live_texts
                .borrow_mut()
                .entry(at)
                .or_insert_with(|| (Arc::clone(rope), Rc::from(rope.to_string())))
                .1,
        )
    }

    pub(super) fn inline_text(&self, item: &artisan_api::Item, text: &str) -> Rc<str> {
        Rc::clone(
            self.inline_texts
                .borrow_mut()
                .entry((item.id.clone(), item.seq))
                .or_insert_with(|| Rc::from(text)),
        )
    }
}

fn redrawn(version: Option<u64>, changed: (Option<u64>, Option<u64>, Option<usize>)) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (version, changed).hash(&mut hasher);
    hasher.finish()
}
