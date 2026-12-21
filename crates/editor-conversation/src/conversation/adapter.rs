use super::controller::{Conversation, ScrollAction};
use super::fold::{self, Row, RowKey, RunSummary};
use super::shared::Shared;
use super::thread::{AnswerState, ItemUi};
use artisan_api::{Answer, Item, ItemId, LiveTarget, RunId, Seq};
use editor_core::Core;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use web_time::Instant;

#[derive(Debug, Clone)]
pub enum Action {
    OpenAgent(ItemId),
    OpenAgentThread(artisan_api::ThreadId),
    OpenThread {
        host: editor_core::HostId,
        thread: artisan_api::ThreadId,
    },
    ToggleWork {
        run: RunId,
        open: bool,
    },
    ToggleChain {
        id: ItemId,
        open: bool,
    },
    ToggleItem {
        id: ItemId,
        expanded: bool,
    },
    Answer {
        id: ItemId,
        answer: Answer,
    },
    Jump(Seq),
    JumpLatest,
    OpenMcpSettings,
    OpenEngineSettings(artisan_api::EngineId),
    RetryStoredPage {
        body: super::presentation::BodyKey,
        offset: u64,
    },
}

#[derive(Debug, Clone)]
pub struct ActionScope {
    scope: String,
    host: editor_core::HostId,
    instance: editor_core::HostInstance,
}

impl ActionScope {
    pub fn new(conversation: &Conversation) -> Option<Self> {
        Some(Self {
            scope: conversation.selection_scope()?,
            host: conversation.open.as_ref()?.0.clone(),
            instance: conversation.host_instance()?,
        })
    }

    pub fn bind(&self, action: Action) -> ScopedAction {
        ScopedAction {
            scope: self.scope.clone(),
            host: self.host.clone(),
            instance: self.instance,
            action,
        }
    }
}

#[derive(Debug)]
pub struct ScopedAction {
    scope: String,
    host: editor_core::HostId,
    instance: editor_core::HostInstance,
    action: Action,
}

impl ScopedAction {
    pub fn new(conversation: &Conversation, action: Action) -> Option<Self> {
        Some(ActionScope::new(conversation)?.bind(action))
    }

    #[must_use]
    pub fn screen_to_open(&self) -> Option<editor_core::Screen> {
        match &self.action {
            Action::OpenThread { host, thread } => Some(editor_core::Screen::Thread {
                host: host.clone(),
                thread: thread.clone(),
            }),
            Action::OpenAgentThread(thread) => Some(editor_core::Screen::Thread {
                host: self.host.clone(),
                thread: thread.clone(),
            }),
            Action::OpenMcpSettings => Some(editor_core::Screen::Settings(
                editor_core::SettingsPage::Extensions,
            )),
            Action::OpenEngineSettings(engine) => Some(editor_core::Screen::Settings(
                editor_core::SettingsPage::Engine(*engine),
            )),
            Action::OpenAgent(_)
            | Action::ToggleWork { .. }
            | Action::ToggleChain { .. }
            | Action::ToggleItem { .. }
            | Action::Answer { .. }
            | Action::Jump(_)
            | Action::JumpLatest
            | Action::RetryStoredPage { .. } => None,
        }
    }

    pub fn dispatch(
        self,
        conversation: &mut Conversation,
        stored: &mut super::stored::StoredConversation,
        core: &Core,
        reduce_motion: bool,
        now: Instant,
    ) -> bool {
        if conversation.selection_scope().as_deref() != Some(self.scope.as_str())
            || conversation.host_instance() != Some(self.instance)
            || !conversation.host_is_current(core)
        {
            return false;
        }
        match self.action {
            Action::OpenThread { .. }
            | Action::OpenAgentThread(_)
            | Action::OpenMcpSettings
            | Action::OpenEngineSettings(_) => false,
            Action::OpenAgent(id) => {
                let before = conversation.agent.clone();
                conversation.open_agent(core, Some(id));
                before != conversation.agent
            }
            Action::ToggleWork { run, open } => {
                let before = conversation.runs.get(&run).map(|run| run.open);
                conversation.toggle_work(core, &run, open, reduce_motion, now);
                before != conversation.runs.get(&run).map(|run| run.open)
            }
            Action::ToggleChain { id, open } => {
                let before = conversation
                    .view
                    .as_ref()
                    .and_then(|view| view.ui.get(&id))
                    .and_then(|ui| ui.chain_open)
                    .unwrap_or(false);
                conversation.toggle_chain(core, &id, open, reduce_motion, now);
                let after = conversation
                    .view
                    .as_ref()
                    .and_then(|view| view.ui.get(&id))
                    .and_then(|ui| ui.chain_open)
                    .unwrap_or(false);
                before != after
            }
            Action::ToggleItem { id, expanded } => {
                let before = conversation
                    .view
                    .as_ref()
                    .and_then(|view| view.ui.get(&id))
                    .and_then(|ui| ui.expanded)
                    .unwrap_or(false);
                if !reduce_motion
                    && before != expanded
                    && conversation
                        .view
                        .as_ref()
                        .and_then(|view| view.item(&id))
                        .and_then(super::activity::image_path)
                        .is_some()
                {
                    conversation.disclosures.start_disclosure(
                        &conversation.rows,
                        &conversation.row_heights,
                        RowKey::Item(id.clone()),
                        expanded,
                        now,
                    );
                }
                conversation.toggle_item(core, &id, expanded);
                let after = conversation
                    .view
                    .as_ref()
                    .and_then(|view| view.ui.get(&id))
                    .and_then(|ui| ui.expanded)
                    .unwrap_or(false);
                before != after
            }
            Action::Answer { id, answer } => {
                let before = conversation
                    .view
                    .as_ref()
                    .is_some_and(|view| view.answer_blocks(&id));
                conversation.answer(core, id.clone(), answer);
                let after = conversation
                    .view
                    .as_ref()
                    .is_some_and(|view| view.answer_blocks(&id));
                before != after
            }
            Action::Jump(position) => {
                let before = conversation.view.as_ref().map(|view| view.viewport.clone());
                conversation.jump(core, crate::conversation::viewport::Jump::To(position));
                before != conversation.view.as_ref().map(|view| view.viewport.clone())
            }
            Action::JumpLatest => {
                let before = conversation.view.as_ref().map(|view| view.viewport.clone());
                conversation.jump(core, crate::conversation::viewport::Jump::Latest);
                before != conversation.view.as_ref().map(|view| view.viewport.clone())
            }
            Action::RetryStoredPage { body, offset } => stored.retry_page(&body, offset),
        }
    }
}

#[derive(Debug)]
pub struct RowModel {
    pub row: Row,
    pub version: u64,
    pub items: HashMap<ItemId, Arc<Item>>,
    pub live: HashMap<LiveTarget, Arc<ropey::Rope>>,
    pub ui: HashMap<ItemId, ItemUi>,
    pub answers: HashMap<ItemId, AnswerState>,
    pub run: Option<RunSummary>,
    pub author: Option<artisan_api::EngineId>,
    pub gap: f32,
    pub end: f32,
}

#[derive(Debug)]
pub struct RowSnapshots {
    view: super::thread::ThreadView,
    rows: Shared<Vec<(Row, u64)>>,
    runs: Shared<BTreeMap<RunId, RunSummary>>,
    turns: Shared<fold::Turns>,
    agent: bool,
    composer_height: Option<f32>,
}

impl RowSnapshots {
    pub fn capture(conversation: &Conversation, composer_height: Option<f32>) -> Option<Self> {
        Some(Self {
            view: conversation.view.as_ref()?.clone(),
            rows: conversation.rows.clone(),
            runs: conversation.runs.clone(),
            turns: conversation.turns.clone(),
            agent: conversation.agent.is_some(),
            composer_height,
        })
    }

    pub(crate) fn key(&self, index: usize) -> Option<RowKey> {
        self.rows.get(index).map(|(row, _)| row.key())
    }

    pub(crate) fn layout(&self) -> RowLayout<'_> {
        RowLayout {
            view: &self.view,
            turns: &self.turns,
            rows: &self.rows,
            agent: self.agent,
            composer_height: self.composer_height,
        }
    }

    pub(crate) fn run_is_live(&self, run: &RunId) -> bool {
        self.runs.get(run).is_some_and(RunSummary::live)
    }

    pub fn model(&self, index: usize) -> Option<RowModel> {
        row_model_from(&self.layout(), &self.runs, index)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RowLayout<'a> {
    pub view: &'a super::thread::ThreadView,
    pub turns: &'a fold::Turns,
    pub rows: &'a [(Row, u64)],
    pub agent: bool,
    pub composer_height: Option<f32>,
}

pub fn transcript_end(composer_height: Option<f32>) -> f32 {
    composer_height.map_or(192.0, |height| 192.0_f32.max(height + 16.0 + 24.0))
}

impl RowLayout<'_> {
    pub(crate) fn gap(&self, index: usize) -> f32 {
        fold::gap(self.view, self.turns, self.rows, index)
    }

    pub(crate) fn end(&self, index: usize) -> f32 {
        if index + 1 == self.rows.len() {
            if self.agent {
                24.0
            } else {
                transcript_end(self.composer_height)
            }
        } else {
            0.0
        }
    }

    pub(crate) fn states<'b>(
        &'b self,
        row: &'b Row,
    ) -> impl Iterator<Item = (&'b ItemId, Option<&'b ItemUi>, Option<AnswerState>)> {
        fold::row_ids(row).map(|id| (id, self.view.ui.get(id), self.view.answer_state(id)))
    }
}

pub fn row_model(
    conversation: &Conversation,
    index: usize,
    composer_height: Option<f32>,
) -> Option<RowModel> {
    let layout = RowLayout {
        view: conversation.view.as_ref()?,
        turns: &conversation.turns,
        rows: &conversation.rows,
        agent: conversation.agent.is_some(),
        composer_height,
    };
    row_model_from(&layout, &conversation.runs, index)
}

fn row_model_from(
    layout: &RowLayout<'_>,
    runs: &BTreeMap<RunId, RunSummary>,
    index: usize,
) -> Option<RowModel> {
    let view = layout.view;
    let (row, version) = layout.rows.get(index)?;
    let items: HashMap<ItemId, Arc<Item>> = fold::row_ids(row)
        .filter_map(|id| Some((id.clone(), view.shared_item(id)?)))
        .collect();
    let mut ui = HashMap::new();
    let mut answers = HashMap::new();
    for (id, item_ui, answer) in layout.states(row) {
        if let Some(item_ui) = item_ui {
            ui.insert(id.clone(), item_ui.clone());
        }
        if let Some(answer) = answer {
            answers.insert(id.clone(), answer);
        }
    }
    let run = row.run().and_then(|run| runs.get(run)).cloned();
    let author = row
        .anchor()
        .and_then(|id| items.get(id))
        .and_then(|item| item.run_id.as_ref())
        .and_then(|run| view.runs.get(run))
        .map(|run| run.engine);
    let live = view
        .live
        .iter()
        .filter(|(target, _)| match target {
            LiveTarget::Text { item_id }
            | LiveTarget::Shell { item_id }
            | LiveTarget::Progress { item_id } => items.contains_key(item_id),
            LiveTarget::Reasoning { run_id } | LiveTarget::Status { run_id } => {
                matches!(row.semantic(), Row::Status(run) if run == run_id)
            }
        })
        .map(|(target, live)| (target.clone(), Arc::clone(&live.text)))
        .collect();
    Some(RowModel {
        row: row.clone(),
        version: *version,
        items,
        live,
        ui,
        answers,
        run,
        author,
        gap: layout.gap(index),
        end: layout.end(index),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDirective {
    FollowEnd,
    HoldEnd,
    EaseToEnd,
    ToRow { index: usize, animate: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScrollResolution {
    Ready(ScrollDirective),
    AwaitingRows,
    Cancelled,
}

pub fn resolve_scroll(
    conversation: &Conversation,
    action: &ScrollAction,
    reduce_motion: bool,
) -> ScrollResolution {
    let animate = !reduce_motion && !conversation.is_landing();
    match action {
        ScrollAction::Tail | ScrollAction::End if animate => {
            ScrollResolution::Ready(ScrollDirective::EaseToEnd)
        }
        ScrollAction::End | ScrollAction::Tail => {
            ScrollResolution::Ready(ScrollDirective::FollowEnd)
        }
        ScrollAction::Hold => ScrollResolution::Ready(ScrollDirective::HoldEnd),
        ScrollAction::To(position) => conversation
            .jump_row(*position)
            .map_or(ScrollResolution::AwaitingRows, |index| {
                ScrollResolution::Ready(ScrollDirective::ToRow { index, animate })
            }),
        ScrollAction::Row(key) => conversation
            .row_position(key)
            .map_or(ScrollResolution::Cancelled, |index| {
                ScrollResolution::Ready(ScrollDirective::ToRow { index, animate })
            }),
    }
}

pub fn sync_questionnaires(
    conversation: &Conversation,
    core: &Core,
    composer: &mut editor_composer::controller::Composer,
) -> bool {
    if !conversation.host_is_current(core) {
        return false;
    }
    let Some((host_id, thread)) = conversation.open.as_ref() else {
        return false;
    };
    if composer.target
        != (editor_composer::controller::ComposerTarget::Thread {
            host: host_id.clone(),
            thread: thread.clone(),
        })
    {
        return false;
    }
    let Some(summary) = core
        .host(host_id)
        .and_then(|host| host.thread_summary(thread))
        .and_then(|summary| summary.value.as_ref())
    else {
        return false;
    };
    if composer.questionnaire.holds(
        summary
            .questions
            .iter()
            .map(|question| (&question.id, &question.questions)),
    ) {
        return false;
    }
    let questionnaires = summary
        .questions
        .iter()
        .map(
            |question| editor_composer::questionnaire::ComposerQuestionnaire {
                item: question.id.clone(),
                questions: question.questions.clone(),
            },
        )
        .collect();
    let mut text = composer.editor.borrow().text().to_owned();
    composer
        .questionnaire
        .set_questionnaires(questionnaires, &mut text);
    let changed = composer.editor.borrow().text() != text;
    if changed {
        composer.editor.borrow_mut().set_text(&text);
    }
    changed
}

pub(crate) fn read_boundary(conversation: &Conversation, core: &Core) -> Option<(ItemId, Seq)> {
    if !conversation.host_is_current(core) {
        return None;
    }
    let (host, thread) = conversation.open.as_ref()?;
    let view = conversation.view.as_ref()?;
    if conversation.agent.is_some() || view.viewport.gap.is_some() {
        return None;
    }
    let rowed = || view.shown().filter(|item| !fold::composer_only(item));
    let last = rowed().max_by_key(|item| item.position)?;
    let newest = rowed().map(|item| item.seq).max()?;
    let run = core.host(host)?.runs.get(thread)?;
    let ends_run = last.run_id.as_ref() == Some(&run.id)
        || rowed().all(|item| item.run_id.as_ref() != Some(&run.id));
    (!run.status().is_live() && ends_run && run.seq >= newest).then(|| (last.id.clone(), run.seq))
}

pub fn agent_names(conversation: &Conversation) -> HashMap<ItemId, String> {
    let Some(view) = conversation.view.as_ref() else {
        return HashMap::new();
    };
    view.items
        .values()
        .chain(view.context.values())
        .filter_map(|item| {
            let artisan_api::ItemKind::Agent { description, .. } = &item.kind else {
                return None;
            };
            let task = description
                .inline()
                .and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
                .map(str::to_owned)
                .or_else(|| item.agent_label())?;
            Some((item.id.clone(), task))
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/conversation/adapter.rs"]
mod tests;
