use super::{Inspector, InspectorAction};
use aqua::UiApp;
use aqua_text::document::{SelectionDocumentId, SelectionSourceError, SelectionSourceId};
use editor_conversation::controller::Conversation;
use editor_core::{Core, CoreEvent};
use editor_sources::SourceView;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Debug, Clone, Copy)]
pub struct SourceIds {
    pub source_document: SelectionDocumentId,
    pub detail_document: SelectionDocumentId,
    pub source: SelectionSourceId,
    pub detail: SelectionSourceId,
}

pub struct InspectorOwner {
    inspector: Inspector,
    source: SourceView,
    detail: SourceView,
    ids: SourceIds,
    scope: u64,
    pulse_starts: Rc<RefCell<HashMap<usize, u32>>>,
}

impl std::fmt::Debug for InspectorOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InspectorOwner").finish_non_exhaustive()
    }
}

impl InspectorOwner {
    pub const fn inspector(&self) -> &Inspector {
        &self.inspector
    }

    pub fn new(ids: SourceIds) -> Self {
        Self {
            inspector: Inspector::default(),
            source: SourceView::new(ids.source_document, ids.source),
            detail: SourceView::new(ids.detail_document, ids.detail),
            ids,
            scope: 0,
            pulse_starts: Rc::default(),
        }
    }

    pub fn release(&self, ui: &mut UiApp) {
        self.source.release(ui);
        self.detail.release(ui);
    }

    pub fn follow(&mut self, core: &Core, conversation: &Conversation, ui: &mut UiApp) -> bool {
        if !self.inspector.follow(core, conversation) {
            return false;
        }
        self.scope = self.scope.wrapping_add(1);
        self.pulse_starts.borrow_mut().clear();
        self.release(ui);
        self.source = SourceView::new(self.ids.source_document, self.ids.source);
        self.detail = SourceView::new(self.ids.detail_document, self.ids.detail);
        true
    }

    fn dispatch(
        &mut self,
        core: &mut Core,
        conversation: &mut Conversation,
        ui: &mut UiApp,
        action: InspectorAction,
    ) {
        match action {
            InspectorAction::Retry => self.inspector.retry_summary(core),
            InspectorAction::OpenAgent { id, thread } => {
                self.inspector
                    .open_agent_target(core, conversation, id, thread);
            }
            InspectorAction::OpenPlan => {
                let before = self
                    .inspector
                    .plan
                    .as_ref()
                    .map(|plan| plan.borrow().identity());
                self.inspector.open_plan(core);
                if self
                    .inspector
                    .plan
                    .as_ref()
                    .map(|plan| plan.borrow().identity())
                    != before
                {
                    self.detail.release(ui);
                    self.detail = SourceView::new(self.ids.detail_document, self.ids.detail);
                }
            }
            InspectorAction::OpenStep(source) => {
                let before = self
                    .inspector
                    .source
                    .as_ref()
                    .map(editor_sources::ContentText::identity);
                self.inspector.open_source(core, source);
                if self
                    .inspector
                    .source
                    .as_ref()
                    .map(editor_sources::ContentText::identity)
                    != before
                {
                    self.source.release(ui);
                    self.source = SourceView::new(self.ids.source_document, self.ids.source);
                }
            }
        }
    }

    #[must_use]
    pub const fn scope(&self) -> u64 {
        self.scope
    }

    pub fn on_core_event(
        &mut self,
        core: &Core,
        conversation: &Conversation,
        ui: &mut UiApp,
        event: &CoreEvent,
    ) -> bool {
        let followed = self.follow(core, conversation, ui);
        let inspector = self.inspector.on_core_event(core, conversation, event);
        followed || inspector
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SourceTarget {
    Inspector,
    Detail,
}

pub enum OwnerAction {
    Inspector {
        scope: u64,
        action: InspectorAction,
    },
    Source {
        target: SourceTarget,
        identity: u64,
        action: editor_sources::ContentAction,
    },
    Plan {
        identity: u64,
        action: editor_sources::CollectionAction<artisan_api::PlanStep>,
    },
}

impl std::fmt::Debug for OwnerAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnerAction").finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BuildInspectorError {
    #[error("register the {target:?} source view's selection")]
    Source {
        target: SourceTarget,
        #[source]
        source: SelectionSourceError,
    },
    #[error("register the checklist detail's selection")]
    Checklist(#[source] SelectionSourceError),
}

fn present_step(step: &artisan_api::PlanStep, index: u64) -> editor_sources::CollectionPreview {
    editor_sources::CollectionPreview {
        label: match &step.text {
            artisan_api::TextContent::Inline(text) => format!(
                "{}. {}",
                index + 1,
                text.chars().take(160).collect::<String>()
            ),
            artisan_api::TextContent::Stored(_) => format!("Step {}", index + 1),
        },
        detail: Some(step.text.clone()),
        selected: false,
        disabled: false,
    }
}

impl InspectorOwner {
    #[expect(
        clippy::too_many_lines,
        reason = "one inspector build from core state, viewport, motion and the action sink"
    )]
    pub fn build_panel(
        &self,
        core: &Core,
        ui: &mut UiApp,
        theme: &editor_ui::theme::ArtisanTheme,
        viewport_height: f32,
        reduced_motion: bool,
        action: &Rc<dyn Fn(OwnerAction)>,
    ) -> Result<aqua_ui::element::Element, BuildInspectorError> {
        let source = if let Some(content) = &self.inspector.source {
            let callback = Rc::clone(action);
            let identity = content.identity();
            Some(
                self.source
                    .render(ui, content, theme, move |event| {
                        callback(OwnerAction::Source {
                            target: SourceTarget::Inspector,
                            identity,
                            action: event,
                        });
                    })
                    .map_err(|source| BuildInspectorError::Source {
                        target: SourceTarget::Inspector,
                        source,
                    })?,
            )
        } else {
            self.source.release(ui);
            None
        };
        let plan = if let Some(plan) = &self.inspector.plan {
            let selected = plan.borrow().selected().is_some();
            let plan_callback = Rc::clone(action);
            let identity = plan.borrow().identity();
            let callback: Rc<dyn Fn(editor_sources::CollectionAction<artisan_api::PlanStep>)> =
                Rc::new(move |event| {
                    plan_callback(OwnerAction::Plan {
                        identity,
                        action: event,
                    });
                });
            if selected {
                let browser = plan.borrow();
                let stored = if let Some(content) = browser.detail() {
                    let callback = Rc::clone(action);
                    let identity = content.identity();
                    Some(
                        self.detail
                            .render(ui, content, theme, move |event| {
                                callback(OwnerAction::Source {
                                    target: SourceTarget::Detail,
                                    identity,
                                    action: event,
                                });
                            })
                            .map_err(|source| BuildInspectorError::Source {
                                target: SourceTarget::Detail,
                                source,
                            })?,
                    )
                } else {
                    self.detail.release(ui);
                    None
                };
                let detail = editor_sources::collection_detail(
                    &browser,
                    theme,
                    Some(viewport_height * 0.4),
                    self.ids.detail_document,
                    self.ids.detail,
                    stored,
                    &callback,
                );
                if let Some(selection) = detail.selection {
                    ui.register_selection_source_in(self.ids.detail_document, selection)
                        .map_err(BuildInspectorError::Checklist)?;
                }
                Some(detail.element)
            } else {
                self.detail.release(ui);
                Some(editor_sources::collection_list(
                    plan,
                    "Checklist",
                    theme,
                    Some(viewport_height * 0.4),
                    Rc::new(present_step),
                    false,
                    &callback,
                ))
            }
        } else {
            self.detail.release(ui);
            None
        };
        let inspector_callback = Rc::clone(action);
        let scope = self.scope;
        self.pulse_starts.borrow_mut().retain(|index, _| {
            !reduced_motion
                && self
                    .inspector
                    .summary
                    .agents
                    .get(*index)
                    .is_some_and(|agent| agent.status == artisan_api::Status::Running)
        });
        let on_inspector: Rc<dyn Fn(InspectorAction)> = Rc::new(move |event| {
            inspector_callback(OwnerAction::Inspector {
                scope,
                action: event,
            });
        });
        Ok(super::inspector_view(
            core,
            &self.inspector,
            theme,
            source,
            plan,
            reduced_motion,
            Rc::clone(&self.pulse_starts),
            &on_inspector,
        ))
    }
}

impl InspectorOwner {
    pub fn bind(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        if let Some(content) = &self.inspector.source {
            self.source.bind(content, ctx, window);
        }
        if let Some(plan) = &self.inspector.plan {
            let plan = plan.borrow();
            ctx.bind_mailbox(window, plan.window().wake_mailbox());
            if let Some(content) = plan.detail() {
                self.detail.bind(content, ctx, window);
            }
        }
    }

    pub fn drain(&mut self, core: &Core, ctx: &mut aqua::AppCtx<'_>) -> bool {
        let before = self.view_state();
        if let Some(content) = &mut self.inspector.source {
            self.source.drain(core, content, ctx);
        }
        if let Some(plan) = &self.inspector.plan {
            let mut plan = plan.borrow_mut();
            plan.drain(core);
            if let Some(content) = plan.detail_mut() {
                self.detail.drain(core, content, ctx);
            }
        }
        self.view_state() != before
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one match dispatching every inspector action to core, conversation, UI and dialogs"
    )]
    pub fn dispatch_action(
        &mut self,
        core: &mut Core,
        conversation: &mut Conversation,
        ui: &mut UiApp,
        ctx: &mut aqua::AppCtx<'_>,
        routes: &editor_ui::dialogs::DialogRoutes,
        window: aqua::prelude::AquaWindowId,
        action: OwnerAction,
    ) -> bool {
        let before = self.view_state();
        let screen = core.screen().clone();
        let agent = conversation.agent.clone();
        let summary_load = self
            .inspector
            .open
            .as_ref()
            .and_then(|(host, thread)| core.host(host)?.thread_summary(thread))
            .map(|state| (state.loading, state.error.clone()));
        match action {
            OwnerAction::Inspector { scope, action } => {
                if scope == self.scope && self.inspector.is_current(core) {
                    self.dispatch(core, conversation, ui, action);
                }
            }
            OwnerAction::Plan { identity, action } => {
                if let Some(plan) = &self.inspector.plan
                    && plan.borrow().identity() == identity
                {
                    let mut plan = plan.borrow_mut();
                    let selected = plan
                        .selected()
                        .map(|(index, page)| (*index, std::sync::Arc::as_ptr(page) as usize));
                    let detail = plan.detail().map(editor_sources::ContentText::identity);
                    editor_sources::dispatch_collection(
                        &mut plan,
                        core,
                        action,
                        present_step,
                        None,
                    );
                    let next_selected = plan
                        .selected()
                        .map(|(index, page)| (*index, std::sync::Arc::as_ptr(page) as usize));
                    let next_detail = plan.detail().map(editor_sources::ContentText::identity);
                    if selected != next_selected || detail != next_detail {
                        self.detail.release(ui);
                        self.detail = SourceView::new(self.ids.detail_document, self.ids.detail);
                    }
                }
            }
            OwnerAction::Source {
                target,
                identity,
                action,
            } => match target {
                SourceTarget::Inspector => {
                    if let Some(content) = &mut self.inspector.source
                        && content.identity() == identity
                    {
                        self.source
                            .action(core, content, ctx, routes, window, action);
                    }
                }
                SourceTarget::Detail => {
                    if let Some(plan) = &self.inspector.plan
                        && let Some(content) = plan.borrow_mut().detail_mut()
                        && content.identity() == identity
                    {
                        self.detail
                            .action(core, content, ctx, routes, window, action);
                    }
                }
            },
        }
        let next_summary_load = self
            .inspector
            .open
            .as_ref()
            .and_then(|(host, thread)| core.host(host)?.thread_summary(thread))
            .map(|state| (state.loading, state.error.clone()));
        self.view_state() != before
            || core.screen() != &screen
            || conversation.agent != agent
            || summary_load != next_summary_load
    }
}

#[derive(PartialEq, Eq)]
struct ViewState {
    open: Option<(editor_core::HostId, artisan_api::ThreadId)>,
    summary: usize,
    error: Option<editor_core::Problem>,
    source: Option<editor_sources::ContentViewState>,
    plan_identity: Option<u64>,
    plan: Option<editor_sources::CollectionViewState>,
}

impl InspectorOwner {
    fn view_state(&self) -> ViewState {
        ViewState {
            open: self.inspector.open.clone(),
            summary: std::sync::Arc::as_ptr(&self.inspector.summary) as usize,
            error: self.inspector.error.clone(),
            source: self
                .inspector
                .source
                .as_ref()
                .map(editor_sources::ContentText::view_state),
            plan_identity: self
                .inspector
                .plan
                .as_ref()
                .map(|plan| plan.borrow().identity()),
            plan: self
                .inspector
                .plan
                .as_ref()
                .map(|plan| plan.borrow().view_state()),
        }
    }
}
