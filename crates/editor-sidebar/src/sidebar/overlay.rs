use std::rc::Rc;

use aqua_core::NodeId;
use aqua_ui::overlay::OverlayId;
use artisan_api::ThreadId;

use super::{
    controller::{PickerIdentity, Sidebar},
    view::{self, ViewAction},
};
use editor_core::{Core, HostId, HostInstance};
use editor_ui::{
    dialog::{DialogError, DialogHost},
    popover::{AnimatedPickerHost, PopoverError},
    text::mount::EditorController,
    theme::ArtisanTheme,
};

#[derive(Debug, thiserror::Error)]
pub enum SyncOverlaysError {
    #[error("sync the thread menu for {thread}")]
    Menu {
        thread: ThreadId,
        #[source]
        source: PopoverError,
    },
    #[error("retire the thread menu for {thread}")]
    RetireMenu {
        thread: ThreadId,
        #[source]
        source: PopoverError,
    },
    #[error("open the rename dialog for {thread}")]
    Rename {
        thread: ThreadId,
        #[source]
        source: DialogError,
    },
    #[error("refresh the project picker {overlay:?}")]
    RefreshPicker {
        overlay: OverlayId,
        #[source]
        source: aqua_runtime::PopupError,
    },
    #[error("open the project picker")]
    OpenPicker(#[source] aqua_runtime::PopupError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    host: HostId,
    instance: HostInstance,
    thread: ThreadId,
    generation: u64,
}

struct Menu {
    identity: Identity,
    popup: AnimatedPickerHost,
}

struct Rename {
    identity: Identity,
    dialog: DialogHost,
    editor: EditorController,
}

struct Picker {
    viewport: aqua_core::Size,
    theme: ArtisanTheme,
    revision: u64,
    filter: EditorController,
    identity: PickerIdentity,
    overlay: OverlayId,
    creating: bool,
    emit: Rc<dyn Fn(ViewAction)>,
}

fn picker_root(
    dialog: editor_ui::dialog::Dialog,
    viewport: aqua_core::Size,
    controls: aqua_core::Size,
    theme: &ArtisanTheme,
    identity: PickerIdentity,
    creating: bool,
    emit: Rc<dyn Fn(ViewAction)>,
) -> aqua_ui::element::Element {
    use aqua_core::{InputEvent, PointerButton};
    use aqua_ui::{
        AlignItems, JustifyContent,
        element::Container,
        input::{EventPhase, InputKind, InputResponse, RoutedInput},
        style::Style,
    };
    let pressed = Rc::new(std::cell::Cell::new(false));
    let down = Rc::clone(&pressed);
    let panel = dialog.build_panel(viewport);
    Container::new()
        .width(viewport.w)
        .height(viewport.h)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .children(editor_ui::backdrop::Backdrop::dialog(theme).panes(viewport, controls))
        .child(panel)
        .build()
        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
            if !creating
                && event.target == event.current_target
                && matches!(
                    &event.input,
                    RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Primary))
                )
            {
                down.set(true);
            }
            InputResponse::default()
        })
        .on_input(InputKind::PointerUp, EventPhase::Bubble, move |event| {
            if pressed.replace(false)
                && !creating
                && event.target == event.current_target
                && matches!(
                    &event.input,
                    RoutedInput::Native(InputEvent::PointerUp(_, PointerButton::Primary))
                )
            {
                emit(ViewAction::DismissProjectPicker(identity.clone()));
            }
            InputResponse::default()
        })
}

#[derive(Default)]
pub struct SidebarOverlays {
    menu: Option<Menu>,
    rename: Option<Rename>,
    picker: Option<Picker>,
    retiring: Vec<AnimatedPickerHost>,
}

impl SidebarOverlays {
    #[expect(
        clippy::too_many_arguments,
        reason = "the overlay host reconciles the menu, rename dialog and project picker in one pass"
    )]
    pub fn sync(
        &mut self,
        app: &mut aqua::UiApp,
        owner: NodeId,
        sidebar: &Sidebar,
        core: &Core,
        theme: &ArtisanTheme,
        now: f64,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> Result<(), SyncOverlaysError> {
        if let Some(rename) = &self.rename {
            rename.dialog.sync(app);
        }
        let host = sidebar
            .menu
            .as_ref()
            .and_then(|menu| menu.target.owner(core));
        let menu_identity = host
            .zip(sidebar.menu.as_ref())
            .map(|(host, menu)| Identity {
                host: host.id.clone(),
                instance: host.instance(),
                thread: menu.target.thread.clone(),
                generation: sidebar.menu_generation,
            });
        if self.menu.as_ref().is_some_and(|menu| {
            Some(&menu.identity) != menu_identity.as_ref() || !menu.popup.is_open(app)
        }) && let Some(mut menu) = self.menu.take()
            && menu.popup.is_open(app)
        {
            menu.popup
                .begin_close(app, now)
                .map_err(|source| SyncOverlaysError::RetireMenu {
                    thread: menu.identity.thread.clone(),
                    source,
                })?;
            self.retiring.push(menu.popup);
        }
        if let Some(identity) = menu_identity {
            if let Some((element, options)) =
                view::thread_menu(sidebar, core, theme, app.viewport(), &Rc::clone(emit))
            {
                if let Some(menu) = &mut self.menu {
                    menu.popup.refresh_content(app, element).map_err(|source| {
                        SyncOverlaysError::Menu {
                            thread: identity.thread.clone(),
                            source,
                        }
                    })?;
                } else {
                    let popup = AnimatedPickerHost::open_options(app, owner, element, options, now)
                        .map_err(|source| SyncOverlaysError::Menu {
                            thread: identity.thread.clone(),
                            source,
                        })?;
                    self.menu = Some(Menu { identity, popup });
                }
            } else if let Some(mut menu) = self.menu.take()
                && menu.popup.is_open(app)
            {
                menu.popup.begin_close(app, now).map_err(|source| {
                    SyncOverlaysError::RetireMenu {
                        thread: menu.identity.thread.clone(),
                        source,
                    }
                })?;
                self.retiring.push(menu.popup);
            }
        }
        let rename_identity = sidebar.rename.as_ref().and_then(|target| {
            target.owner(core).map(|host| Identity {
                host: host.id.clone(),
                instance: host.instance(),
                thread: target.thread.clone(),
                generation: sidebar.rename_generation,
            })
        });
        if self.rename.as_ref().is_some_and(|rename| {
            Some(&rename.identity) != rename_identity.as_ref() || !rename.dialog.is_open(app)
        }) && let Some(rename) = self.rename.take()
        {
            rename.dialog.dispose(app);
        }
        if self.rename.is_none()
            && let Some(identity) = rename_identity
            && let Some(editor) = view::rename_editor(sidebar, core, Rc::clone(emit))
            && let Some(dialog) =
                view::rename_dialog(sidebar, core, theme, &editor, Rc::clone(emit))
        {
            let dialog = DialogHost::open(app, owner, dialog).map_err(|source| {
                SyncOverlaysError::Rename {
                    thread: identity.thread.clone(),
                    source,
                }
            })?;
            let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("sidebar-rename-input"));
            if let Some(node) = app.tree().nodes_with_key(key).into_iter().next() {
                app.tree_mut().set_focused(Some(node));
            }
            self.rename = Some(Rename {
                identity,
                dialog,
                editor,
            });
        }
        self.sync_picker(app, owner, sidebar.visible_picker(core), theme, emit)
    }

    fn sync_picker(
        &mut self,
        app: &mut aqua::UiApp,
        owner: NodeId,
        model: Option<&super::picker::FolderPicker>,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> Result<(), SyncOverlaysError> {
        let viewport = app.viewport();
        let mut restore_focus = None;
        if self.picker.as_ref().is_some_and(|picker| {
            model.is_none_or(|current| current.identity != picker.identity)
                || !app.host().is_open(picker.overlay)
                || picker.viewport != viewport
        }) && let Some(picker) = self.picker.take()
        {
            if model.is_some_and(|current| current.identity == picker.identity) {
                restore_focus = picker.filter.text_key().filter(|key| {
                    app.tree().focused().is_some_and(|node| {
                        app.tree().get(node).is_some_and(|record| {
                            record.key == Some(aqua_ui::tree::hash_key(key.clone()))
                        })
                    })
                });
            }
            app.close_popup(picker.overlay);
        }
        let Some(model) = model else {
            return Ok(());
        };
        let revision = model.revision();
        if self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.revision == revision && picker.theme == *theme)
        {
            return Ok(());
        }
        let (dialog, filter) = view::project_picker_dialog(model, theme, viewport, Rc::clone(emit));
        let identity = model.identity.clone();
        let creating = model.creating();
        let root = picker_root(
            dialog,
            viewport,
            editor_ui::backdrop::window_controls(app),
            theme,
            identity.clone(),
            creating,
            Rc::clone(emit),
        );
        let overlay = if let Some(picker) = &self.picker {
            app.refresh_popup(picker.overlay, root).map_err(|source| {
                SyncOverlaysError::RefreshPicker {
                    overlay: picker.overlay,
                    source,
                }
            })?;
            if picker.revision != revision && model.ready() {
                app.scroll_collection_to(view::FOLDER_SCROLL, aqua_core::Point::new(0.0, 0.0));
            }
            picker.overlay
        } else {
            let mut options = editor_ui::dialog::popup_options();
            options.dismiss = aqua_ui::overlay::DismissPolicy::MANUAL;
            app.open_popup(owner, root, options)
                .map_err(SyncOverlaysError::OpenPicker)?
        };
        self.picker = Some(Picker {
            viewport,
            theme: *theme,
            revision,
            filter,
            identity,
            overlay,
            creating,
            emit: Rc::clone(emit),
        });
        if let Some(key) = restore_focus {
            app.focus_key(key);
        }
        Ok(())
    }

    pub fn active_editor(&self) -> Option<&EditorController> {
        self.picker
            .as_ref()
            .map(|picker| &picker.filter)
            .or_else(|| self.rename.as_ref().map(|rename| &rename.editor))
    }

    pub fn request_dismissal(
        &mut self,
        app: &mut aqua::UiApp,
        event: &aqua_core::InputEvent,
        now: f64,
    ) -> Result<bool, PopoverError> {
        if let Some(picker) = &self.picker
            && app.host().service().topmost() == Some(picker.overlay)
            && matches!(event, aqua_core::InputEvent::KeyDown(key) if key.key == aqua_core::Key::Named(aqua_core::NamedKey::Escape))
        {
            if !picker.creating {
                (picker.emit)(ViewAction::DismissProjectPicker(picker.identity.clone()));
            }
            return Ok(true);
        }
        match &mut self.menu {
            Some(menu) => menu.popup.request_dismissal(app, event, now),
            None => Ok(false),
        }
    }

    #[must_use]
    pub fn is_animating(&self, app: &aqua::UiApp) -> bool {
        self.retiring
            .iter()
            .chain(self.menu.as_ref().map(|entry| &entry.popup))
            .any(|popup| popup.is_open(app) && popup.is_animating(app))
    }

    pub fn advance(&mut self, app: &mut aqua::UiApp, now: f64) -> Result<bool, PopoverError> {
        let mut animating = false;
        for popup in self
            .retiring
            .iter_mut()
            .chain(self.menu.as_mut().map(|entry| &mut entry.popup))
        {
            if popup.is_open(app) {
                let moving = popup.is_animating(app);
                popup.advance(app, now)?;
                animating |= moving || popup.is_animating(app);
            }
        }
        self.retiring.retain(|popup| popup.is_open(app));
        Ok(animating)
    }

    pub fn dispose(&mut self, app: &mut aqua::UiApp) {
        for popup in self.retiring.drain(..) {
            popup.dispose(app);
        }
        if let Some(picker) = self.picker.take() {
            app.close_popup(picker.overlay);
        }
        if let Some(menu) = self.menu.take() {
            menu.popup.dispose(app);
        }
        if let Some(rename) = self.rename.take() {
            rename.dialog.dispose(app);
        }
    }
}

impl std::fmt::Debug for SidebarOverlays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidebarOverlays")
            .field("menu", &self.menu.is_some())
            .field("rename", &self.rename.is_some())
            .field("picker", &self.picker.is_some())
            .finish_non_exhaustive()
    }
}
