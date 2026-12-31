use super::{ConversationAction, ImagePreview, PreviewOrigin, RootViews};
use crate::shell::action_failure::CopySubject;
use crate::shell::host::Shell;
use crate::shell::refresh::Cause;
use aqua::prelude::AquaWindowId;
use aqua::{AppCtx, UiApp};
use std::rc::Rc;

impl RootViews {
    fn follow_departures(&mut self, shell: &mut Shell) {
        let Some(workspace) = shell.entry.workspace_mut() else {
            return;
        };
        let moved = self
            .departures
            .dispatch(&mut shell.core, workspace.drafting_new_thread());
        workspace.sidebar.leave_out(self.departures.gone());
        self.noted.note(Cause::Hosts, moved);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one dispatch loop with an arm per conversation action"
    )]
    pub(super) fn dispatch_conversation(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        use crate::ui::color_copy_menu::ColorCopyEffect;
        use crate::ui::markdown::visual::LinkAction;
        let _tm = crate::shell::application::Tm::new("v.dispatch_conv");
        let mending = self.lost.dispatch(&mut shell.core);
        self.noted.note(Cause::ConnectionAnimation, mending);
        self.follow_departures(shell);
        let invalidated = self.transcript.conversation_invalidated.replace(false);
        self.noted.note(Cause::ConversationInvalidated, invalidated);
        let restarted = self.restart.dispatch(shell, Self::reduced(ui));
        self.noted.note(Cause::CacheExpiry, restarted);
        let notices = self
            .sidebar_notices
            .dispatch(&shell.core, Self::reduced(ui));
        self.noted.note(Cause::SidebarNotices, notices.changed);
        if let Some(workspace) = shell.entry.workspace_mut() {
            for request in notices.requests {
                match request {
                    crate::shell::sidebar_notices::Request::Open(draft) => {
                        if self.sidebar_views.sidebar.form().phone() {
                            (self.sidebar_views.sidebar.emit())(
                                crate::frame::sidebar::Event::Search(false),
                            );
                        }
                        workspace.open_draft(&mut shell.core, &draft);
                        self.noted.note(Cause::ComposerState, true);
                    }
                    crate::shell::sidebar_notices::Request::Discard(draft) => {
                        workspace.discard_draft(&draft);
                    }
                }
            }
        }
        let dismissed = std::mem::take(&mut *self.cache_dismiss_requests.borrow_mut());
        self.noted.note(Cause::CacheExpiry, !dismissed.is_empty());
        for warned in dismissed {
            self.cache_dismissals.insert(warned);
        }
        let rows_invalidated = self.rows_invalidated.replace(false);
        self.noted.note(Cause::RowsInvalidated, rows_invalidated);
        if self.navigation_views.navigation_invalidated.replace(false) {
            let navigated = self.refresh_navigation(shell, ui, ctx, window);
            self.noted.note(Cause::Navigation, navigated);
        }
        self.bind_row_sources(ui, ctx, window);
        if let Some(workspace) = shell.entry.workspace_mut() {
            let published = self
                .transcript
                .stored
                .borrow_mut()
                .drain_publish(&mut workspace.conversation, &shell.core);
            self.noted.note(Cause::StoredRows, published);
        }
        self.transcript.stored.borrow_mut().drain_cleanup(ui);
        let sourced = self.drain_row_sources(shell, ctx, window);
        self.noted.note(Cause::RowSources, sourced);
        self.dialogs
            .source_dialogs
            .retain(|export| Self::source_export_is_current(shell, export));
        for (export, result) in self.dialogs.source_dialogs.drain() {
            let finished = Self::finish_source_dialog(shell, export, result);
            self.noted.note(Cause::RowSources, finished);
        }
        let row_actions = std::mem::take(&mut *self.transcript.row_actions.borrow_mut());
        if let Some(screen) = row_actions
            .iter()
            .find_map(crate::conversation::adapter::ScopedAction::screen_to_open)
        {
            shell.core.navigate(screen);
        }
        if let Some(workspace) = shell.entry.workspace_mut() {
            let agent = workspace.conversation.agent.clone();
            let reduced =
                ui.host().motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
            let acted = !row_actions.is_empty();
            for action in row_actions {
                let acted = action.dispatch(
                    &mut workspace.conversation,
                    &mut self.transcript.stored.borrow_mut(),
                    &shell.core,
                    reduced,
                    shell.core.clock().now(),
                );
                self.noted.note(Cause::RowActions, acted);
            }
            if acted {
                let now = self.scroll.frame_time;
                self.follow_tail_early(&mut workspace.conversation, ui, now);
            }
            self.noted.note(
                Cause::ConversationInvalidated,
                agent != workspace.conversation.agent,
            );
        }
        let actions = std::mem::take(&mut *self.transcript.conversation_actions.borrow_mut());
        for action in actions {
            let scope = match &action {
                ConversationAction::Source(action) => &action.scope,
                ConversationAction::Link(scope, _)
                | ConversationAction::Color(scope, _)
                | ConversationAction::Copy(scope, _)
                | ConversationAction::Media(scope, _, _, _)
                | ConversationAction::OutlineImage(scope, ..)
                | ConversationAction::Blob(scope, _, _, _)
                | ConversationAction::RetryControls(scope)
                | ConversationAction::RetryThread(scope)
                | ConversationAction::RetryLoad(scope) => scope,
            };
            if !shell
                .entry
                .workspace()
                .is_some_and(|workspace| scope.current(&workspace.conversation, &shell.core))
            {
                continue;
            }
            let action = match action {
                ConversationAction::Source(action) => {
                    let Some(item) = shell
                        .entry
                        .workspace()
                        .and_then(|workspace| workspace.conversation.view.as_ref())
                        .and_then(|view| view.item(&action.item))
                    else {
                        continue;
                    };
                    let scope = action.scope.clone();
                    let (source_changed, effect) = action.dispatch(&shell.core, &scope, item);
                    self.noted.note(Cause::RowSources, source_changed);
                    if let Some(effect) = effect {
                        let failed = self.source_effect(shell, ctx, window, effect);
                        self.noted.note(Cause::RowSources, failed);
                    }
                    continue;
                }
                ConversationAction::Media(scope, key, revision, effect) => {
                    let Some(workspace) = shell.entry.workspace() else {
                        continue;
                    };
                    if workspace
                        .conversation
                        .view
                        .as_ref()
                        .and_then(|view| view.item(&key.item))
                        .is_none_or(|item| item.seq != revision)
                    {
                        continue;
                    }
                    match effect {
                        crate::ui::media::preview::Effect::Open(request) => {
                            let owner = std::sync::Arc::clone(request.fetcher.owner());
                            self.media_views.preview_generation =
                                self.media_views.preview_generation.wrapping_add(1);
                            let now = shell.core.clock().now();
                            if let Some(view) = crate::ui::media::preview::Preview::from_request(
                                self.media_views.preview_generation,
                                scope.host.clone(),
                                scope.instance,
                                workspace.images.as_ref().clone(),
                                request,
                                now,
                            ) {
                                self.menus.dispose(ui);
                                self.media_views.image_preview = Some(ImagePreview {
                                    origin: PreviewOrigin::Conversation(scope),
                                    owner: Some(owner),
                                    view,
                                    sampled_at: now,
                                    focus_pending: true,
                                });
                                self.noted.note(Cause::ImagePreview, true);
                            }
                            continue;
                        }
                        crate::ui::media::preview::Effect::ShowCopyMenu(request) => {
                            ConversationAction::Color(scope, request)
                        }
                        crate::ui::media::preview::Effect::Clipboard(text) => {
                            if let Err(error) = ctx.clipboard().set_text(text) {
                                shell.failures.copy(CopySubject::MediaPath, &error);
                                self.noted.note(Cause::ActionFailures, true);
                            }
                            continue;
                        }
                    }
                }
                action @ (ConversationAction::Link(..)
                | ConversationAction::Color(..)
                | ConversationAction::Copy(..)
                | ConversationAction::RetryControls(_)
                | ConversationAction::RetryThread(_)
                | ConversationAction::RetryLoad(_)
                | ConversationAction::Blob(..)
                | ConversationAction::OutlineImage(..)) => action,
            };
            match action {
                ConversationAction::Media(_, _, _, _) | ConversationAction::Source(_) => {}
                ConversationAction::Blob(scope, item, revision, action) => {
                    let opens = matches!(
                        action,
                        crate::conversation::view::factory::BlobAction::Open { .. }
                    );
                    let acted = self.dispatch_blob(shell, ui, scope, &item, revision, action);
                    self.noted.note(
                        if opens {
                            Cause::ImagePreview
                        } else {
                            Cause::RowActions
                        },
                        acted,
                    );
                }
                ConversationAction::OutlineImage(scope, hash, edge) => {
                    if let Some(host) = shell.core.host_mut_if_instance(&scope.host, scope.instance)
                    {
                        host.load_image(hash, edge, false);
                    }
                }
                ConversationAction::RetryControls(scope) => {
                    if let Some(host) = shell.core.host_mut_if_instance(&scope.host, scope.instance)
                    {
                        host.load_thread_summary(&scope.thread, true);
                        self.noted.note(Cause::ConversationInvalidated, true);
                    }
                }
                ConversationAction::RetryLoad(_) => {
                    if let Some(workspace) = shell.entry.workspace_mut() {
                        workspace.conversation.retry_load(&shell.core);
                        self.noted.note(Cause::ConversationInvalidated, true);
                    }
                }
                ConversationAction::RetryThread(scope) => {
                    if let Some(host) = shell.core.host_mut_if_instance(&scope.host, scope.instance)
                    {
                        host.ensure_thread(&scope.thread);
                        self.noted.note(Cause::ConversationInvalidated, true);
                    }
                }
                ConversationAction::Copy(_, source) => {
                    if let Err(error) = ctx.clipboard().set_text(source.into_text()) {
                        shell.failures.copy(CopySubject::Content, &error);
                        self.noted.note(Cause::ActionFailures, true);
                    }
                }
                ConversationAction::Link(_, LinkAction::OpenReference(reference)) => {
                    shell.open_reference(&reference);
                    self.noted.note(Cause::ActionFailures, true);
                }
                ConversationAction::Link(_, LinkAction::OpenUrl(url)) => {
                    if let Err(error) = crate::shell::open_url(&url) {
                        shell.failures.link(url, &error);
                        self.noted.note(Cause::ActionFailures, true);
                    }
                }
                ConversationAction::Color(scope, request) => {
                    self.menus.dispose(ui);
                    if let Some(owner) = ui.find_debug_selector("workspace-root") {
                        let effects = Rc::clone(&self.menus.color_effects);
                        let reduced = ui.host().motion().reduced_motion()
                            == aqua_ui::motion::ReducedMotion::Reduce;
                        match crate::ui::color_copy_menu::ColorCopyMenuHost::open(
                            ui,
                            owner,
                            request,
                            None,
                            shell.preferences.theme(),
                            reduced,
                            ctx.now().as_secs_f64(),
                            move |effect| effects.borrow_mut().push_back(effect),
                        ) {
                            Ok(menu) => {
                                self.menus.color_scope = menu.as_ref().map(|_| scope);
                                self.menus.color_menu = menu;
                            }
                            Err(error) => {
                                tracing::warn!(error = %diagnostics::chain(&error), "could not open color copy menu");
                            }
                        }
                    }
                }
            }
        }
        let previewed = self.sync_image_preview(shell, ui, ctx, window);
        self.noted.note(Cause::ImagePreview, previewed);
        self.warm_browser(shell);
        if self.open_selection_menu(shell, ui, ctx) {
            ctx.request_frame(window, aqua::prelude::FrameReason::INPUT);
        }
        let effects = std::mem::take(&mut *self.menus.color_effects.borrow_mut());
        let mut chosen = false;
        for effect in effects {
            match effect {
                ColorCopyEffect::Clipboard(text) => {
                    chosen = true;
                    if let Err(error) = ctx.clipboard().set_text(text) {
                        shell.failures.copy(CopySubject::Color, &error);
                        self.noted.note(Cause::ActionFailures, true);
                    }
                }
                ColorCopyEffect::Quote(text) => {
                    chosen = true;
                    if let Some(workspace) = shell.entry.workspace_mut() {
                        workspace.quote_in_composer(&text);
                    }
                    self.noted.note(Cause::ComposerState, true);
                }
                ColorCopyEffect::Search(text) => {
                    chosen = true;
                    let browser = self
                        .browser_lookup
                        .browser
                        .as_ref()
                        .and_then(|resolved| resolved.browser.as_ref());
                    if let Some(browser) = browser
                        && let Err(error) = browser.search(&text)
                    {
                        tracing::warn!(
                            browser = %browser.name,
                            "the browser search did not start"
                        );
                        shell.failures.search(&error);
                        self.noted.note(Cause::ActionFailures, true);
                    }
                }
                ColorCopyEffect::RequestFrame => {
                    ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
                }
                ColorCopyEffect::Dismissed => {
                    self.menus.color_menu = None;
                    self.menus.color_scope = None;
                }
            }
        }
        if chosen {
            self.menus.dispose(ui);
            ctx.request_frame(window, aqua::prelude::FrameReason::ANIMATION);
        }
    }
}
