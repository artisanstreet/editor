use crate::conversation::fold::RowKey;
use crate::conversation::presentation::PresentationScope;
use aqua_ui::collection::SelectionSourceBatch;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::Arc;

type SettledRows = RefCell<HashMap<RowKey, u64>>;

pub struct RowOwner {
    pub(crate) admitted: Cell<bool>,
    pub(crate) motion: RefCell<super::motion::RowMotion>,
    pub(crate) reveal: RefCell<Option<Rc<RefCell<super::reveal::MountedReveal>>>>,
    pub(crate) sources: RefCell<crate::conversation::content::SourceOwners>,
    settled: RefCell<Weak<SettledRows>>,
    pub(crate) questions: RefCell<crate::conversation::questions::QuestionCollection>,
    pub(crate) batches: RefCell<super::resources::ResourceBatches>,
    pub(crate) source_ids:
        RefCell<HashMap<super::resources::ResourceKey, aqua_text::document::SelectionSourceId>>,
    pub(crate) stored_leaf: RefCell<Option<Rc<crate::conversation::stored::StoredLeafLease>>>,
    pub(crate) inline_leaf: RefCell<Option<editor_ui::markdown::presenter::LeafLease>>,
    cleanup: Rc<RefCell<Vec<Arc<SelectionSourceBatch>>>>,
    identity: Option<(RowKey, PresentationScope)>,
}

impl std::fmt::Debug for RowOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowOwner").finish_non_exhaustive()
    }
}

impl Default for RowOwner {
    fn default() -> Self {
        Self {
            admitted: Cell::new(false),
            motion: RefCell::new(super::motion::RowMotion::default()),
            reveal: RefCell::new(None),
            sources: RefCell::new(crate::conversation::content::SourceOwners::default()),
            settled: RefCell::default(),
            questions: RefCell::new(crate::conversation::questions::QuestionCollection::default()),
            batches: RefCell::new(super::resources::ResourceBatches::default()),
            source_ids: RefCell::new(HashMap::new()),
            stored_leaf: RefCell::new(None),
            inline_leaf: RefCell::new(None),
            cleanup: Rc::default(),
            identity: None,
        }
    }
}

impl Drop for RowOwner {
    fn drop(&mut self) {
        self.cleanup
            .borrow_mut()
            .extend(self.batches.get_mut().take_releases());
    }
}

impl RowOwner {
    pub fn identity(&self) -> Option<(&RowKey, &PresentationScope)> {
        self.identity.as_ref().map(|(key, scope)| (key, scope))
    }

    pub(super) fn track_settled(&self, rows: &Rc<SettledRows>) {
        *self.settled.borrow_mut() = Rc::downgrade(rows);
    }

    pub(super) fn invalidate_revision(&self) {
        if let Some((key, _)) = self.identity()
            && let Some(settled) = self.settled.borrow().upgrade()
        {
            settled.borrow_mut().remove(key);
        }
    }

    pub(crate) fn retain_batches(&self, keep: &HashSet<super::resources::ResourceKey>) {
        self.cleanup
            .borrow_mut()
            .extend(self.batches.borrow_mut().retain_deferred(keep));
        self.source_ids
            .borrow_mut()
            .retain(|key, _| keep.contains(key));
    }
}

#[derive(Default)]
pub struct RowCache {
    scope: Option<PresentationScope>,
    rows: HashMap<RowKey, Rc<RowOwner>>,
    order: VecDeque<RowKey>,
    live: RefCell<Vec<Weak<RowOwner>>>,
    cleanup: Rc<RefCell<Vec<Arc<SelectionSourceBatch>>>>,
}

impl std::fmt::Debug for RowCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowCache").finish_non_exhaustive()
    }
}

impl RowCache {
    const CAPACITY: usize = 64;

    pub fn rebind(&mut self, scope: Option<PresentationScope>) {
        if self.scope != scope {
            self.rows.clear();
            self.order.clear();
            self.scope = scope;
        }
    }

    pub(crate) fn scope_is(&self, scope: &PresentationScope) -> bool {
        self.scope.as_ref() == Some(scope)
    }

    pub fn candidate(&self, key: &RowKey) -> Rc<RowOwner> {
        if let Some(owner) = self.rows.get(key) {
            return Rc::clone(owner);
        }
        let mut owner = RowOwner::default();
        owner.cleanup = Rc::clone(&self.cleanup);
        owner.identity = self
            .scope
            .as_ref()
            .map(|scope| (key.clone(), scope.clone()));
        let owner = Rc::new(owner);
        let mut live = self.live.borrow_mut();
        live.retain(|owner| owner.strong_count() > 0);
        live.push(Rc::downgrade(&owner));
        owner
    }

    pub fn live_owners(&self) -> Vec<Weak<RowOwner>> {
        let mut live = self.live.borrow_mut();
        live.retain(|owner| owner.strong_count() > 0);
        live.clone()
    }

    pub fn drain_cleanup(&self, app: &mut aqua::UiApp) {
        let released = std::mem::take(&mut *self.cleanup.borrow_mut());
        super::resources::release_batches(app, &released);
    }

    pub(super) fn selection_order(
        &self,
        source: aqua_text::document::SelectionSourceId,
    ) -> Option<Vec<u64>> {
        self.live
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find_map(|owner| owner.batches.borrow().selection_order(source))
            .or_else(|| super::resources::order_in(&*self.cleanup.borrow(), source))
    }

    pub fn commit(&mut self, key: RowKey, owner: Rc<RowOwner>) {
        self.order.retain(|cached| cached != &key);
        self.rows.insert(key.clone(), owner);
        self.order.push_back(key);
        while self.order.len() > Self::CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.rows.remove(&oldest);
            }
        }
    }

    pub fn retain_rows(&mut self, keys: &HashSet<RowKey>) {
        self.rows.retain(|key, _| keys.contains(key));
        self.order.retain(|key| keys.contains(key));
    }

    pub fn get(&self, key: &RowKey) -> Option<Rc<RowOwner>> {
        self.rows.get(key).cloned()
    }
}
