use super::RootViews;
use crate::shell::host::Shell;
use aqua::UiApp;
use std::rc::Rc;

impl RootViews {
    pub(super) fn palette_emit(&self) -> Rc<dyn Fn(crate::shell::palette::view::Event)> {
        let events = Rc::clone(&self.dialogs.palette_events);
        Rc::new(move |event| events.borrow_mut().push_back(event))
    }

    pub(super) fn dispatch_palette(&mut self, shell: &mut Shell, ui: &mut UiApp) -> bool {
        use crate::shell::palette::view::Effect;
        let events = std::mem::take(&mut *self.dialogs.palette_events.borrow_mut());
        let mut changed = false;
        for event in events {
            let (Some(view), Some(workspace)) =
                (self.dialogs.palette.as_ref(), shell.entry.workspace_mut())
            else {
                continue;
            };
            let Some(palette) = workspace.palette.as_mut() else {
                continue;
            };
            let outcome = view.dispatch(palette, event);
            changed |= outcome.changed;
            match outcome.effect {
                Effect::None => {}
                Effect::Reveal(index) => {
                    let key = crate::shell::palette::view::row_key(index);
                    if let Some(node) = crate::shell::wheel::keyed_node(ui, &key) {
                        ui.tree_mut().scroll_into_view(node);
                    }
                }
                Effect::Search(query) => workspace.search_palette(&shell.core, query),
                Effect::Close(screen) => {
                    self.dialogs.close_palette(ui);
                    shell.dismiss_palette();
                    if let Some(screen) = screen {
                        shell.navigate(screen);
                    }
                }
            }
        }
        changed
    }

    pub(super) fn mount_palette(&mut self, shell: &Shell, ui: &mut UiApp) {
        let Some(content) = self.dialogs.palette_content.take() else {
            return;
        };
        if let Some(dialog) = &self.dialogs.palette_dialog {
            if dialog.is_open(ui) {
                dialog.set_theme(shell.preferences.theme());
                if let Err(error) = dialog.refresh_content(ui, content) {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not refresh command palette");
                }
                return;
            }
            self.dialogs.palette_dialog = None;
        }
        let Some(owner) = ui.find_debug_selector("workspace-root") else {
            self.dialogs.palette_content = Some(content);
            return;
        };
        let emit = self.palette_emit();
        let session = self
            .dialogs
            .palette
            .as_ref()
            .map(super::super::palette::view::PaletteView::session);
        let dialog = crate::ui::dialog::Dialog::new(
            "command-palette",
            shell.preferences.theme(),
            "Search threads and commands",
            content,
        )
        .scroll_in_content()
        .on_dismiss(move |_| {
            if let Some(session) = session {
                emit(crate::shell::palette::view::Event {
                    session,
                    action: crate::shell::palette::view::Action::Dismiss,
                });
            }
        });
        match crate::ui::dialog::DialogHost::open(ui, owner, dialog) {
            Ok(dialog) => {
                self.dialogs.palette_dialog = Some(dialog);
                if let Some(view) = &self.dialogs.palette {
                    view.sync_query(ui);
                    view.focus_query(ui);
                }
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open command palette");
            }
        }
    }
}
