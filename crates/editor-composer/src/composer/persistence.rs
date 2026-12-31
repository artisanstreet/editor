use super::attachment::PendingUpload;
use super::controller::SendRefusal;
use super::draft_body::DraftBody;
use super::draft_import::{Arrival, Imports};
use super::draft_session::{
    AdoptImageError, AdoptionKey, ArrivedImage, DraftHome, DraftSession, KeptDraft, LostKey,
    PostMessageError, Resumption, SAVE_DELAY, Shelving, Submission, Timing,
};
use super::shelf::{DraftId, DraftKeeper, OpenShelfError, Shelf};
use artisan_api::{BlobHash, Failure, ItemId, ProjectId, RunFailure, ThreadId, Timestamp};
use editor_core::{
    ForgeClient, HostData, HostId, Problem, SendReceipt, SendSettlement,
    config_file::UpdateConfigError, runtime::runtime,
};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    num::NonZeroUsize,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

#[derive(Clone, Debug)]
pub enum SessionEvent {
    Changed,
    Accepted { thread: ThreadId, item: ItemId },
    HandedBack { thread: ThreadId, item: ItemId },
    ImageAdopted(Arc<ArrivedImage>),
}

struct Shared {
    state: DraftSession,
    viewers: Vec<Weak<Viewer>>,
    timer: Option<editor_core::runtime::AbortHandle>,
    version: u64,
    receipt: Option<SendReceipt>,
}

struct Inner {
    id: DraftId,
    keeper: Arc<Keeper>,
    saved: AtomicU64,
    shared: Mutex<Shared>,
    changed: watch::Sender<u64>,
    cancelled: CancellationToken,
}

struct Keeper {
    shelf: Shelf,
    writing: Mutex<()>,
    unkept: Mutex<Unkept>,
    wake: aqua::mailbox::Sender<()>,
}

#[derive(Default)]
struct Unkept {
    failures: BTreeMap<DraftId, UpdateConfigError>,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnkeptDrafts {
    pub count: usize,
    pub generation: u64,
    pub problem: Problem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnfinishedDraft {
    pub id: DraftId,
    pub home: DraftHome,
    pub project: Option<ProjectId>,
    pub summary: String,
    pub images: Vec<BlobHash>,
    pub edited_at: Timestamp,
}

impl Keeper {
    fn writing(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unkept(&self) -> MutexGuard<'_, Unkept> {
        self.unkept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        match self.wake.send(()) {
            Ok(())
            | Err(aqua::mailbox::SendError::Full(()) | aqua::mailbox::SendError::Closed(())) => {}
        }
    }

    fn settle(&self, id: &DraftId, result: Result<(), UpdateConfigError>) -> bool {
        let mut unkept = self.unkept();
        let kept = match result {
            Ok(()) => {
                unkept.failures.remove(id);
                true
            }
            Err(error) => {
                tracing::error!(
                    draft = %id,
                    error = %diagnostics::chain(&error),
                    "couldn't keep a draft on this device; holding it in memory"
                );
                unkept.failures.insert(id.clone(), error);
                unkept.generation = unkept.generation.wrapping_add(1);
                false
            }
        };
        drop(unkept);
        self.wake();
        kept
    }
}

impl Inner {
    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|poisoned| {
            panic!(
                "invariant: draft {} is not left half-updated by a panic: {poisoned}",
                self.id
            )
        })
    }
}

impl Viewer {
    fn events(&self) -> MutexGuard<'_, VecDeque<SessionEvent>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub struct DraftHandle(Arc<Inner>);

impl std::fmt::Debug for DraftHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftHandle")
            .field("id", &self.0.id)
            .finish_non_exhaustive()
    }
}

struct Viewer {
    events: Mutex<VecDeque<SessionEvent>>,
    wake: aqua::mailbox::Sender<()>,
}

pub struct DraftLease {
    handle: DraftHandle,
    viewer: Arc<Viewer>,
    wake: aqua::mailbox::Mailbox<()>,
}

impl std::fmt::Debug for DraftLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftLease")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl DraftLease {
    fn new(handle: DraftHandle) -> Self {
        let wake = aqua::mailbox::Mailbox::new(NonZeroUsize::MIN);
        let viewer = Arc::new(Viewer {
            events: Mutex::new(VecDeque::new()),
            wake: wake.sender(),
        });
        handle.0.shared().viewers.push(Arc::downgrade(&viewer));
        Self {
            handle,
            viewer,
            wake,
        }
    }

    pub const fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        &self.wake
    }

    pub(crate) fn awaiting_inline_image(&self) -> bool {
        self.handle.read(|state| {
            state.awaiting_inline_image()
                || self.viewer.events().iter().any(
                    |event| matches!(event, SessionEvent::ImageAdopted(image) if image.inline()),
                )
        })
    }

    pub(crate) fn queue_edit(&self, mut body: DraftBody, seen: u64) {
        let shared = self.handle.0.shared();
        if seen == shared.state.epoch() {
            for event in self.viewer.events().iter() {
                if let SessionEvent::ImageAdopted(image) = event {
                    image.include(&mut body);
                }
            }
        }
        self.handle.queue_locked(shared, body, seen);
    }

    pub fn drain_events(&mut self) -> Vec<SessionEvent> {
        self.wake.drain();
        self.viewer.events().drain(..).collect()
    }
}

impl Shared {
    fn emit(&mut self, event: &SessionEvent) {
        self.viewers.retain(|viewer| {
            let Some(viewer) = viewer.upgrade() else {
                return false;
            };
            viewer.events().push_back(event.clone());
            match viewer.wake.send(()) {
                Ok(())
                | Err(
                    aqua::mailbox::SendError::Full(()) | aqua::mailbox::SendError::Closed(()),
                ) => true,
            }
        });
    }

    fn stop_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

impl std::ops::Deref for DraftLease {
    type Target = DraftHandle;
    fn deref(&self) -> &DraftHandle {
        &self.handle
    }
}

impl Drop for DraftLease {
    fn drop(&mut self) {
        self.handle.flush();
    }
}

pub struct DraftSessions {
    drafts: BTreeMap<DraftId, DraftHandle>,
    keeper: Arc<Keeper>,
    owner: DraftKeeper,
    imports: Imports,
    trouble: Option<Problem>,
    wake: aqua::mailbox::Mailbox<()>,
}

impl std::fmt::Debug for DraftSessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftSessions")
            .field("drafts", &self.drafts)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownOutcome {
    Saved,
    Incomplete { failed: usize, timed_out: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShutdownLimits {
    pub sending: Duration,
    pub device: Duration,
}

fn pending_shutdown() -> MutexGuard<'static, Vec<DraftHandle>> {
    static PENDING: OnceLock<Mutex<Vec<DraftHandle>>> = OnceLock::new();
    PENDING
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub async fn drain_pending(limits: ShutdownLimits) -> ShutdownOutcome {
    let drafts = std::mem::take(&mut *pending_shutdown());
    let deadline = editor_core::runtime::TimerInstant::now() + limits.sending;
    for draft in &drafts {
        let mut changed = draft.subscribe();
        while draft.read(DraftSession::working) {
            if editor_core::runtime::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                draft.0.cancelled.cancel();
                break;
            }
        }
    }
    let deadline = editor_core::runtime::TimerInstant::now() + limits.device;
    let mut failed = 0;
    let mut timed_out = 0;
    for draft in drafts {
        let saving = draft.save();
        match editor_core::runtime::timeout_at(deadline, saving).await {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => failed += 1,
            Ok(Err(stopped)) => {
                tracing::error!(
                    error = %diagnostics::chain(&stopped),
                    "saving a draft stopped before it finished"
                );
                failed += 1;
            }
            Err(_elapsed) => timed_out += 1,
        }
    }
    match (failed, timed_out) {
        (0, 0) => ShutdownOutcome::Saved,
        (failed, timed_out) => ShutdownOutcome::Incomplete { failed, timed_out },
    }
}

impl Drop for DraftSessions {
    fn drop(&mut self) {
        pending_shutdown().extend(
            std::mem::take(&mut self.drafts)
                .into_values()
                .filter(DraftHandle::unsettled),
        );
    }
}

impl DraftSessions {
    #[must_use]
    pub fn open(editor_dir: &Path, owner: DraftKeeper) -> Self {
        let shelf = Shelf::new(editor_dir, &owner);
        let wake = aqua::mailbox::Mailbox::new(NonZeroUsize::MIN);
        let keeper = Arc::new(Keeper {
            shelf: shelf.clone(),
            writing: Mutex::default(),
            unkept: Mutex::default(),
            wake: wake.sender(),
        });
        let (kept, trouble) = match shelf.open() {
            Ok(kept) => (kept, None),
            Err(error) => {
                tracing::error!(error = %diagnostics::chain(&error), "couldn't open the drafts kept on this device");
                let headline = match &error {
                    OpenShelfError::Read(_) => {
                        "Artisan couldn't read the drafts kept on this device.".to_owned()
                    }
                    OpenShelfError::SetAside { moved_to, .. } => format!(
                        "The drafts kept on this device couldn't be read. They were moved to {}.",
                        moved_to.display()
                    ),
                    OpenShelfError::Blocked { path, .. } => format!(
                        "The drafts kept on this device couldn't be read. They stay at {}, and new drafts can't be saved until that file is moved.",
                        path.display()
                    ),
                };
                (BTreeMap::new(), Some(Problem::caused_by(headline, &error)))
            }
        };
        let mut sessions = Self {
            drafts: BTreeMap::new(),
            keeper,
            owner,
            imports: Imports::new(wake.sender()),
            trouble,
            wake,
        };
        for (id, kept) in kept {
            sessions.insert(id, DraftSession::recovered(kept));
        }
        for draft in sessions.drafts.values() {
            let home = draft.read(|state| state.home().clone());
            let newest = sessions
                .in_composer(&home)
                .max_by_key(|draft| draft.read(DraftSession::edited_at))
                .map(|draft| draft.0.id.clone());
            for draft in sessions.in_composer(&home) {
                if Some(&draft.0.id) != newest.as_ref() {
                    draft.mutate(|shared| shared.state.shelve(Shelving::Stashed));
                }
            }
        }
        sessions.import_spool(editor_dir);
        sessions
    }

    fn import_spool(&mut self, editor_dir: &Path) {
        let spooled = super::draft_import::spooled(editor_dir);
        if spooled.is_empty() {
            return;
        }
        let mut saving = Vec::new();
        let mut origins = Vec::new();
        for spooled in spooled {
            let draft = self.place(spooled.kept);
            draft.adopt_images(spooled.images);
            saving.push(draft);
            origins.push(spooled.origin);
        }
        runtime().spawn(async move {
            for draft in saving {
                let mut changed = draft.subscribe();
                while draft.read(DraftSession::working) {
                    if changed.changed().await.is_err() {
                        break;
                    }
                }
                if !matches!(draft.save().await, Ok(true)) {
                    return;
                }
            }
            super::draft_import::discard_spool(&origins);
        });
    }

    fn place(&mut self, mut kept: KeptDraft) -> DraftHandle {
        let present: Vec<_> = self.in_composer(&kept.home).cloned().collect();
        let shown = present.iter().find(|draft| draft.leased()).cloned();
        if present
            .iter()
            .any(|draft| !draft.read(DraftSession::vacant))
        {
            kept.shelving = Shelving::Stashed;
        } else if let Some(shown) = shown {
            shown.mutate(|shared| shared.state.replace(kept.body));
            return shown;
        } else {
            for vacant in present {
                self.discard(&vacant.0.id);
            }
        }
        let placed = self.insert(DraftId::fresh(), DraftSession::recovered(kept));
        placed.publish(placed.0.shared());
        placed
    }

    fn insert(&mut self, id: DraftId, state: DraftSession) -> DraftHandle {
        let (changed, _) = watch::channel(0);
        let handle = DraftHandle(Arc::new(Inner {
            id: id.clone(),
            keeper: Arc::clone(&self.keeper),
            saved: AtomicU64::new(0),
            shared: Mutex::new(Shared {
                state,
                viewers: Vec::new(),
                timer: None,
                version: 0,
                receipt: None,
            }),
            changed,
            cancelled: CancellationToken::new(),
        }));
        self.drafts.insert(id, handle.clone());
        handle
    }

    fn in_composer(&self, home: &DraftHome) -> impl Iterator<Item = &DraftHandle> {
        self.drafts
            .values()
            .filter(move |draft| draft.read(|state| !state.stashed() && state.home() == home))
    }

    pub const fn wake_mailbox(&self) -> &aqua::mailbox::Mailbox<()> {
        &self.wake
    }

    #[must_use]
    pub const fn owner(&self) -> &DraftKeeper {
        &self.owner
    }

    #[must_use]
    pub fn shelf(&self) -> Shelf {
        self.keeper.shelf.clone()
    }

    pub const fn take_trouble(&mut self) -> Option<Problem> {
        self.trouble.take()
    }

    #[must_use]
    pub fn lease(&mut self, home: DraftHome, host: &HostData) -> DraftLease {
        self.drafts.retain(|_, draft| {
            draft.leased()
                || draft.unsettled()
                || !draft.read(|state| state.vacant() && state.body().is_empty())
        });
        let open = self.in_composer(&home).next().cloned();
        let handle = open.unwrap_or_else(|| {
            self.insert(
                DraftId::fresh(),
                DraftSession::new(home, artisan_api::now()),
            )
        });
        handle.resume(host);
        DraftLease::new(handle)
    }

    #[must_use]
    pub fn unfinished(&self, shown: Option<&DraftId>) -> Vec<UnfinishedDraft> {
        let mut unfinished: Vec<_> = self
            .drafts
            .iter()
            .filter(|(id, _)| Some(*id) != shown)
            .filter_map(|(id, draft)| {
                draft.read(|state| {
                    state.unfinished().then(|| UnfinishedDraft {
                        id: id.clone(),
                        home: state.home().clone(),
                        project: state.body().project.clone(),
                        summary: state.body().summary(),
                        images: state.body().summarized().images.clone(),
                        edited_at: state.edited_at(),
                    })
                })
            })
            .collect();
        unfinished.sort_by(|a, b| b.edited_at.cmp(&a.edited_at).then_with(|| b.id.cmp(&a.id)));
        unfinished
    }

    pub fn stash(&self, id: &DraftId) -> bool {
        let Some(draft) = self.drafts.get(id) else {
            return false;
        };
        let stashed = draft.mutate(|shared| {
            let ready = shared.state.body().has_content() && !shared.state.sending();
            if ready {
                shared.state.shelve(Shelving::Stashed);
            }
            ready
        });
        draft.flush();
        stashed
    }

    pub fn resume(&self, id: &DraftId, home: DraftHome) {
        let Some(resumed) = self.drafts.get(id) else {
            return;
        };
        for draft in self.in_composer(&home).filter(|draft| draft.0.id != *id) {
            draft.mutate(|shared| shared.state.shelve(Shelving::Stashed));
            draft.flush();
        }
        resumed.mutate(|shared| {
            shared.state.rehome(home);
            shared.state.shelve(Shelving::InComposer);
        });
        resumed.flush();
    }

    pub fn discard(&mut self, id: &DraftId) {
        if let Some(draft) = self.drafts.remove(id) {
            draft.mutate(|shared| {
                let home = shared.state.home().clone();
                shared.state = DraftSession::new(home, shared.state.edited_at());
            });
            draft.flush();
        }
    }

    pub fn import_from(&mut self, host: &HostData, home: &DraftHome) {
        self.imports.begin(host, home, &self.keeper.shelf);
    }

    pub fn drain(&mut self) {
        self.wake.drain();
        for Arrival {
            kept,
            client,
            scope,
            revision,
        } in self.imports.arrived()
        {
            let known = self
                .drafts
                .values()
                .any(|draft| draft.read(|state| *state.body() == kept.body));
            let draft = (!known).then(|| self.place(kept));
            runtime().spawn(async move {
                if let Some(draft) = draft
                    && !matches!(draft.save().await, Ok(true))
                {
                    return;
                }
                super::draft_import::clear_remote(&client, &scope, revision).await;
            });
        }
    }

    #[must_use]
    pub fn unkept(&self) -> Option<UnkeptDrafts> {
        let unkept = self.keeper.unkept();
        let first = unkept.failures.values().next()?;
        let count = unkept.failures.len();
        let headline = if count == 1 {
            "Artisan couldn't save your unsent draft to this device. Try again keeps it.".to_owned()
        } else {
            format!(
                "Artisan couldn't save {count} unsent drafts to this device. Try again keeps them."
            )
        };
        Some(UnkeptDrafts {
            count,
            generation: unkept.generation,
            problem: Problem::caused_by(headline, first),
        })
    }

    pub fn keep_unkept(&self) -> Option<UnkeptDrafts> {
        let failures = std::mem::take(&mut self.keeper.unkept().failures);
        for id in failures.into_keys() {
            if let Some(draft) = self.drafts.get(&id) {
                drop(draft.save());
            }
        }
        self.unkept()
    }
}

impl DraftHandle {
    #[must_use]
    pub fn id(&self) -> &DraftId {
        &self.0.id
    }

    fn leased(&self) -> bool {
        self.0
            .shared()
            .viewers
            .iter()
            .any(|viewer| viewer.strong_count() > 0)
    }

    fn unsettled(&self) -> bool {
        let shared = self.0.shared();
        shared.state.working() || self.0.saved.load(Ordering::Acquire) != shared.version
    }

    pub fn save(&self) -> editor_core::runtime::JoinHandle<bool> {
        let draft = self.clone();
        runtime().spawn_blocking(move || draft.save_now())
    }

    fn save_now(&self) -> bool {
        let keeper = &self.0.keeper;
        let writing = keeper.writing();
        let (version, kept) = {
            let shared = self.0.shared();
            (shared.version, shared.state.kept())
        };
        if self.0.saved.load(Ordering::Acquire) == version {
            return true;
        }
        let result = match kept {
            Some(kept) => keeper.shelf.keep(&self.0.id, kept),
            None => keeper.shelf.forget(&self.0.id),
        };
        let kept = keeper.settle(&self.0.id, result);
        if kept {
            self.0.saved.store(version, Ordering::Release);
        }
        drop(writing);
        kept
    }

    pub(crate) fn adopt_images(&self, uploads: Vec<PendingUpload>) {
        for mut upload in uploads {
            let key = self.mutate(|shared| shared.state.adopt(&mut upload));
            self.keep_adopted(key, upload);
        }
    }

    fn keep_adopted(&self, key: AdoptionKey, upload: PendingUpload) {
        let session = self.clone();
        let images = self.0.keeper.shelf.clone();
        runtime().spawn(async move {
            let kept = editor_core::runtime::spawn_blocking(move || {
                let bytes = upload.read().map_err(AdoptImageError::Read)?;
                let webp = super::encode::to_webp(&bytes).map_err(AdoptImageError::Convert)?;
                images.keep_image(&webp).map_err(AdoptImageError::Keep)
            })
            .await;
            let result = match kept {
                Ok(result) => result,
                Err(stopped) => Err(AdoptImageError::Task(stopped)),
            };
            session.mutate(|shared| {
                if let Some(image) = shared.state.adopted(key, result) {
                    shared.emit(&SessionEvent::ImageAdopted(Arc::new(image)));
                }
            });
            session.flush();
        });
    }

    pub(crate) fn dismiss_lost(&self, key: LostKey) {
        self.mutate(|shared| shared.state.dismiss_lost(key));
        self.flush();
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.0.changed.subscribe()
    }

    pub fn read<T>(&self, read: impl FnOnce(&DraftSession) -> T) -> T {
        read(&self.0.shared().state)
    }

    fn mutate<T>(&self, update: impl FnOnce(&mut Shared) -> T) -> T {
        let mut shared = self.0.shared();
        let sending = shared.state.in_flight_message();
        let updated = update(&mut shared);
        if let Some((thread, item)) = sending
            && shared.state.send_failed()
        {
            if let Some(receipt) = shared.receipt.take() {
                let problem = shared
                    .state
                    .error()
                    .unwrap_or_else(|| Problem::new("Couldn't send the message."));
                receipt.settle(SendSettlement::HandedBack(editor_core::HandBack::Failed(
                    problem,
                )));
            }
            shared.emit(&SessionEvent::HandedBack { thread, item });
        }
        self.publish(shared);
        updated
    }

    fn publish(&self, mut shared: MutexGuard<'_, Shared>) {
        shared.emit(&SessionEvent::Changed);
        shared.version = shared.version.wrapping_add(1);
        let version = shared.version;
        drop(shared);
        self.0.changed.send_replace(version);
    }

    pub fn queue(&self, body: DraftBody, seen: u64) {
        self.queue_locked(self.0.shared(), body, seen);
    }

    fn queue_locked(&self, mut shared: MutexGuard<'_, Shared>, body: DraftBody, seen: u64) {
        if !shared.state.queue(body, seen, artisan_api::now()) {
            return;
        }
        shared.stop_timer();
        let session = self.clone();
        let task = runtime().spawn(async move {
            editor_core::runtime::defer(SAVE_DELAY).await;
            drop(session.save());
        });
        shared.timer = Some(task.abort_handle());
        self.publish(shared);
    }

    pub(crate) fn flush(&self) {
        let dirty = {
            let mut shared = self.0.shared();
            shared.stop_timer();
            self.0.saved.load(Ordering::Acquire) != shared.version
        };
        if dirty {
            drop(self.save());
        }
    }

    pub fn submit(
        &self,
        host: HostId,
        client: ForgeClient,
        submission: Submission,
        receipt: Option<SendReceipt>,
    ) -> Result<Submission, SendRefusal> {
        let accepted = self.mutate(|shared| {
            shared.state.submit(host, submission)?;
            shared.receipt = receipt.map(|mut receipt| {
                receipt.bind();
                receipt
            });
            Ok(shared
                .state
                .outgoing_submission()
                .cloned()
                .expect("invariant: a message just submitted is the outgoing one"))
        })?;
        self.flush();
        self.post(client, accepted.clone());
        Ok(accepted)
    }

    fn resume(&self, host: &HostData) {
        let resumption = self.mutate(|shared| shared.state.resume(&host.id));
        match resumption {
            Resumption::Nothing => {}
            Resumption::HandedBack => self.flush(),
            Resumption::Post(submission) => self.post(host.client.clone(), *submission),
        }
    }

    fn post(&self, client: ForgeClient, submission: Submission) {
        let session = self.clone();
        let span = tracing::info_span!(
            "send_message",
            draft = %self.0.id,
            thread = %submission.thread,
            message = %submission.message.id
        );
        runtime().spawn(
            async move {
                let cancelled = session.0.cancelled.clone();
                tokio::select! {
                    biased;
                    () = cancelled.cancelled() => {}
                    () = session.perform(client, submission) => {}
                }
            }
            .instrument(span),
        );
    }

    async fn perform(&self, client: ForgeClient, submission: Submission) {
        let result = post(&client, &self.0.keeper.shelf, &submission).await;
        let accepted = result.is_ok();
        self.mutate(|shared| {
            shared.state.posted(result);
            if accepted {
                if let Some(receipt) = shared.receipt.take() {
                    receipt.settle(SendSettlement::Accepted);
                }
                shared.emit(&SessionEvent::Accepted {
                    thread: submission.thread,
                    item: submission.message.id,
                });
            }
        });
        self.flush();
    }
}

async fn post(
    client: &ForgeClient,
    shelf: &Shelf,
    request: &Submission,
) -> Result<(), PostMessageError> {
    if let Some(create) = &request.create {
        client
            .create_thread(create)
            .await
            .map_err(|source| PostMessageError::CreateThread {
                thread: request.thread.clone(),
                source,
            })?;
    }
    let mut supplied: HashSet<BlobHash> = HashSet::new();
    loop {
        let sent = match request.timing {
            Timing::Now => client
                .send_message(&request.thread, &request.message)
                .await
                .map(drop),
            Timing::AfterTurn => client
                .queue_message(&request.thread, &request.message)
                .await
                .map(drop),
        };
        let Err(source) = sent else {
            return Ok(());
        };
        if let Some(Failure::Run(RunFailure::ImageMissing { blob })) = source.refused()
            && supplied.insert(blob.clone())
            && supply_image(client, shelf, &request.message.id, blob.clone()).await?
        {
            continue;
        }
        return Err(PostMessageError::Send {
            thread: request.thread.clone(),
            message: request.message.id.clone(),
            source,
        });
    }
}

async fn supply_image(
    client: &ForgeClient,
    shelf: &Shelf,
    message: &ItemId,
    image: BlobHash,
) -> Result<bool, PostMessageError> {
    let (shelf, wanted) = (shelf.clone(), image.clone());
    let kept = editor_core::runtime::spawn_blocking(move || shelf.image(&wanted))
        .await
        .map_err(|source| PostMessageError::ReadTask {
            message: message.clone(),
            image: image.clone(),
            source,
        })?
        .map_err(|source| PostMessageError::ReadImage {
            message: message.clone(),
            image: image.clone(),
            source,
        })?;
    let Some(webp) = kept else {
        return Ok(false);
    };
    client
        .put_blob(webp)
        .await
        .map(|_| true)
        .map_err(|source| PostMessageError::SendImage {
            message: message.clone(),
            image,
            source,
        })
}

#[cfg(test)]
#[path = "../../tests/composer/persistence.rs"]
mod tests;
