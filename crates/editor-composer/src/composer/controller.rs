use super::{
    attachment::{Attachments, PendingUpload, Source},
    draft_body::{DraftBody, DraftPath, SavedFile},
    draft_session::{DraftSession, LostKey, Submission, Timing, Unrecovered},
    file_upload::FileUploads,
    image_marks,
    mentions::Mentions,
    model_switch::{Compaction, SwitchChoice, SwitchPrompt},
    persistence::{DraftLease, DraftSessions, SessionEvent},
    picker::{self, Menu, PickerState},
    questionnaire::QuestionnairePanel,
    queue::{Direction, Editing, OpenMessage, Placement, Queue, Rewording},
};
use artisan_api::{
    BlobHash, CreateThread, EngineConfig, Item, ItemId, ItemKind, ProjectId, QueuedChange,
    QueuedMessage, RunId, SendMessage, SignInState, Status, Steer, TextContent, ThreadId,
};
use editor_core::{
    Core, HostData, HostId, HostInstance, LocalSend, NewThread, delivery::Delivery,
    runtime::runtime,
};
use editor_ui::text::editor::{Editor, ListKey, Mode};
use std::{cell::RefCell, collections::VecDeque, num::NonZeroUsize, path::PathBuf, rc::Rc};

const MAX_MESSAGE_TEXT_BYTES: usize = 32 * 1024 * 1024;
const MAX_LINKED_FILES: usize = 32;

#[derive(Debug, Default)]
enum ReclaimCancelled {
    #[default]
    Idle,
    Reclaiming {
        run: RunId,
        ids: Vec<ItemId>,
        pending: VecDeque<(ItemId, ReclaimedDraft)>,
    },
}

#[derive(Debug)]
enum ReclaimedDraft {
    Loading(Vec<BlobHash>),
    Ready(Box<DraftBody>),
}

enum TurnUpdate {
    Action(TurnCompletion),
    Draft {
        instance: HostInstance,
        generation: u64,
        item: ItemId,
        text: Result<String, editor_core::client::CopyContentError>,
    },
    Queued {
        instance: HostInstance,
        generation: u64,
        item: ItemId,
        message: Result<Box<SendMessage>, editor_core::client::CallError>,
    },
    Reworded {
        instance: HostInstance,
        generation: u64,
        rewording: Rewording,
        error: Option<editor_core::client::CallError>,
    },
}

#[derive(Debug)]
enum TurnCall {
    Stop,
    Continue,
    ClearGoal,
    Unpark(RunId, artisan_api::Timestamp),
    Compact,
    RemoveQueued(ItemId),
    PlaceQueued(Placement),
}

impl TurnCall {
    const fn action(&self) -> TurnAction {
        match self {
            Self::Stop => TurnAction::Stop,
            Self::Continue => TurnAction::Continue,
            Self::ClearGoal => TurnAction::ClearGoal,
            Self::Unpark(..) => TurnAction::Unpark,
            Self::Compact => TurnAction::Compact,
            Self::RemoveQueued(_) => TurnAction::RemoveQueued,
            Self::PlaceQueued(_) => TurnAction::PlaceQueued,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum TurnAction {
    Stop,
    Continue,
    ClearGoal,
    Unpark,
    Compact,
    RemoveQueued,
    PlaceQueued,
    RewordQueued,
    Permissions,
}
struct TurnCompletion {
    instance: HostInstance,
    generation: u64,
    thread: ThreadId,
    action: TurnAction,
    error: Option<TurnFailure>,
}

enum TurnFailure {
    Call(editor_core::client::CallError),
    Edit(editor_core::EditThreadError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerTarget {
    Thread {
        host: HostId,
        thread: ThreadId,
    },
    NewThread {
        host: HostId,
        project: Option<ProjectId>,
    },
}
impl ComposerTarget {
    pub fn host(&self) -> &HostId {
        match self {
            Self::Thread { host, .. } | Self::NewThread { host, .. } => host,
        }
    }
    pub fn scope(&self) -> String {
        match self {
            Self::Thread { thread, .. } => format!("thread:{thread}"),
            Self::NewThread { project, .. } => {
                format!("new:{}", project.as_ref().map_or("", ProjectId::as_str))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct DraftFile {
    pub key: u64,
    pub path: DraftPath,
    pub folder: bool,
}

fn open_draft(
    core: &Core,
    sessions: &mut DraftSessions,
    target: &ComposerTarget,
) -> Option<DraftLease> {
    let host = core.host(target.host())?;
    Some(sessions.open(
        host.id.clone(),
        host.instance(),
        target.scope(),
        host.client.clone(),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendState {
    Idle,
    AwaitingAttachments(Timing),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ForgeRetry {
    Armed,
    Spent,
}

pub struct Composer {
    pub target: ComposerTarget,
    pub editor: Rc<RefCell<Editor>>,
    pub questionnaire: QuestionnairePanel,
    pub(crate) strip: super::goal_strip::StripState,
    pub mentions: Mentions,
    pub picker: PickerState,
    pub config: Option<EngineConfig>,
    pub(crate) project: Option<ProjectId>,
    pub attachments: Option<Attachments>,
    held_images: Vec<(Source, String)>,
    pub files: Vec<DraftFile>,
    pub uploads: FileUploads,
    next_file_key: u64,
    pub file_shake: Option<(u64, web_time::Instant)>,
    parked: Vec<DraftBody>,
    pub notice: Option<editor_core::Problem>,
    pub(crate) switch_prompt: Option<SwitchPrompt>,
    pub refused: Option<SendRefusal>,
    pub(crate) queue: Queue,
    queued_opened: bool,
    send_state: SendState,
    pub session: Option<DraftLease>,
    host_instance: Option<HostInstance>,
    forge_retry: ForgeRetry,
    target_generation: u64,
    pub(crate) cancelling: bool,
    reclaim: ReclaimCancelled,
    failed_stops: Vec<ThreadId>,
    pub(crate) continuing: bool,
    turn_completions: Delivery<TurnUpdate>,
    edit_revision: u64,
    restore_revision: Option<u64>,
    shown_epoch: u64,
    lost_chips: Vec<(u64, LostKey)>,
    sending_images: Vec<Option<aqua_core::ImageRef>>,
    thumbnails: super::mentions::Thumbnails,
}

impl std::fmt::Debug for Composer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Composer")
            .field("target", &self.target)
            .field("host_instance", &self.host_instance)
            .field("target_generation", &self.target_generation)
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Drop for Composer {
    fn drop(&mut self) {
        self.hand_off_attachments();
    }
}

impl Composer {
    pub fn new(core: &Core, sessions: &mut DraftSessions, target: ComposerTarget) -> Self {
        let session = open_draft(core, sessions, &target);
        let mut editor = Editor::new("", Mode::Prompt);
        editor.set_disabled(
            session
                .as_ref()
                .is_none_or(|session| session.read(DraftSession::recovering)),
        );
        let host_instance = core.host(target.host()).map(HostData::instance);
        let attachments = core
            .host(target.host())
            .map(|host| Attachments::new(host.client.clone()));
        let picker = PickerState::for_target(core, target.host());
        let shown_epoch = session
            .as_ref()
            .map_or(0, |session| session.read(DraftSession::epoch));
        Self {
            target,
            editor: Rc::new(RefCell::new(editor)),
            questionnaire: QuestionnairePanel::default(),
            strip: super::goal_strip::StripState::default(),
            mentions: Mentions::default(),
            picker,
            config: None,
            project: None,
            attachments,
            held_images: Vec::new(),
            files: Vec::new(),
            uploads: FileUploads::default(),
            next_file_key: 0,
            file_shake: None,
            parked: Vec::new(),
            notice: None,
            switch_prompt: None,
            refused: None,
            queue: Queue::default(),
            queued_opened: false,
            send_state: SendState::Idle,
            session,
            host_instance,
            forge_retry: ForgeRetry::Armed,
            target_generation: 0,
            cancelling: false,
            reclaim: ReclaimCancelled::Idle,
            failed_stops: Vec::new(),
            continuing: false,
            turn_completions: Delivery::new(NonZeroUsize::MIN),
            edit_revision: 0,
            restore_revision: Some(0),
            shown_epoch,
            lost_chips: Vec::new(),
            sending_images: Vec::new(),
            thumbnails: super::mentions::Thumbnails::default(),
        }
    }

    pub fn set_target(
        &mut self,
        core: &Core,
        sessions: &mut DraftSessions,
        target: ComposerTarget,
    ) {
        if target == self.target
            && core.host(target.host()).map(HostData::instance) == self.host_instance
        {
            return;
        }
        self.hand_off_attachments();
        if let Some(session) = &self.session {
            session.flush();
        }
        self.parked.clear();
        self.questionnaire = QuestionnairePanel::default();
        self.strip = super::goal_strip::StripState::default();
        self.mentions = Mentions::default();
        self.picker = PickerState::for_target(core, target.host());
        self.target = target;
        self.target_generation = self.target_generation.wrapping_add(1);
        self.edit_revision = 0;
        self.cancelling = false;
        self.reclaim = ReclaimCancelled::Idle;
        self.continuing = false;
        {
            let mut editor = self.editor.borrow_mut();
            editor.set_text("");
            editor.set_disabled(false);
            editor.set_list_open(false);
            editor.set_suggestion(None);
            editor.set_tokenizer(None);
        }
        self.session = None;
        self.files.clear();
        self.file_shake = None;
        self.restore_revision = Some(0);
        self.notice = None;
        self.switch_prompt = None;
        self.refused = None;
        self.queue = Queue::default();
        self.queued_opened = false;
        self.send_state = SendState::Idle;
        self.config = None;
        self.project = None;
        self.host_instance = core.host(self.target.host()).map(HostData::instance);
        self.attachments = core
            .host(self.target.host())
            .map(|host| Attachments::new(host.client.clone()));
        let session = open_draft(core, sessions, &self.target);
        self.editor.borrow_mut().set_disabled(
            session
                .as_ref()
                .is_none_or(|session| session.read(DraftSession::recovering)),
        );
        self.shown_epoch = session
            .as_ref()
            .map_or(0, |session| session.read(DraftSession::epoch));
        self.lost_chips.clear();
        self.sending_images.clear();
        self.session = session;
    }

    fn hand_off_attachments(&mut self) {
        let mut uploads: Vec<PendingUpload> = std::mem::take(&mut self.held_images)
            .into_iter()
            .map(|(source, name)| PendingUpload::held(source, name))
            .collect();
        if self
            .attachments
            .as_ref()
            .is_some_and(Attachments::uploading)
        {
            let text = self.message_text();
            if let Some(attachments) = &mut self.attachments {
                uploads.extend(attachments.take_unfinished_in(&text));
            }
        }
        if uploads.is_empty() {
            return;
        }
        let session = self.session.as_ref().unwrap_or_else(|| {
            panic!(
                "invariant: composer for {} on Forge {} only accepts images while it has a draft session",
                self.target.scope(),
                self.target.host()
            )
        });
        session.adopt_images(uploads);
    }

    pub fn host_instance(&self) -> Option<HostInstance> {
        self.host_instance
    }

    pub(crate) fn matches_host(&self, host: &HostData) -> bool {
        self.host_instance == Some(host.instance())
    }

    pub fn generation(&self) -> u64 {
        self.target_generation
    }

    pub(crate) fn mount_editor(
        &self,
        event: impl Fn(editor_ui::text::mount::EditorEvent) + 'static,
    ) -> editor_ui::text::mount::EditorController {
        let thumbnails = self.live_thumbnails();
        editor_ui::text::mount::EditorController::from_shared(Rc::clone(&self.editor), event)
            .clipboard_text(move |selected| {
                let marks = thumbnails
                    .borrow()
                    .iter()
                    .map(|image| image.mark)
                    .collect::<Vec<_>>();
                image_marks::written(selected, &marks)
            })
    }

    pub fn turn_wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.turn_completions.wake_mailbox()
    }

    pub(crate) fn stop(&mut self, host: &HostData) -> Option<ThreadId> {
        self.turn_action(host, TurnCall::Stop)
    }

    pub(crate) fn take_failed_stops(&mut self) -> Vec<ThreadId> {
        std::mem::take(&mut self.failed_stops)
    }

    pub(crate) fn clear_goal(&mut self, host: &HostData) {
        self.turn_action(host, TurnCall::ClearGoal);
    }
    pub fn unpark(&mut self, host: &HostData) {
        if let ComposerTarget::Thread { thread, .. } = &self.target
            && let Some(run) = host.runs.get(thread)
            && let Some(due) = host
                .threads
                .get(thread)
                .and_then(|thread| thread.parked_until)
        {
            self.turn_action(host, TurnCall::Unpark(run.id.clone(), due));
        }
    }

    pub(crate) fn continue_turn(&mut self, host: &HostData) {
        self.turn_action(host, TurnCall::Continue);
    }

    fn turn_action(&mut self, host: &HostData, call: TurnCall) -> Option<ThreadId> {
        let ComposerTarget::Thread { thread, .. } = &self.target else {
            return None;
        };
        if self.host_instance != Some(host.instance()) {
            return None;
        }
        match call {
            TurnCall::Stop if self.cancelling => return None,
            TurnCall::Continue if self.continuing => return None,
            TurnCall::Stop => {
                self.cancelling = true;
                if let Some(stopping) = host.runs.get(thread) {
                    match &mut self.reclaim {
                        ReclaimCancelled::Idle => {
                            self.reclaim = ReclaimCancelled::Reclaiming {
                                run: stopping.id.clone(),
                                ids: Vec::new(),
                                pending: VecDeque::new(),
                            };
                        }
                        ReclaimCancelled::Reclaiming { run, .. } => {
                            run.clone_from(&stopping.id);
                        }
                    }
                }
            }
            TurnCall::Continue => {
                self.continuing = true;
                if matches!(&self.reclaim, ReclaimCancelled::Reclaiming { pending, .. } if pending.is_empty())
                {
                    self.reclaim = ReclaimCancelled::Idle;
                }
            }
            TurnCall::ClearGoal
            | TurnCall::Unpark(..)
            | TurnCall::Compact
            | TurnCall::RemoveQueued(_)
            | TurnCall::PlaceQueued(_) => {}
        }
        let thread = thread.clone();
        let client = host.client.clone();
        let instance = host.instance();
        let generation = self.target_generation;
        let delivery = self.turn_completions.sender();
        let issued = thread.clone();
        let action = call.action();
        runtime().spawn(async move {
            let result = match call {
                TurnCall::Stop => client.cancel(&thread).await,
                TurnCall::Unpark(run, due) => client.cancel_restart(&thread, &run, due).await,
                TurnCall::Continue => client.continue_turn(&thread).await,
                TurnCall::ClearGoal => client.clear_goal(&thread).await,
                TurnCall::RemoveQueued(item) => client.remove_queued(&thread, &item).await,
                TurnCall::PlaceQueued(Placement { item, before }) => {
                    client
                        .change_queued(&thread, &item, &QueuedChange::Place { before })
                        .await
                }
                TurnCall::Compact => client
                    .send_message(
                        &thread,
                        &SendMessage {
                            id: ItemId::new(),
                            text: "/compact".to_owned(),
                            images: Vec::new(),
                            config: None,
                            draft: None,
                            steer: Steer::Queue,
                        },
                    )
                    .await
                    .map(drop),
            };
            let error = result.err().map(TurnFailure::Call);
            delivery
                .offer(TurnUpdate::Action(TurnCompletion {
                    instance,
                    generation,
                    thread,
                    action,
                    error,
                }))
                .await;
        });
        matches!(action, TurnAction::Stop).then_some(issued)
    }

    pub(crate) fn apply_permissions(
        &self,
        host: &mut HostData,
        permissions: artisan_api::Permissions,
    ) {
        let ComposerTarget::Thread { thread, .. } = &self.target else {
            return;
        };
        if !self.matches_host(host)
            || host
                .threads
                .get(thread)
                .is_none_or(|known| known.config.permissions == permissions)
        {
            return;
        }
        let instance = host.instance();
        let generation = self.target_generation;
        let delivery = self.turn_completions.sender();
        let completed = thread.clone();
        host.edit_thread(
            thread,
            editor_core::ThreadEdit::Permissions(permissions),
            Box::new(move |result| {
                Box::pin(async move {
                    delivery
                        .offer(TurnUpdate::Action(TurnCompletion {
                            instance,
                            generation,
                            thread: completed,
                            action: TurnAction::Permissions,
                            error: result.err().map(TurnFailure::Edit),
                        }))
                        .await;
                })
            }),
        );
    }

    pub(crate) fn drain_turn_actions(&mut self, core: &Core) -> bool {
        let before = (self.cancelling, self.continuing, self.notice.clone());
        for update in self.turn_completions.drain() {
            let completion = match update {
                TurnUpdate::Action(completion) => completion,
                TurnUpdate::Queued {
                    instance,
                    generation,
                    item,
                    message,
                } => {
                    if self.addressed_by(core, instance, generation) {
                        self.open_queued(&item, message);
                    }
                    continue;
                }
                TurnUpdate::Reworded {
                    instance,
                    generation,
                    rewording,
                    error,
                } => {
                    if self.addressed_by(core, instance, generation)
                        && let Some(error) = error
                    {
                        self.recover_rewording(rewording, &error);
                    }
                    continue;
                }
                TurnUpdate::Draft {
                    instance,
                    generation,
                    item,
                    text,
                } => {
                    if self.addressed_by(core, instance, generation) {
                        self.finish_cancelled_draft(&item, text);
                    }
                    continue;
                }
            };
            if matches!(completion.action, TurnAction::Stop) && completion.error.is_some() {
                self.failed_stops.push(completion.thread.clone());
            }
            if core.host(self.target.host()).map(HostData::instance) != Some(completion.instance)
                || self.target_generation != completion.generation
                || !matches!(&self.target, ComposerTarget::Thread { thread, .. } if *thread == completion.thread)
            {
                continue;
            }
            match completion.action {
                TurnAction::Stop => {
                    self.cancelling = false;
                    if completion.error.is_some()
                        && matches!(&self.reclaim, ReclaimCancelled::Reclaiming { ids, .. } if ids.is_empty())
                    {
                        self.reclaim = ReclaimCancelled::Idle;
                    }
                }
                TurnAction::Continue => self.continuing = false,
                TurnAction::ClearGoal
                | TurnAction::Unpark
                | TurnAction::Compact
                | TurnAction::RemoveQueued
                | TurnAction::RewordQueued
                | TurnAction::Permissions => {}
                TurnAction::PlaceQueued => {
                    if completion.error.is_some() {
                        self.queue.forget_order();
                    }
                }
            }
            match &completion.error {
                Some(TurnFailure::Call(error)) => {
                    if let Some(problem) = turn_problem(completion.action, error) {
                        tracing::warn!(thread = %completion.thread, action = ?completion.action, error = %diagnostics::chain(error), "turn action failed");
                        self.notice = Some(problem);
                    }
                }
                Some(TurnFailure::Edit(error)) => {
                    tracing::warn!(thread = %completion.thread, action = ?completion.action, error = %diagnostics::chain(error), "turn action failed");
                    self.notice = Some(error.problem());
                    if let editor_core::ThreadEdit::Permissions(refused) = error.edit() {
                        self.restore_permissions(core, &completion.thread, *refused);
                    }
                }
                None => {}
            }
        }
        before != (self.cancelling, self.continuing, self.notice.clone())
    }

    fn addressed_by(&self, core: &Core, instance: HostInstance, generation: u64) -> bool {
        self.target_generation == generation
            && core.host(self.target.host()).map(HostData::instance) == Some(instance)
    }

    fn restore_permissions(
        &mut self,
        core: &Core,
        thread: &ThreadId,
        refused: artisan_api::Permissions,
    ) {
        let shown = core
            .host(self.target.host())
            .and_then(|host| host.threads.get(thread))
            .map(|known| known.config.permissions);
        if let (Some(config), Some(shown)) = (&mut self.config, shown)
            && config.permissions == refused
        {
            config.permissions = shown;
        }
    }

    pub fn draft_editable(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.read(|state| !state.sending() && !state.recovering()))
    }

    pub fn draft_restored(&self) -> bool {
        self.draft_editable()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.read(|state| state.is_loaded() || state.halted()))
    }

    pub(crate) fn metadata_ready(&self, host: &HostData) -> bool {
        match &self.target {
            ComposerTarget::Thread { thread, .. } => host.threads.contains_key(thread),
            ComposerTarget::NewThread { .. } => true,
        }
    }

    pub fn open_picker(&mut self, menu: Menu, host: &HostData) {
        if self.host_instance != Some(host.instance())
            || !self.metadata_ready(host)
            || !self.draft_editable()
        {
            return;
        }
        self.picker.menu = Some(menu);
        if menu == Menu::Project {
            self.picker.project_edges.reset();
        }
        if menu == Menu::Model {
            self.picker.open_serial += 1;
            self.picker.axis = None;
            self.picker.axis_cursor = None;
            self.picker.model_edges.reveal();
        }
        self.refresh_picker(host);
    }

    pub(crate) fn refresh_picker(&mut self, host: &HostData) {
        if self.host_instance != Some(host.instance()) {
            return;
        }
        let config = self.effective_config(host);
        self.picker.refresh(host, config.as_ref());
    }

    pub(crate) fn choose_model(
        &mut self,
        host: &HostData,
        engine: artisan_api::EngineId,
        id: &str,
    ) -> Option<EngineConfig> {
        if !self.matches_host(host) || !self.metadata_ready(host) || !self.draft_editable() {
            return None;
        }
        let config = self
            .picker
            .model_config(host, self.effective_config(host), engine, id)?;
        self.switch_to(host, config)
    }

    pub(crate) fn choose_axis(
        &mut self,
        host: &HostData,
        target: &super::model_hover::ModelTarget,
        axis: picker::Axis,
        index: usize,
    ) -> Option<EngineConfig> {
        if !self.matches_host(host) || !self.metadata_ready(host) || !self.draft_editable() {
            return None;
        }
        let current = self.effective_config(host);
        let chosen = current.as_ref().is_some_and(|config| {
            config
                .model
                .as_deref()
                .is_some_and(|id| target.is(config.engine, id))
        });
        let shown = self
            .picker
            .model_config(host, current, target.engine, &target.id)?;
        let model = picker::configured_model(host, &shown);
        let config = self
            .picker
            .axis_options(axis, &shown, model)
            .into_iter()
            .nth(index)?
            .apply;
        if chosen {
            self.config = Some(config.clone());
            self.edited();
            return Some(config);
        }
        self.switch_to(host, config)
    }

    fn switch_to(&mut self, host: &HostData, config: EngineConfig) -> Option<EngineConfig> {
        let prompt = match &self.target {
            ComposerTarget::Thread { thread, .. } => host.runs.get(thread).and_then(|run| {
                super::model_switch::prompt(run, host.engines.get(&run.engine), config.clone())
            }),
            ComposerTarget::NewThread { .. } => None,
        };
        if let Some(prompt) = prompt {
            self.picker.menu = None;
            self.switch_prompt = Some(prompt);
            return None;
        }
        self.config = Some(config.clone());
        self.edited();
        Some(config)
    }

    pub(crate) fn resolve_switch(
        &mut self,
        host: &HostData,
        choice: SwitchChoice,
    ) -> Option<EngineConfig> {
        let prompt = self.switch_prompt.take()?;
        if !self.matches_host(host) || !self.draft_editable() {
            return None;
        }
        match (choice, prompt.compaction) {
            (SwitchChoice::Cancel, _) => return None,
            (SwitchChoice::CompactFirst, Compaction::Available) => {
                self.turn_action(host, TurnCall::Compact);
            }
            (SwitchChoice::CompactFirst, Compaction::BusyRun) | (SwitchChoice::SwitchAnyway, _) => {
            }
        }
        self.config = Some(prompt.config.clone());
        self.edited();
        Some(prompt.config)
    }

    pub(crate) fn choose_project(&mut self, id: ProjectId) {
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.read(DraftSession::sending))
        {
            return;
        }
        self.project = Some(id);
        self.picker.menu = None;
        self.edited();
    }

    pub(crate) fn refresh_mentions(&mut self, host: &HostData) {
        if self.host_instance != Some(host.instance()) {
            return;
        }
        let engine = self.effective_config(host).map(|config| config.engine);
        let own = match &self.target {
            ComposerTarget::Thread { thread, .. } => Some(thread),
            ComposerTarget::NewThread { .. } => None,
        };
        self.mentions.refresh(host, engine, own);
        self.sync_mentions();
        if self.picker.menu == Some(Menu::Model) {
            self.refresh_picker(host);
        }
    }

    pub(crate) fn sync_mentions(&mut self) {
        let caret = {
            let editor = self.editor.borrow();
            (!editor.is_disabled()).then(|| editor.caret()).flatten()
        };
        if let Some(caret) = caret {
            self.mentions.sync(self.editor.borrow().text(), caret);
        } else {
            self.mentions.clear_trigger();
        }
        self.editor
            .borrow_mut()
            .set_list_open(!self.mentions.rows.is_empty());
    }

    pub(crate) fn mention_key(&mut self, key: ListKey) {
        if self.mentions.rows.is_empty() {
            return;
        }
        match key {
            ListKey::Up => self.mentions.up(),
            ListKey::Down => self.mentions.down(),
            ListKey::Dismiss => self.mentions.dismiss(),
            ListKey::Accept => {
                let replacement = {
                    let editor = self.editor.borrow();
                    self.mentions
                        .replacement(editor.text(), self.mentions.highlighted)
                };
                if let Some((range, text)) = replacement {
                    self.editor.borrow_mut().replace(range, &text);
                    self.edited();
                }
            }
        }
        self.sync_mentions();
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>) {
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.read(DraftSession::sending))
        {
            return;
        }
        for path in paths {
            let folder = path.is_dir();
            let image = !folder && shows_as_image(&path);
            if image {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                self.add_image(Source::Path(path), name);
            } else {
                let path = match DraftPath::try_from(path) {
                    Ok(path) => path,
                    Err(error) => {
                        self.notice = Some(editor_core::Problem::caused_by(
                            "This path can't be linked.",
                            &error,
                        ));
                        continue;
                    }
                };
                if self.link_path(path, folder) {
                    self.edited();
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn attach_paths(&mut self, host: &HostData, paths: Vec<PathBuf>) {
        if !self.draft_editable() {
            return;
        }
        for path in paths {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            if shows_as_image(&path) {
                self.add_image(Source::Path(path), name);
            } else {
                self.uploads
                    .start_from_path(self.target.clone(), host.client.clone(), name, path);
            }
        }
    }

    pub(crate) fn link_path(&mut self, path: DraftPath, folder: bool) -> bool {
        if let Some(existing) = self.files.iter().find(|file| file.path == path) {
            self.file_shake = Some((existing.key, web_time::Instant::now()));
            return false;
        }
        if self.files.len() >= MAX_LINKED_FILES {
            self.notice = Some(editor_core::Problem::new(format!(
                "A message can link at most {MAX_LINKED_FILES} files."
            )));
            return false;
        }
        let key = self.next_file_key;
        self.next_file_key = self.next_file_key.wrapping_add(1);
        self.files.push(DraftFile { key, path, folder });
        true
    }

    pub(crate) fn remove_image(&mut self, key: u64) {
        if !self.accepts_attachments() {
            return;
        }
        if let Some(index) = self.lost_chips.iter().position(|(chip, _)| *chip == key) {
            let (_, lost) = self.lost_chips.remove(index);
            if let Some(session) = &self.session {
                session.dismiss_lost(lost);
            }
        }
        let mark = image_marks::mark(key);
        if image_marks::marked(&self.message_text()).contains(&mark) {
            self.replace_marks(&[(mark, None)]);
        } else if let Some(attachments) = &mut self.attachments {
            attachments.remove(key);
        }
        self.edited();
    }

    fn message_text(&self) -> String {
        self.questionnaire
            .aside_text()
            .map_or_else(|| self.editor.borrow().text().to_owned(), str::to_owned)
    }

    fn replace_marks(&mut self, replacements: &[(char, Option<char>)]) {
        let replacement = |found: char| {
            replacements
                .iter()
                .find(|(mark, _)| *mark == found)
                .map(|(_, replacement)| *replacement)
        };
        if let Some(aside) = self.questionnaire.aside_text() {
            let text: String = aside
                .chars()
                .filter_map(|character| replacement(character).unwrap_or(Some(character)))
                .collect();
            self.questionnaire.restore_aside_text(&text);
            return;
        }
        let mut editor = self.editor.borrow_mut();
        let found: Vec<_> = editor
            .text()
            .char_indices()
            .filter_map(|(at, character)| {
                replacement(character)
                    .map(|replacement| (at..at + character.len_utf8(), replacement))
            })
            .collect();
        let selection = editor.selection();
        let reversed = editor.selection_reversed();
        let settled = |at: usize| {
            at - found
                .iter()
                .filter(|(range, replacement)| replacement.is_none() && range.end <= at)
                .map(|(range, _)| range.len())
                .sum::<usize>()
        };
        for (range, replacement) in found.iter().rev() {
            editor.replace(
                range.clone(),
                &replacement.map_or_else(String::new, String::from),
            );
        }
        if !found.is_empty() {
            editor.set_selection(settled(selection.start)..settled(selection.end), reversed);
        }
    }

    fn follow_marks(&mut self) {
        let Some(attachments) = &mut self.attachments else {
            return;
        };
        let replaced: Vec<_> = attachments
            .take_replaced()
            .into_iter()
            .map(|(mark, replacement)| (mark, Some(replacement)))
            .collect();
        if !replaced.is_empty() {
            self.replace_marks(&replaced);
        }
        let marks = image_marks::marked(&self.message_text());
        let Some(attachments) = &mut self.attachments else {
            return;
        };
        attachments.follow_text(&marks);
        let known = attachments.marks();
        let unknown: Vec<_> = marks
            .into_iter()
            .filter(|mark| !known.contains(mark))
            .map(|mark| (mark, None))
            .collect();
        if !unknown.is_empty() {
            self.replace_marks(&unknown);
        }
        self.refresh_thumbnails();
    }

    fn mark_latest_image(&mut self) {
        let Some(mark) = self
            .attachments
            .as_ref()
            .and_then(|attachments| attachments.items.last())
            .map(super::attachment::Attachment::mark)
        else {
            return;
        };
        if let Some(aside) = self.questionnaire.aside_text() {
            let text = format!("{aside}{mark}");
            self.questionnaire.restore_aside_text(&text);
        } else {
            let mut editor = self.editor.borrow_mut();
            let selection = editor.selection();
            editor.replace(selection, &mark.to_string());
        }
    }

    pub(crate) fn live_thumbnails(&self) -> super::mentions::Thumbnails {
        Rc::clone(&self.thumbnails)
    }

    fn refresh_thumbnails(&self) {
        let shown = self.thumbnails();
        if *self.thumbnails.borrow() != shown {
            self.thumbnails.replace(shown);
            self.editor.borrow_mut().retokenize();
        }
    }

    fn thumbnails(&self) -> Vec<super::mentions::Thumbnail> {
        self.attachments.as_ref().map_or_default(|attachments| {
            attachments
                .items
                .iter()
                .map(|item| super::mentions::Thumbnail {
                    mark: item.mark(),
                    image: item.preview.clone().map(Into::into),
                })
                .collect()
        })
    }

    pub(crate) fn sending(&self) -> Option<(String, Vec<super::mentions::Thumbnail>)> {
        let (text, images) = self.session.as_ref()?.read(|state| {
            state
                .sending_draft()
                .map(|draft| (draft.text.clone(), draft.images.len()))
        })?;
        let marks: Vec<_> = (0..images)
            .map(|index| image_marks::mark(index as u64))
            .collect();
        let shown: Vec<_> = marks.iter().copied().map(Some).collect();
        let thumbnails = marks
            .into_iter()
            .enumerate()
            .map(|(index, mark)| super::mentions::Thumbnail {
                mark,
                image: self.sending_images.get(index).cloned().flatten(),
            })
            .collect();
        Some((image_marks::drawn(&text, &shown), thumbnails))
    }

    pub fn remove_file(&mut self, key: u64) {
        if !self.draft_editable() {
            return;
        }
        let Some(index) = self.files.iter().position(|file| file.key == key) else {
            return;
        };
        self.files.remove(index);
        self.edited();
    }

    pub(crate) fn add_image(&mut self, source: Source, name: String) {
        if self.draft_busy() {
            self.held_images.push((source, name));
            return;
        }
        if !self.accepts_attachments() {
            return;
        }
        if self
            .attachments
            .as_mut()
            .is_some_and(|attachments| attachments.add(source, name))
        {
            self.mark_latest_image();
            self.edited();
        }
    }

    pub(crate) fn drain_attachments(
        &mut self,
        core: &Core,
        assets: &aqua::images::ImageAssets,
    ) -> bool {
        if core.host(self.target.host()).map(HostData::instance) != self.host_instance {
            return false;
        }
        if self
            .attachments
            .as_mut()
            .is_some_and(|attachments| attachments.drain(assets))
        {
            self.follow_marks();
            self.save();
            return true;
        }
        false
    }

    pub fn edited(&mut self) {
        self.send_state = SendState::Idle;
        self.follow_marks();
        self.save_edit();
    }

    pub(crate) fn save_edit(&mut self) {
        self.edit_revision = self.edit_revision.wrapping_add(1);
        self.save();
    }

    pub fn quote(&mut self, selection: &str) -> bool {
        if !self.draft_editable() {
            self.notice = Some(editor_core::Problem::new(
                "Wait for the message to finish sending before quoting into it.",
            ));
            return false;
        }
        let existing = self
            .questionnaire
            .aside_text()
            .map_or_else(|| self.editor.borrow().text().to_owned(), str::to_owned);
        let Some(combined) = super::quote::appended(&existing, selection) else {
            return false;
        };
        if !self.questionnaire.restore_aside_text(&combined) {
            self.editor.borrow_mut().set_text(&combined);
        }
        self.edited();
        true
    }

    pub fn reclaim_cancelled_item(&mut self, host: &HostData, item: &Item) -> bool {
        let ComposerTarget::Thread {
            host: target_host,
            thread,
        } = &self.target
        else {
            return false;
        };
        if *target_host != host.id
            || self.host_instance != Some(host.instance())
            || item.thread_id != *thread
            || item.parent_id.is_some()
            || item.status != Status::Cancelled
            || item.id.as_str().starts_with("answer-")
            || self.session.is_none()
        {
            return false;
        }
        let ItemKind::UserMessage {
            text,
            images,
            from_agent: None,
            ..
        } = &item.kind
        else {
            return false;
        };
        let ReclaimCancelled::Reclaiming { run, ids, pending } = &mut self.reclaim else {
            return false;
        };
        let queued_behind_stopped_run = host
            .runs
            .get(thread)
            .is_some_and(|stopping| stopping.id == *run && item.position > stopping.input_cutoff);
        if !queued_behind_stopped_run
            || (text.byte_len() == 0 && images.is_empty())
            || ids.contains(&item.id)
        {
            return false;
        }
        ids.push(item.id.clone());
        match text {
            TextContent::Inline(text) => pending.push_back((
                item.id.clone(),
                ReclaimedDraft::Ready(Box::new(DraftBody {
                    text: text.clone(),
                    images: images.clone(),
                    ..DraftBody::default()
                })),
            )),
            TextContent::Stored(source) => {
                pending.push_back((item.id.clone(), ReclaimedDraft::Loading(images.clone())));
                let item = item.id.clone();
                let source = source.clone();
                let instance = host.instance();
                let generation = self.target_generation;
                let client = host.client.clone();
                let delivery = self.turn_completions.sender();
                runtime().spawn(async move {
                    let text = client.copy_content(&source).await;
                    delivery
                        .offer(TurnUpdate::Draft {
                            instance,
                            generation,
                            item,
                            text,
                        })
                        .await;
                });
            }
        }
        self.restore_cancelled_drafts()
    }

    pub(crate) fn remove_queued(&mut self, host: &HostData, item: ItemId) {
        self.queue.remove(&item);
        self.turn_action(host, TurnCall::RemoveQueued(item));
    }

    fn queued_on<'host>(&self, host: &'host HostData) -> &'host [QueuedMessage] {
        match &self.target {
            ComposerTarget::Thread { thread, .. } => host.queued(thread),
            ComposerTarget::NewThread { .. } => &[],
        }
    }

    pub(crate) fn shown_queue(&self, host: &HostData) -> Vec<QueuedMessage> {
        self.queue.shown(self.queued_on(host))
    }

    pub(crate) fn place_queued(&mut self, host: &HostData, placement: Placement) {
        self.queue.place(self.queued_on(host), &placement);
        self.turn_action(host, TurnCall::PlaceQueued(placement));
    }

    pub(crate) fn nudge_queued(&mut self, host: &HostData, item: &ItemId, direction: Direction) {
        if let Some(placement) = self.queue.nudged(self.queued_on(host), item, direction) {
            self.place_queued(host, placement);
        }
    }

    pub(crate) fn edit_queued(&mut self, host: &HostData, item: ItemId) {
        let ComposerTarget::Thread { thread, .. } = &self.target else {
            return;
        };
        let thread = thread.clone();
        self.save_any_queued(host);
        self.queue.editing = Editing::Opening(item.clone());
        let client = host.client.clone();
        let instance = host.instance();
        let generation = self.target_generation;
        let delivery = self.turn_completions.sender();
        runtime().spawn(async move {
            let message = client.queued_message(&thread, &item).await.map(Box::new);
            delivery
                .offer(TurnUpdate::Queued {
                    instance,
                    generation,
                    item,
                    message,
                })
                .await;
        });
    }

    fn open_queued(
        &mut self,
        item: &ItemId,
        message: Result<Box<SendMessage>, editor_core::client::CallError>,
    ) {
        if !matches!(&self.queue.editing, Editing::Opening(opening) if opening == item) {
            return;
        }
        self.queue.editing = match message {
            Ok(message) => {
                self.queued_opened = true;
                let text = message.text.clone();
                Editing::Open(OpenMessage::new(message, &text))
            }
            Err(error) => {
                tracing::warn!(%item, error = %diagnostics::chain(&error), "read a queued message to edit it");
                self.notice = turn_problem(TurnAction::RewordQueued, &error);
                Editing::Closed
            }
        };
    }

    pub(crate) fn take_opened_queued(&mut self) -> bool {
        std::mem::take(&mut self.queued_opened)
    }

    pub(crate) fn discard_queued(&mut self, item: &ItemId) {
        if self.queue.edits(item) {
            self.queue.editing = Editing::Closed;
        }
    }

    pub(crate) fn save_queued(&mut self, host: &HostData, item: &ItemId) -> bool {
        let editing = self.queue.edits(item);
        if editing {
            self.save_any_queued(host);
        }
        editing
    }

    pub(crate) fn save_open_queued(&mut self, core: &Core) {
        if let Some(host) = core
            .host(self.target.host())
            .filter(|host| self.matches_host(host))
        {
            self.save_any_queued(host);
        }
    }

    fn save_any_queued(&mut self, host: &HostData) {
        let (Editing::Open(open), ComposerTarget::Thread { thread, .. }) = (
            std::mem::replace(&mut self.queue.editing, Editing::Closed),
            &self.target,
        ) else {
            return;
        };
        let Some(rewording) = open.rewording() else {
            return;
        };
        self.queue.reword(host.queued(thread), &rewording);
        let thread = thread.clone();
        let client = host.client.clone();
        let instance = host.instance();
        let generation = self.target_generation;
        let delivery = self.turn_completions.sender();
        runtime().spawn(async move {
            let change = QueuedChange::Text {
                text: rewording.text.clone(),
            };
            let error = client
                .change_queued(&thread, &rewording.original.id, &change)
                .await
                .err();
            if let Some(error) = &error {
                tracing::warn!(%thread, item = %rewording.original.id, error = %diagnostics::chain(error), "edit a queued message");
            }
            delivery
                .offer(TurnUpdate::Reworded {
                    instance,
                    generation,
                    rewording,
                    error,
                })
                .await;
        });
    }

    fn recover_rewording(&mut self, rewording: Rewording, error: &editor_core::client::CallError) {
        use artisan_api::{Failure, RunFailure};
        if self.queue.removed(&rewording.original.id) {
            return;
        }
        self.queue.forget_wording(&rewording.original.id);
        if matches!(
            error.refused(),
            Some(Failure::Run(RunFailure::NotQueued { .. }))
        ) {
            self.keep_unsent_rewording(rewording);
            return;
        }
        self.notice = turn_problem(TurnAction::RewordQueued, error);
        if matches!(self.queue.editing, Editing::Closed) {
            self.queued_opened = true;
            self.queue.editing =
                Editing::Open(OpenMessage::new(rewording.original, &rewording.text));
        } else {
            self.draft_rewording(rewording.text);
        }
    }

    fn keep_unsent_rewording(&mut self, rewording: Rewording) {
        self.notice = Some(editor_core::Problem::new(
            "The message left the queue before your edit was saved. Your edit is in the message box.",
        ));
        self.draft_rewording(rewording.text);
    }

    fn draft_rewording(&mut self, text: String) {
        self.merge_cancelled_draft(DraftBody {
            text,
            ..DraftBody::default()
        });
        self.restore_revision = None;
        self.save_edit();
    }

    fn follow_queue(&mut self, core: &Core) {
        let Some(host) = core
            .host(self.target.host())
            .filter(|host| self.matches_host(host))
        else {
            return;
        };
        let queued = self.queued_on(host);
        if let Some(rewording) = self.queue.follow(queued) {
            self.keep_unsent_rewording(rewording);
        }
    }

    fn finish_cancelled_draft(
        &mut self,
        item: &ItemId,
        text: Result<String, editor_core::client::CopyContentError>,
    ) {
        let ReclaimCancelled::Reclaiming { pending, .. } = &mut self.reclaim else {
            return;
        };
        let Some(index) = pending.iter().position(|(id, _)| id == item) else {
            return;
        };
        let (_, state) = pending
            .get_mut(index)
            .expect("invariant: the matching draft is queued");
        let ReclaimedDraft::Loading(images) = state else {
            unreachable!("invariant: cancelled draft {item} is loading when its text arrives");
        };
        match text {
            Ok(text) => {
                *state = ReclaimedDraft::Ready(Box::new(DraftBody {
                    text,
                    images: std::mem::take(images),
                    ..DraftBody::default()
                }));
            }
            Err(error) => {
                pending
                    .remove(index)
                    .expect("invariant: the failed draft is still queued");
                self.notice = Some(editor_core::Problem::detailed(
                    "Couldn't return the cancelled message to the composer.",
                    error.to_string(),
                ));
            }
        }
    }

    fn restore_cancelled_drafts(&mut self) -> bool {
        if !self.draft_editable() {
            return false;
        }
        let ReclaimCancelled::Reclaiming { pending, .. } = &mut self.reclaim else {
            return false;
        };
        let ready = pending
            .iter()
            .take_while(|(_, draft)| matches!(draft, ReclaimedDraft::Ready(_)))
            .count();
        if ready == 0 {
            return false;
        }
        let drafts: Vec<_> = pending.drain(..ready).collect();
        for (item, draft) in drafts {
            let ReclaimedDraft::Ready(draft) = draft else {
                unreachable!(
                    "invariant: cancelled draft {item} was ready when removed from the queue"
                );
            };
            self.merge_cancelled_draft(*draft);
        }
        self.edit_revision = self.edit_revision.wrapping_add(1);
        self.restore_revision = None;
        self.save();
        true
    }

    fn merge_cancelled_draft(&mut self, draft: DraftBody) {
        if !draft.images.is_empty()
            && self
                .attachments
                .as_ref()
                .is_none_or(|current| !current.has_room_for(draft.images.len()))
        {
            self.parked.push(draft);
            return;
        }
        let existing = self.message_text();
        if !draft.text.is_empty()
            && !existing.is_empty()
            && draft.text.len() + 2 > MAX_MESSAGE_TEXT_BYTES.saturating_sub(existing.len())
        {
            self.parked.push(draft);
            return;
        }
        let text = self.restore_images(&draft.text, draft.images);
        if !text.is_empty() {
            let combined = if existing.is_empty() {
                text
            } else {
                format!("{existing}\n\n{text}")
            };
            if !self.questionnaire.restore_aside_text(&combined) {
                self.editor.borrow_mut().set_text(&combined);
            }
        }
        self.follow_marks();
    }

    fn restore_images(&mut self, message: &str, images: Vec<BlobHash>) -> String {
        let Some(attachments) = &mut self.attachments else {
            return message.to_owned();
        };
        let marks: Vec<_> = images
            .into_iter()
            .map(|hash| attachments.restore(hash))
            .collect();
        image_marks::drawn(message, &marks)
    }

    #[must_use]
    pub fn drafting(&self) -> bool {
        !self.editor.borrow().text().is_empty()
            || !self.files.is_empty()
            || self
                .attachments
                .as_ref()
                .is_some_and(|attachments| !attachments.items.is_empty())
    }

    fn draft_body(&self) -> DraftBody {
        let (marks, images): (Vec<_>, Vec<_>) =
            self.attachments.as_ref().map_or_default(|attachments| {
                attachments
                    .items
                    .iter()
                    .filter_map(|item| Some((item.mark(), item.state.hash()?.clone())))
                    .unzip()
            });
        DraftBody {
            text: image_marks::written(&self.message_text(), &marks),
            images,
            files: self
                .files
                .iter()
                .map(|file| SavedFile {
                    path: file.path.clone(),
                    folder: file.folder,
                })
                .collect(),
            config: self.config.clone(),
            project: self.project.clone(),
            follow_ups: self.parked.clone(),
        }
    }

    pub fn save(&self) {
        let Some(session) = &self.session else {
            return;
        };
        let uploading = self
            .attachments
            .as_ref()
            .is_some_and(Attachments::uploading);
        session.queue_edit(self.draft_body(), self.shown_epoch, uploading);
    }

    pub fn release_if_host_gone(&mut self, core: &Core) -> bool {
        if core.host(self.target.host()).map(HostData::instance) == self.host_instance {
            return false;
        }
        self.release();
        true
    }

    pub fn release(&mut self) {
        self.hand_off_attachments();
        self.session = None;
        self.editor.borrow_mut().set_disabled(true);
    }

    pub fn sync(&mut self, core: &Core) -> Vec<SessionEvent> {
        if self.release_if_host_gone(core) {
            return Vec::new();
        }
        if let Some(host) = core.host(self.target.host()) {
            self.picker.refresh_settings(core, host);
        }
        self.follow_queue(core);
        let Some(session) = &mut self.session else {
            return Vec::new();
        };
        let live = core
            .host(self.target.host())
            .is_some_and(|host| host.status == editor_core::ConnectionStatus::Live);
        if !live {
            self.forge_retry = ForgeRetry::Armed;
        } else if self.forge_retry == ForgeRetry::Armed
            && session.read(DraftSession::waiting_on_forge)
        {
            self.forge_retry = ForgeRetry::Spent;
            session.retry();
        }
        let events = session.drain_events();
        let lost = session.read(|state| state.lost().to_vec());
        let unrecovered = session.take_unrecovered();
        let recovering = session.read(DraftSession::recovering);
        self.reconcile();
        self.settle_refusal(core);
        let mut adopted = Vec::new();
        for event in &events {
            match event {
                SessionEvent::Accepted { .. }
                | SessionEvent::HandedBack { .. }
                | SessionEvent::Changed => {}
                SessionEvent::ImageAdopted(image) => {
                    let hash = &image.hash;
                    if self.restore_revision != Some(self.edit_revision)
                        && let Some(attachments) = &mut self.attachments
                    {
                        let mark = attachments
                            .mark_for(hash)
                            .or_else(|| attachments.restore(hash.clone()));
                        adopted.extend(mark);
                    }
                }
            }
        }
        if !adopted.is_empty() {
            self.restore_adopted_marks(&adopted);
        }
        self.editor
            .borrow_mut()
            .set_disabled(self.questionnaire.sending.is_some() || recovering);
        if !unrecovered.is_empty() {
            self.notice = Some(editor_core::Problem::new(
                unrecovered
                    .iter()
                    .map(|unrecovered| match unrecovered {
                        Unrecovered::SetAside(path) => format!(
                            "A draft kept on this device couldn't be read. It was moved to {}.",
                            path.display()
                        ),
                        Unrecovered::Left(path) => format!(
                            "A draft kept on this device couldn't be read. It stays at {}, and this draft is kept beside it.",
                            path.display()
                        ),
                        Unrecovered::Unchecked(path) => format!(
                            "Artisan couldn't check {} for a draft kept on this device. Open this draft again to check once more.",
                            path.display()
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            ));
        }
        self.show_lost(lost);
        self.add_held_images();
        self.restore_cancelled_drafts();
        events
    }

    fn restore_adopted_marks(&mut self, adopted: &[char]) {
        let (Some(session), Some(attachments)) = (&self.session, &self.attachments) else {
            return;
        };
        let restored = session.read(|state| {
            let body = state.shown()?;
            let marks = body
                .images
                .iter()
                .map(|hash| attachments.mark_for(hash))
                .collect::<Vec<_>>();
            Some(image_marks::drawn(&body.text, &marks))
        });
        let Some(restored) = restored else {
            return;
        };
        let current = self.message_text();
        let additions = image_marks::additions(&current, &restored, adopted);
        if additions.is_empty() {
            return;
        }
        if self.questionnaire.aside_text().is_some() {
            let mut text = current;
            for (at, value) in additions.into_iter().rev() {
                text.insert_str(at, &value);
            }
            self.questionnaire.restore_aside_text(&text);
        } else {
            let mut editor = self.editor.borrow_mut();
            let selection = editor.selection();
            let reversed = editor.selection_reversed();
            let shifted = |at: usize| {
                at + additions
                    .iter()
                    .filter(|(start, _)| *start < at)
                    .map(|(_, value)| value.len())
                    .sum::<usize>()
            };
            for (at, value) in additions.iter().rev() {
                editor.replace(*at..*at, value);
            }
            editor.set_selection(shifted(selection.start)..shifted(selection.end), reversed);
        }
        self.follow_marks();
    }

    pub(crate) fn reconcile(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let (epoch, shown, parked, unreadable) = session.read(|state| {
            (
                state.epoch(),
                state.shown().cloned(),
                state.parked_beside_failed_send(),
                state.unreadable().map(ToString::to_string),
            )
        });
        if epoch != self.shown_epoch {
            self.shown_epoch = epoch;
            self.reset_input();
        }
        if self.restore_revision == Some(self.edit_revision)
            && let Some(body) = shown
        {
            self.restore_revision = None;
            if let Some(error) = unreadable {
                self.notice = Some(editor_core::Problem::detailed(
                    "Couldn't read this draft.",
                    error,
                ));
            } else if parked {
                self.notice = Some(editor_core::Problem::new(
                    "What you typed while sending is kept and comes back once this message is sent.",
                ));
            }
            self.restore_body(body);
        }
    }

    fn draft_busy(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.read(|state| state.sending() || state.recovering()))
    }

    fn add_held_images(&mut self) {
        if self.held_images.is_empty() || self.draft_busy() {
            return;
        }
        for (source, name) in std::mem::take(&mut self.held_images) {
            self.add_image(source, name);
        }
    }

    fn accepts_attachments(&mut self) -> bool {
        let Some((busy, epoch)) = self.session.as_ref().map(|session| {
            session.read(|state| (state.sending() || state.recovering(), state.epoch()))
        }) else {
            return false;
        };
        if busy {
            return false;
        }
        if epoch != self.shown_epoch {
            self.reconcile();
        }
        true
    }

    fn show_lost(&mut self, lost: Vec<super::draft_session::LostImage>) {
        let Some(attachments) = &mut self.attachments else {
            unreachable!(
                "invariant: composer for {} on Forge {} has its Forge's attachments while it has a draft session",
                self.target.scope(),
                self.target.host()
            );
        };
        self.lost_chips.retain(|(chip, key)| {
            let kept = lost.iter().any(|lost| lost.key == *key);
            if !kept {
                attachments.remove(*chip);
            }
            kept
        });
        for image in lost {
            if !self.lost_chips.iter().any(|(_, key)| *key == image.key) {
                let chip = attachments.add_failed(image.name, image.reason);
                self.lost_chips.push((chip, image.key));
            }
        }
    }

    fn reset_input(&mut self) {
        self.parked.clear();
        self.editor.borrow_mut().set_text("");
        if let Some(attachments) = &mut self.attachments {
            attachments.clear();
        }
        self.lost_chips.clear();
        self.files.clear();
        self.restore_revision = Some(self.edit_revision);
    }

    fn clear_input(&mut self) {
        self.config = None;
        self.reclaim = ReclaimCancelled::Idle;
        self.editor.borrow_mut().set_text("");
        if let Some(attachments) = &mut self.attachments {
            attachments.clear();
        }
        self.files.clear();
        self.restore_revision = None;
    }

    fn restore_body(&mut self, body: DraftBody) {
        self.parked = body.follow_ups;
        let text = self.restore_images(&body.text, body.images);
        if !self.questionnaire.restore_aside_text(&text) {
            self.editor.borrow_mut().set_text(&text);
        }
        self.follow_marks();
        self.config = body.config;
        self.project = body.project;
        self.files = body
            .files
            .into_iter()
            .map(|file| {
                let key = self.next_file_key;
                self.next_file_key = self.next_file_key.wrapping_add(1);
                DraftFile {
                    key,
                    path: file.path,
                    folder: file.folder,
                }
            })
            .collect();
    }

    pub fn project(&self, host: &HostData) -> Option<ProjectId> {
        match &self.target {
            ComposerTarget::NewThread { project, .. } => self
                .project
                .clone()
                .or_else(|| project.clone())
                .or_else(|| last_project(host)),
            ComposerTarget::Thread { .. } => self.project.clone(),
        }
    }

    pub(crate) fn effective_config(&self, host: &HostData) -> Option<EngineConfig> {
        match &self.target {
            ComposerTarget::Thread { thread, .. } => self
                .config
                .clone()
                .or_else(|| host.threads.get(thread).map(|thread| thread.config.clone())),
            ComposerTarget::NewThread { .. } => match self.config.clone() {
                Some(config) if config.model.is_none() => Some(config),
                Some(config) => available_config(host, config),
                None => remembered_config(host).or_else(|| default_config(host)),
            },
        }
        .map(|config| self.picker.curated_config(host, config))
    }

    pub fn placeholder(
        &self,
        host: &HostData,
        question: Option<&artisan_api::Question>,
        by_touch: bool,
    ) -> &'static str {
        match (&self.target, self.questionnaire.writing_answer(), question) {
            (_, true, None) => "Loading question…",
            (_, true, Some(question)) if question.options.is_empty() => {
                "Type your answer, then press Enter"
            }
            (_, true, Some(_)) => "Pick an answer above, or type your own",
            (_, false, _) if host.switch(editor_core::HostSwitch::Daemon) => "Send a message",
            (ComposerTarget::NewThread { .. }, false, _) => "What should we work on?",
            (ComposerTarget::Thread { thread, .. }, false, _) if host.steer_interrupts(thread) => {
                "Interrupt and steer"
            }
            (ComposerTarget::Thread { thread, .. }, false, _)
                if host.can_queue(thread) && !by_touch =>
            {
                "Steer the run, or Shift+Enter to queue"
            }
            (ComposerTarget::Thread { thread, .. }, false, _) if host.has_live_run(thread) => {
                "Steer the run"
            }
            (ComposerTarget::Thread { .. }, false, _) => "Reply",
        }
    }

    pub(crate) fn has_files(&self) -> bool {
        !self.files.is_empty() || self.uploads.shown(&self.target).next().is_some()
    }

    fn blocked(&self, host: &HostData) -> Option<&'static str> {
        if matches!(&self.target, ComposerTarget::Thread { thread, .. } if !host.threads.contains_key(thread))
        {
            return Some("Loading thread settings…");
        }
        let Some(session) = &self.session else {
            return Some("Draft unavailable");
        };
        if session.read(DraftSession::choosing_draft) {
            return Some("Choose which draft to keep first.");
        }
        if session.read(DraftSession::sending) {
            return Some("Sending…");
        }
        let items = self
            .attachments
            .as_ref()
            .map_or_default(|attachments| attachments.items.as_slice());
        if self.editor.borrow().text().trim().is_empty() && items.is_empty() && !self.has_files() {
            return Some("");
        }
        if items
            .iter()
            .any(|attachment| attachment.state.failure().is_some())
            || self.uploads.blocking(&self.target) == Some(SendRefusal::FileFailed)
        {
            return Some("Remove the attachments that failed");
        }
        if matches!(self.target, ComposerTarget::NewThread { .. }) && self.project(host).is_none() {
            return Some("Choose a project");
        }
        if self.effective_config(host).is_none() {
            return Some("Choose a model");
        }
        None
    }

    pub(crate) fn primary(&self, host: &HostData) -> (super::view::Primary, bool) {
        let working = match &self.target {
            ComposerTarget::Thread { thread, .. } => host.is_working(thread),
            ComposerTarget::NewThread { .. } => false,
        };
        if !working
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.read(DraftSession::sending))
        {
            return (super::view::Primary::Sending, true);
        }
        let ready = if self.questionnaire.writing_answer() {
            !self.editor.borrow().text().trim().is_empty()
        } else {
            self.blocked(host).is_none()
        };
        let can_continue = matches!(&self.target, ComposerTarget::Thread { thread, .. } if !self.questionnaire.writing_answer() && self.editor.borrow().text().trim().is_empty() && !self.has_files() && self.attachments.as_ref().is_none_or(|items| items.items.is_empty()) && host.can_continue(thread));
        if working && !ready {
            (super::view::Primary::Stop, self.cancelling)
        } else if !working && !ready && can_continue {
            (super::view::Primary::Continue, self.continuing)
        } else if ready && self.steer(host) == Steer::Interrupt {
            (super::view::Primary::InterruptSteer, false)
        } else {
            (super::view::Primary::Send, !ready)
        }
    }

    pub(crate) fn can_queue(&self, host: &HostData) -> bool {
        matches!(
            &self.target,
            ComposerTarget::Thread { thread, .. }
                if !self.questionnaire.writing_answer() && host.can_queue(thread)
        )
    }

    fn steer(&self, host: &HostData) -> Steer {
        match &self.target {
            ComposerTarget::Thread { thread, .. }
                if !self.questionnaire.writing_answer() && host.steer_interrupts(thread) =>
            {
                Steer::Interrupt
            }
            ComposerTarget::Thread { .. } | ComposerTarget::NewThread { .. } => Steer::Queue,
        }
    }

    fn settle_refusal(&mut self, core: &Core) {
        let Some(refused) = self.refused else {
            return;
        };
        let standing = core
            .host(self.target.host())
            .and_then(|host| self.readiness(host).err());
        if standing != Some(refused) {
            self.refused = None;
        }
    }

    pub(crate) fn refuse(&mut self, refusal: SendRefusal, timing: Timing) {
        self.send_state = match refusal {
            SendRefusal::ImageUploading | SendRefusal::FileUploading => {
                SendState::AwaitingAttachments(timing)
            }
            SendRefusal::Empty
            | SendRefusal::NoDraft
            | SendRefusal::ForgeReconnected
            | SendRefusal::DraftChanged
            | SendRefusal::AnsweringQuestion
            | SendRefusal::ThreadMissing
            | SendRefusal::AlreadySending
            | SendRefusal::ChoosingDraft
            | SendRefusal::DraftLoading
            | SendRefusal::ImageFailed
            | SendRefusal::FileFailed
            | SendRefusal::NoModel
            | SendRefusal::NoProject => SendState::Idle,
        };
        self.refused = match refusal {
            SendRefusal::Empty | SendRefusal::ImageUploading | SendRefusal::FileUploading => None,
            refusal @ (SendRefusal::NoDraft
            | SendRefusal::ForgeReconnected
            | SendRefusal::DraftChanged
            | SendRefusal::AnsweringQuestion
            | SendRefusal::ThreadMissing
            | SendRefusal::AlreadySending
            | SendRefusal::ChoosingDraft
            | SendRefusal::DraftLoading
            | SendRefusal::ImageFailed
            | SendRefusal::FileFailed
            | SendRefusal::NoModel
            | SendRefusal::NoProject) => Some(refusal),
        };
    }

    fn readiness(&self, host: &HostData) -> Result<(Vec<BlobHash>, EngineConfig), SendRefusal> {
        let Some(session) = &self.session else {
            return Err(SendRefusal::NoDraft);
        };
        if self.host_instance != Some(host.instance()) {
            return Err(SendRefusal::ForgeReconnected);
        }
        if session.read(DraftSession::epoch) != self.shown_epoch {
            return Err(SendRefusal::DraftChanged);
        }
        if self.questionnaire.writing_answer() {
            return Err(SendRefusal::AnsweringQuestion);
        }
        if matches!(&self.target, ComposerTarget::Thread { thread, .. } if !host.threads.contains_key(thread))
        {
            return Err(SendRefusal::ThreadMissing);
        }
        if session.read(DraftSession::choosing_draft) {
            return Err(SendRefusal::ChoosingDraft);
        }
        if session.read(DraftSession::sending) {
            return Err(SendRefusal::AlreadySending);
        }
        if session.awaiting_inline_image() {
            return Err(SendRefusal::ImageUploading);
        }
        if !session.read(DraftSession::sendable) {
            return Err(SendRefusal::DraftLoading);
        }
        if self.editor.borrow().text().trim().is_empty()
            && self.attachments.as_ref().is_none_or(|a| a.items.is_empty())
            && !self.has_files()
        {
            return Err(SendRefusal::Empty);
        }
        if let Some(refusal) = self.uploads.blocking(&self.target) {
            return Err(refusal);
        }
        let images = match &self.attachments {
            None => Vec::new(),
            Some(attachments) => match attachments.ready_hashes() {
                Some(images) => images,
                None if attachments.uploading() => return Err(SendRefusal::ImageUploading),
                None => return Err(SendRefusal::ImageFailed),
            },
        };
        let config = self.effective_config(host).ok_or(SendRefusal::NoModel)?;
        if matches!(self.target, ComposerTarget::NewThread { .. }) && self.project(host).is_none() {
            return Err(SendRefusal::NoProject);
        }
        Ok((images, config))
    }

    pub(crate) fn attachments_landed_for_waiting_send(&mut self) -> Option<Timing> {
        let SendState::AwaitingAttachments(timing) = self.send_state else {
            return None;
        };
        if self
            .session
            .as_ref()
            .is_some_and(DraftLease::awaiting_inline_image)
            || self.uploads.blocking(&self.target) == Some(SendRefusal::FileUploading)
            || self
                .attachments
                .as_ref()
                .is_some_and(Attachments::uploading)
        {
            return None;
        }
        self.send_state = SendState::Idle;
        if self.uploads.blocking(&self.target).is_some() {
            return None;
        }
        self.attachments
            .as_ref()
            .is_none_or(|attachments| attachments.ready_hashes().is_some())
            .then_some(timing)
    }

    pub fn send(&mut self, host: &HostData) -> Result<LocalSend, SendRefusal> {
        let receipt = host.send_receipt();
        let attempt = receipt.attempt();
        let accepted = self.submit(host, Timing::Now, Some(receipt))?;
        Ok(local_send(&accepted, attempt))
    }

    pub fn send_after_turn(&mut self, host: &HostData) -> Result<(), SendRefusal> {
        self.submit(host, Timing::AfterTurn, None).map(drop)
    }

    pub(crate) fn failed_timing(&self) -> Option<Timing> {
        self.session.as_ref()?.read(|state| {
            state
                .outgoing_submission()
                .filter(|_| state.send_failed())
                .map(|failed| failed.timing)
        })
    }

    fn submit(
        &mut self,
        host: &HostData,
        timing: Timing,
        receipt: Option<editor_core::SendReceipt>,
    ) -> Result<Submission, SendRefusal> {
        let (images, config) = self.readiness(host)?;
        self.refused = None;
        self.send_state = SendState::Idle;
        let (create, thread_config, settling, thread) = match &self.target {
            ComposerTarget::Thread { thread, .. } => (
                None,
                host.confirmed_thread(thread)
                    .map(|thread| thread.config.clone()),
                host.permissions_changing(thread),
                thread.clone(),
            ),
            ComposerTarget::NewThread { .. } => {
                let project_id = self.project(host).ok_or(SendRefusal::NoProject)?;
                let thread = ThreadId::new();
                (
                    Some(CreateThread {
                        id: thread.clone(),
                        project_id,
                        config: config.clone(),
                        title: None,
                        parent_thread_id: None,
                        spawned_by: None,
                    }),
                    Some(config.clone()),
                    false,
                    thread,
                )
            }
        };
        let marks = self.attachments.as_ref().map_or_default(Attachments::marks);
        let written = image_marks::written(self.editor.borrow().text().trim(), &marks);
        let text = if image_marks::only_lists_images(&written, images.len()) {
            ""
        } else {
            &written
        };
        let message = SendMessage {
            id: ItemId::new(),
            text: file_links(text, &self.files),
            images,
            config: (settling || thread_config.as_ref() != Some(&config)).then_some(config),
            draft: None,
            steer: self.steer(host),
        };
        self.save();
        let session = self.session.as_ref().ok_or(SendRefusal::NoDraft)?;
        let gate = host.post_gate(&thread);
        let accepted = session.submit(
            Submission {
                message,
                create,
                thread,
                timing,
            },
            gate,
            receipt,
        )?;
        self.sending_images = self
            .thumbnails()
            .into_iter()
            .map(|thumbnail| thumbnail.image)
            .collect();
        self.clear_input();
        Ok(accepted)
    }

    #[must_use]
    pub fn creating(&self) -> Option<ThreadId> {
        self.session
            .as_ref()?
            .read(|state| state.creating().cloned())
    }
}

fn local_send(submission: &Submission, attempt: editor_core::SendAttempt) -> LocalSend {
    LocalSend {
        attempt,
        thread: submission.thread.clone(),
        message: submission.message.id.clone(),
        text: submission.message.text.clone(),
        images: submission.message.images.clone(),
        create: submission.create.as_ref().map(|create| NewThread {
            project: create.project_id.clone(),
            config: create.config.clone(),
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SendRefusal {
    #[error("This message's draft isn't open. Open the thread again, then send it.")]
    NoDraft,
    #[error("This Forge reconnected since the message was written. Try again in a moment.")]
    ForgeReconnected,
    #[error("This draft changed since it was shown. Check it, then send it again.")]
    DraftChanged,
    #[error("A question is being answered. Send the answer first.")]
    AnsweringQuestion,
    #[error("This thread isn't on this Forge.")]
    ThreadMissing,
    #[error("This message is already being sent.")]
    AlreadySending,
    #[error("Choose which draft to keep first.")]
    ChoosingDraft,
    #[error("This draft is still loading. Try again once it has loaded.")]
    DraftLoading,
    #[error("This message has nothing to send. Type it again, then send it.")]
    Empty,
    #[error("This message is sent once its images are ready.")]
    ImageUploading,
    #[error("An image couldn't be uploaded. Remove it or try it again.")]
    ImageFailed,
    #[error("This message is sent once its files are uploaded.")]
    FileUploading,
    #[error("A file couldn't be attached. Remove it, then send the message again.")]
    FileFailed,
    #[error("Choose a model, then send it again.")]
    NoModel,
    #[error("Choose a project, then send it again.")]
    NoProject,
}

fn file_links(text: &str, files: &[DraftFile]) -> String {
    if files.is_empty() {
        return text.to_owned();
    }
    let links = files
        .iter()
        .map(|file| {
            let slash = if file.folder { "/" } else { "" };
            let name = file.path.name();
            markdown_link(&format!("{name}{slash}"), file.path.as_str())
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        links
    } else {
        format!("{text}\n\n{links}")
    }
}

fn markdown_link(label: &str, destination: &str) -> String {
    let mut link = String::from("[");
    for character in label.chars() {
        match character {
            '\n' | '\r' => link.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '|' | '&' | '!' => {
                link.push('\\');
                link.push(character);
            }
            other => link.push(other),
        }
    }
    link.push_str("](<");
    let mut characters = destination.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\n' => link.push_str("%0A"),
            '\r' => link.push_str("%0D"),
            '<' | '>' => {
                link.push('\\');
                link.push(character);
            }
            '\\' if characters.peek().is_some_and(char::is_ascii_punctuation) => {
                link.push_str("\\\\");
            }
            other => link.push(other),
        }
    }
    link.push_str(">)");
    link
}

fn last_project(host: &HostData) -> Option<ProjectId> {
    let id = ProjectId(
        host.setting(artisan_api::LAST_PROJECT_KEY)?
            .as_str()?
            .to_owned(),
    );
    host.projects
        .get(&id)
        .is_some_and(|project| !project.removed)
        .then_some(id)
}

fn remembered_config(host: &HostData) -> Option<EngineConfig> {
    let mut config = host.settings.default_engine_config()?.clone();
    if let Some(saved) = config
        .model
        .as_deref()
        .and_then(|model| host.settings.saved_model_config(config.engine, model))
    {
        config = saved.clone();
    }
    available_config(host, config)
}

fn available_config(host: &HostData, mut config: EngineConfig) -> Option<EngineConfig> {
    let status = picker::available_engine(host, config.engine)?;
    if config.model.is_none() {
        config.model = recommended_model(status);
    }
    if let Some(id) = &config.model {
        status
            .models
            .iter()
            .find(|model| &model.id == id)?
            .fit(&mut config);
    }
    Some(config)
}

fn default_config(host: &HostData) -> Option<EngineConfig> {
    let status = host
        .engines
        .keys()
        .filter_map(|engine| picker::available_engine(host, *engine))
        .min_by_key(|status| !matches!(status.sign_in, SignInState::SignedIn { .. }))?;
    let mut config = EngineConfig::new(status.engine);
    config.model = recommended_model(status);
    config.effort = None;
    Some(config)
}

fn recommended_model(status: &artisan_api::EngineStatus) -> Option<String> {
    status
        .default_model
        .as_ref()
        .and_then(|id| status.models.iter().find(|model| &model.id == id))
        .or_else(|| status.models.first())
        .map(|model| model.id.clone())
}

fn turn_problem(
    action: TurnAction,
    error: &editor_core::client::CallError,
) -> Option<editor_core::Problem> {
    use artisan_api::{Failure, RunFailure};
    let headline = match (action, error.refused()) {
        (
            TurnAction::Continue,
            Some(Failure::Run(
                RunFailure::AlreadyWorking { .. } | RunFailure::NothingToContinue { .. },
            )),
        )
        | (TurnAction::ClearGoal, Some(Failure::Run(RunFailure::NoGoal { .. })))
        | (
            TurnAction::RemoveQueued | TurnAction::PlaceQueued,
            Some(Failure::Run(RunFailure::NotQueued { .. })),
        ) => return None,
        (TurnAction::Stop, _) => "Couldn't stop the run.",
        (TurnAction::Continue, _) => "Couldn't continue.",
        (TurnAction::ClearGoal, _) => "Couldn't clear the goal.",
        (TurnAction::Unpark, _) => "Couldn't cancel the pickup.",
        (TurnAction::Compact, _) => "Couldn't compact the conversation.",
        (TurnAction::RemoveQueued, _) => "Couldn't remove the queued message.",
        (TurnAction::PlaceQueued, _) => "Couldn't move the queued message.",
        (TurnAction::RewordQueued, _) => "Couldn't edit the queued message.",
        (TurnAction::Permissions, _) => "Couldn't change access.",
    };
    Some(editor_core::Problem::calling_forge(headline, error))
}

fn shows_as_image(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "apng"
                    | "avis"
                    | "bmp"
                    | "webp"
                    | "tif"
                    | "tiff"
                    | "ico"
                    | "avif"
                    | "heic"
                    | "heif"
            )
        })
}

#[cfg(test)]
#[path = "../../tests/composer/controller.rs"]
mod tests;
