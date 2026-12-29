use super::{RowData, edits::Edits};
use std::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

const NODE_ROWS: usize = 64;

#[derive(Clone, Debug)]
struct Keyed {
    key: u64,
    row: Rc<RowData>,
}

impl Keyed {
    fn new(row: Rc<RowData>) -> Self {
        let mut key = DefaultHasher::new();
        ("thread", &row.host, &row.id).hash(&mut key);
        Self {
            key: key.finish(),
            row,
        }
    }
}

#[derive(Clone, Debug)]
struct Node {
    rows: Vec<Keyed>,
}

impl Node {
    fn last(&self) -> &RowData {
        &self
            .rows
            .last()
            .expect("invariant: a node of ordered rows is never empty")
            .row
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct OrderedRows {
    nodes: Vec<Rc<Node>>,
    ends: Vec<usize>,
}

struct Position {
    node: usize,
    offset: usize,
}

struct Cursor<'a> {
    nodes: &'a [Rc<Node>],
    offset: usize,
    index: usize,
}

impl<'a> Cursor<'a> {
    fn row(&self) -> Option<&'a Rc<RowData>> {
        Some(&self.nodes.first()?.rows[self.offset].row)
    }

    const fn whole_node(&self) -> Option<&'a Rc<Node>> {
        if self.offset == 0 {
            self.nodes.first()
        } else {
            None
        }
    }

    fn step(&mut self) {
        self.offset += 1;
        self.index += 1;
        if self.offset == self.nodes[0].rows.len() {
            self.nodes = &self.nodes[1..];
            self.offset = 0;
        }
    }

    fn skip_node(&mut self) {
        self.index += self.nodes[0].rows.len();
        self.nodes = &self.nodes[1..];
    }

    const fn leads(&self) -> bool {
        self.index == 0
    }
}

fn newest_first(a: &RowData, b: &RowData) -> Ordering {
    b.prompted_at
        .cmp(&a.prompted_at)
        .then_with(|| b.id.cmp(&a.id))
        .then_with(|| a.host.cmp(&b.host))
}

impl OrderedRows {
    pub(super) fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    pub(super) fn first(&self) -> Option<&Rc<RowData>> {
        Some(&self.nodes.first()?.rows.first()?.row)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Rc<RowData>> {
        self.nodes
            .iter()
            .flat_map(|node| node.rows.iter().map(|keyed| &keyed.row))
    }

    pub(super) fn get(&self, index: usize) -> Option<&Rc<RowData>> {
        self.at(index).map(|keyed| &keyed.row)
    }

    pub(super) fn key(&self, index: usize) -> Option<u64> {
        self.at(index).map(|keyed| keyed.key)
    }

    fn at(&self, index: usize) -> Option<&Keyed> {
        let node = self.ends.partition_point(|end| *end <= index);
        self.nodes.get(node)?.rows.get(index - self.start(node))
    }

    fn start(&self, node: usize) -> usize {
        node.checked_sub(1).map_or(0, |before| self.ends[before])
    }

    fn count_from(&mut self, node: usize) {
        self.ends.truncate(node);
        let mut end = self.start(node);
        for node in &self.nodes[node..] {
            end += node.rows.len();
            self.ends.push(end);
        }
    }

    pub(super) fn insert(&mut self, row: Rc<RowData>) {
        let node = self.node_of(&row);
        let row = Keyed::new(row);
        let Some(target) = self.nodes.len().checked_sub(1).map(|last| node.min(last)) else {
            self.nodes.push(Rc::new(Node { rows: vec![row] }));
            self.count_from(0);
            return;
        };
        let rows = &mut Rc::make_mut(&mut self.nodes[target]).rows;
        let offset = rows.partition_point(|known| newest_first(&known.row, &row.row).is_lt());
        rows.insert(offset, row);
        if rows.len() > 2 * NODE_ROWS {
            let rows = rows.split_off(NODE_ROWS);
            self.nodes.insert(target + 1, Rc::new(Node { rows }));
        }
        self.count_from(target);
    }

    pub(super) fn remove(&mut self, row: &RowData) {
        let at = self.position(row);
        let rows = &mut Rc::make_mut(&mut self.nodes[at.node]).rows;
        rows.remove(at.offset);
        if rows.is_empty() {
            self.nodes.remove(at.node);
        } else if self
            .nodes
            .get(at.node + 1)
            .is_some_and(|next| next.rows.len() + self.nodes[at.node].rows.len() <= NODE_ROWS)
        {
            let next = self.nodes.remove(at.node + 1);
            Rc::make_mut(&mut self.nodes[at.node])
                .rows
                .extend(next.rows.iter().cloned());
        }
        self.count_from(at.node);
    }

    pub(super) fn replace(&mut self, old: &RowData, new: Rc<RowData>) -> bool {
        if newest_first(old, &new).is_eq() {
            let at = self.position(old);
            Rc::make_mut(&mut self.nodes[at.node]).rows[at.offset].row = new;
            return false;
        }
        let before = self.index(&self.position(old));
        self.remove(old);
        self.insert(Rc::clone(&new));
        before != self.index(&self.position(&new))
    }

    const fn cursor(&self) -> Cursor<'_> {
        Cursor {
            nodes: self.nodes.as_slice(),
            offset: 0,
            index: 0,
        }
    }

    pub(super) fn edits_since(&self, old: &Self, start: usize, edits: &mut Edits) {
        let (mut old, mut new) = (old.cursor(), self.cursor());
        loop {
            let index = start + new.index;
            let leads = old.leads() == new.leads();
            if let (Some(before), Some(after)) = (old.whole_node(), new.whole_node())
                && Rc::ptr_eq(before, after)
            {
                if !leads {
                    edits.revise(index);
                }
                old.skip_node();
                new.skip_node();
                continue;
            }
            let order = match (old.row(), new.row()) {
                (None, None) => return,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(before), Some(after)) => {
                    let order = newest_first(before, after);
                    if order.is_eq() && !(leads && Rc::ptr_eq(before, after)) {
                        edits.revise(index);
                    }
                    order
                }
            };
            if order.is_le() {
                old.step();
            } else {
                edits.replace(index, 0, 1);
            }
            if order.is_ge() {
                new.step();
            } else {
                edits.replace(index, 1, 0);
            }
        }
    }

    pub(super) fn find(&self, row: &RowData) -> Option<usize> {
        let node = self.node_of(row);
        let offset = self
            .nodes
            .get(node)?
            .rows
            .binary_search_by(|known| newest_first(&known.row, row))
            .ok()?;
        Some(self.start(node) + offset)
    }

    fn node_of(&self, row: &RowData) -> usize {
        self.nodes
            .partition_point(|node| newest_first(node.last(), row).is_lt())
    }

    fn position(&self, row: &RowData) -> Position {
        let node = self.node_of(row);
        let offset = self
            .nodes
            .get(node)
            .and_then(|node| {
                node.rows
                    .binary_search_by(|known| newest_first(&known.row, row))
                    .ok()
            })
            .unwrap_or_else(|| {
                unreachable!(
                    "invariant: thread {} of {} is in the group that lists it",
                    row.id, row.host
                )
            });
        Position { node, offset }
    }

    fn index(&self, at: &Position) -> usize {
        self.start(at.node) + at.offset
    }
}

impl PartialEq for OrderedRows {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}
