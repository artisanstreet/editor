use std::rc::Rc;

use aqua_core::{Point, Size};
use aqua_ui::{
    collection_runtime::{
        Change, CollectionDescriptor, CollectionError, CollectionLayout, CollectionRole,
        CollectionSnapshot, CollectionSource, SnapshotLineage,
    },
    element::{Container, Element, Key},
    popup::PopupOptions,
    style::{Length, Style},
};
use artisan_api::{ProjectId, ThreadId};
use editor_assets::AssetId;

use super::{
    controller::{
        PickerIdentity, ProjectMenu, ProjectMenuStage, RowMenu, Sidebar, ThreadMenu, ThreadTarget,
    },
    geometry::ThreadPane,
    row::{MenuAction, menu_actions},
};
use editor_core::{Core, HostId, HostInstance, Screen};
use editor_ui::{
    kit::{Button, ButtonTone, Divider, Hover, IconSize, Row, RowItem, Space, Spaced, Surface},
    popover::Popover,
    theme::ArtisanTheme,
};

const THREAD_MENU_WIDTH: f32 = 198.0;
pub const FOLDER_SCROLL: &str = "sidebar-folder-list";
mod folders;
pub(crate) use folders::project_picker_dialog;
const COLUMN_GAP: Space = Space::S12;
const ROWS_BEFORE_LAYOUT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAction {
    Remove,
    ConfirmRemoval,
}

#[derive(Clone, Debug)]
pub enum ViewAction {
    OpenThread {
        host: HostId,
        instance: HostInstance,
        thread: ThreadId,
    },
    NewThread(Option<ProjectId>),
    Search,
    OpenHit {
        host: HostId,
        instance: HostInstance,
        hit: super::list::HitRow,
    },
    Navigate(Screen),
    OpenThreadMenu {
        host: HostId,
        instance: HostInstance,
        thread: ThreadId,
        position: Point,
    },
    DismissThreadMenu,
    DismissThreadMenuFor {
        host: HostId,
        instance: HostInstance,
        generation: u64,
    },
    ThreadMenuAction {
        host: HostId,
        instance: HostInstance,
        thread: ThreadId,
        generation: u64,
        action: MenuAction,
    },
    OpenProjectMenu {
        group: super::grouping::GroupKey,
        label: String,
        position: Point,
    },
    DismissProjectMenu {
        generation: u64,
    },
    ProjectMenuAction {
        group: super::grouping::GroupKey,
        generation: u64,
        action: ProjectAction,
    },
    SubmitRename(String),
    SubmitRenameFor {
        host: HostId,
        instance: HostInstance,
        thread: ThreadId,
        generation: u64,
        text: String,
    },
    DismissRename,
    DismissRenameFor {
        host: HostId,
        instance: HostInstance,
        thread: ThreadId,
        generation: u64,
    },
    SettleThreads(f32),
    AddProject,
    BrowseFolder {
        picker: PickerIdentity,
        destination: super::picker::Destination,
    },
    FilterFolders(PickerIdentity),
    ClearFolderFilter(PickerIdentity),
    CreateProject(PickerIdentity),
    DismissProjectPicker(PickerIdentity),
    RetryProjectIcons,
    DismissRollbackNotice,
    RetryThreads,
    ClearSearch,
    DismissError,
    RailHover(super::rail::Glyph),
    SetDarkMode(bool),
    ThreadViewport {
        pane: ThreadPane,
        viewport: aqua_ui::collection_runtime::CollectionViewport,
    },
    ThreadWheel,
    ThreadDragStarted {
        payload: editor_core::DraggedThread,
        instance: HostInstance,
        offset: Point,
    },
    ThreadDragEnded {
        host: HostId,
        instance: HostInstance,
        thread: ThreadId,
    },
}

#[derive(PartialEq, Eq)]
enum SearchMark {
    Idle,
    Searching,
    Failed(editor_core::Problem),
}

pub(super) fn visible_load_state(sidebar: &Sidebar, core: &Core) -> impl PartialEq + use<> {
    let page = sidebar
        .host_data(core)
        .filter(|host| host.is_live())
        .map(|host| {
            let page = host.thread_page(false);
            (
                page.error().cloned(),
                page.is_loaded(),
                host.project_icons_failed(),
            )
        });
    let search = match sidebar.text_search_status() {
        super::controller::TextSearchStatus::Idle => SearchMark::Idle,
        super::controller::TextSearchStatus::Searching => SearchMark::Searching,
        super::controller::TextSearchStatus::Failed(cause) => SearchMark::Failed(cause.clone()),
    };
    (page, search)
}

fn visible_state(sidebar: &Sidebar, core: &Core) -> impl PartialEq + use<> {
    (
        (
            core.screen().clone(),
            core.workspace_screen().clone(),
            core.settings().preferences().theme,
        ),
        (
            sidebar.menu.clone(),
            sidebar.menu.as_ref().map(|_| sidebar.menu_generation),
            sidebar.rename.clone(),
            sidebar.rename.as_ref().map(|_| sidebar.rename_generation),
            sidebar.error.clone(),
        ),
        (
            sidebar.host.clone(),
            sidebar.open.clone(),
            sidebar.lists.revision(),
        ),
        (visible_load_state(sidebar, core), sidebar.text_search_gap()),
        sidebar
            .picker
            .as_ref()
            .map(|picker| (picker.identity.clone(), picker.revision())),
    )
}

fn editable(core: &Core, host: &HostId, instance: HostInstance) -> bool {
    core.host_if_instance(host, instance)
        .is_some_and(|current| !super::machines::offline(current))
}

pub fn dispatch(sidebar: &mut Sidebar, core: &mut Core, action: ViewAction) -> bool {
    match &action {
        ViewAction::ThreadViewport { pane, viewport } => {
            let before = visible_load_state(sidebar, core);
            let retry_moved = sidebar.report_thread_viewport(core, *pane, *viewport);
            retry_moved || before != visible_load_state(sidebar, core)
        }
        ViewAction::ThreadWheel => {
            let before = visible_load_state(sidebar, core);
            sidebar.page_at_viewport(core, true);
            before != visible_load_state(sidebar, core)
        }
        ViewAction::ThreadDragStarted {
            payload,
            instance,
            offset,
        } => {
            if editable(core, &payload.host, *instance) {
                sidebar.drag = Some((payload.host.clone(), *instance, payload.thread.clone()));
                sidebar
                    .effects
                    .push(super::controller::SidebarEffect::ShowDragPreview {
                        payload: payload.clone(),
                        offset: *offset,
                    });
            }
            false
        }
        ViewAction::ThreadDragEnded {
            host,
            instance,
            thread,
        } => {
            if sidebar.drag.as_ref() == Some(&(host.clone(), *instance, thread.clone())) {
                sidebar.drag = None;
                sidebar
                    .effects
                    .push(super::controller::SidebarEffect::HideDragPreview);
            }
            false
        }
        ViewAction::OpenThread { .. }
        | ViewAction::NewThread(_)
        | ViewAction::Search
        | ViewAction::OpenHit { .. }
        | ViewAction::Navigate(_)
        | ViewAction::OpenThreadMenu { .. }
        | ViewAction::DismissThreadMenu
        | ViewAction::DismissThreadMenuFor { .. }
        | ViewAction::ThreadMenuAction { .. }
        | ViewAction::OpenProjectMenu { .. }
        | ViewAction::DismissProjectMenu { .. }
        | ViewAction::ProjectMenuAction { .. }
        | ViewAction::SubmitRename(_)
        | ViewAction::SubmitRenameFor { .. }
        | ViewAction::DismissRename
        | ViewAction::DismissRenameFor { .. }
        | ViewAction::SettleThreads(_)
        | ViewAction::AddProject
        | ViewAction::BrowseFolder { .. }
        | ViewAction::FilterFolders(_)
        | ViewAction::ClearFolderFilter(_)
        | ViewAction::CreateProject(_)
        | ViewAction::DismissProjectPicker(_)
        | ViewAction::RetryProjectIcons
        | ViewAction::DismissRollbackNotice
        | ViewAction::RetryThreads
        | ViewAction::ClearSearch
        | ViewAction::DismissError
        | ViewAction::RailHover(_)
        | ViewAction::SetDarkMode(_) => {
            let before = visible_state(sidebar, core);
            let animated = apply(sidebar, core, action);
            animated || before != visible_state(sidebar, core)
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive match over every sidebar action keeps each action next to its host and generation checks"
)]
fn apply(sidebar: &mut Sidebar, core: &mut Core, action: ViewAction) -> bool {
    match action {
        ViewAction::OpenThread {
            host,
            instance,
            thread,
        } => {
            if sidebar
                .host_data(core)
                .map(|current| (&current.id, current.instance()))
                == Some((&host, instance))
            {
                sidebar.open_thread(core, thread);
            } else if core.host_if_instance(&host, instance).is_some() {
                core.navigate(Screen::Thread { host, thread });
            }
        }
        ViewAction::NewThread(project) => sidebar.new_thread(core, project),
        ViewAction::Search => {
            sidebar.search_text(core);
            sidebar.sync(core, core.clock().timestamp());
        }
        ViewAction::OpenHit {
            host,
            instance,
            hit,
        } => {
            if sidebar
                .host_data(core)
                .map(|current| (&current.id, current.instance()))
                == Some((&host, instance))
            {
                sidebar.open_thread(core, hit.thread.clone());
                sidebar
                    .effects
                    .push(super::controller::SidebarEffect::Reveal(hit));
            }
        }
        ViewAction::Navigate(screen) => core.navigate(screen),
        ViewAction::OpenThreadMenu {
            host,
            instance,
            thread,
            position,
        } => {
            if editable(core, &host, instance) {
                sidebar.menu_generation = sidebar.menu_generation.wrapping_add(1);
                sidebar.menu = Some(RowMenu::Thread(ThreadMenu {
                    target: ThreadTarget {
                        host,
                        instance,
                        thread,
                    },
                    position,
                }));
            }
        }
        ViewAction::DismissThreadMenu => sidebar.menu = None,
        ViewAction::DismissThreadMenuFor {
            host,
            instance,
            generation,
        } => {
            if sidebar.menu_generation == generation
                && matches!(
                    &sidebar.menu,
                    Some(RowMenu::Thread(menu))
                        if menu.target.host == host && menu.target.instance == instance
                )
            {
                sidebar.menu = None;
            }
        }
        ViewAction::ThreadMenuAction {
            host,
            instance,
            thread,
            generation,
            action,
        } => {
            use editor_core::ThreadEdit;
            let target = ThreadTarget {
                host,
                instance,
                thread,
            };
            if sidebar.menu_generation != generation
                || !matches!(&sidebar.menu, Some(RowMenu::Thread(menu)) if menu.target == target)
                || !editable(core, &target.host, instance)
            {
                return false;
            }
            sidebar.menu = None;
            match action {
                MenuAction::Settle { observed_seq } => {
                    sidebar.edit(core, &target, ThreadEdit::Settle { observed_seq });
                    sidebar.mark_dirty();
                }
                MenuAction::Rename => {
                    sidebar.rename_generation = sidebar.rename_generation.wrapping_add(1);
                    sidebar.rename = Some(target);
                }
                MenuAction::MarkUnread => {
                    sidebar.edit(core, &target, ThreadEdit::MarkUnread);
                    sidebar.mark_dirty();
                }
                MenuAction::Archive => {
                    sidebar.edit(core, &target, ThreadEdit::Archive);
                    sidebar.mark_dirty();
                }
            }
        }
        ViewAction::OpenProjectMenu {
            group,
            label,
            position,
        } => {
            if !sidebar.project_members(core, &group).is_empty() {
                sidebar.menu_generation = sidebar.menu_generation.wrapping_add(1);
                sidebar.menu = Some(RowMenu::Project(ProjectMenu {
                    group,
                    label,
                    position,
                    stage: ProjectMenuStage::Actions,
                }));
            }
        }
        ViewAction::DismissProjectMenu { generation } => {
            if sidebar.menu_generation == generation
                && matches!(sidebar.menu, Some(RowMenu::Project(_)))
            {
                sidebar.menu = None;
            }
        }
        ViewAction::ProjectMenuAction {
            group,
            generation,
            action,
        } => {
            let Some(RowMenu::Project(menu)) = &mut sidebar.menu else {
                return false;
            };
            if sidebar.menu_generation != generation || menu.group != group {
                return false;
            }
            match (menu.stage, action) {
                (ProjectMenuStage::Actions, ProjectAction::Remove) => {
                    menu.stage = ProjectMenuStage::ConfirmingRemoval;
                }
                (ProjectMenuStage::ConfirmingRemoval, ProjectAction::ConfirmRemoval) => {
                    sidebar.menu = None;
                    sidebar.remove_project(core, &group);
                }
                (ProjectMenuStage::Actions, ProjectAction::ConfirmRemoval)
                | (ProjectMenuStage::ConfirmingRemoval, ProjectAction::Remove) => return false,
            }
        }
        ViewAction::SubmitRename(text) => sidebar.submit_rename(core, &text),
        ViewAction::SubmitRenameFor {
            host,
            instance,
            thread,
            generation,
            text,
        } => {
            if sidebar.rename.as_ref()
                == Some(&ThreadTarget {
                    host: host.clone(),
                    instance,
                    thread,
                })
                && sidebar.rename_generation == generation
                && editable(core, &host, instance)
            {
                sidebar.submit_rename(core, &text);
            }
        }
        ViewAction::DismissRename => sidebar.rename = None,
        ViewAction::DismissRenameFor {
            host,
            instance,
            thread,
            generation,
        } => {
            if sidebar.rename_generation == generation
                && sidebar.rename.as_ref()
                    == Some(&ThreadTarget {
                        host: host.clone(),
                        instance,
                        thread,
                    })
                && editable(core, &host, instance)
            {
                sidebar.rename = None;
            }
        }
        ViewAction::SettleThreads(direction) => {
            sidebar.settle_thread_face(core.clock().now(), direction);
            return true;
        }
        ViewAction::AddProject => sidebar.add_project(core),
        ViewAction::BrowseFolder {
            picker,
            destination,
        } => {
            if sidebar.picker_identity(core).as_ref() == Some(&picker) {
                sidebar.browse(core, destination);
            }
        }
        ViewAction::FilterFolders(identity) => {
            if let Some(picker) = &mut sidebar.picker
                && picker.identity == identity
            {
                picker.filter_changed(false);
                sidebar.mark_dirty();
            }
        }
        ViewAction::ClearFolderFilter(identity) => {
            if let Some(picker) = &mut sidebar.picker
                && picker.identity == identity
            {
                picker.filter_changed(true);
                sidebar.mark_dirty();
            }
        }
        ViewAction::CreateProject(picker) => {
            if sidebar.picker_identity(core).as_ref() == Some(&picker) {
                sidebar.create_project(core);
            }
        }
        ViewAction::DismissProjectPicker(picker) => {
            if sidebar.picker_identity(core).as_ref() == Some(&picker) {
                sidebar.dismiss_picker();
            }
        }
        ViewAction::RetryProjectIcons => sidebar.retry_project_icons(core),
        ViewAction::DismissRollbackNotice => sidebar.dismiss_rollback_notice(core),
        ViewAction::RetryThreads => sidebar.retry_threads(core),
        ViewAction::ClearSearch => {
            let now = core.clock().timestamp();
            sidebar.clear_search(core, now);
        }
        ViewAction::DismissError => sidebar.error = None,
        ViewAction::RailHover(glyph) => {
            return sidebar.rail_motion.play(glyph, core.clock().now());
        }
        ViewAction::SetDarkMode(dark) => {
            if let Err(error) = core.set_setting("dark_mode", dark.into()) {
                tracing::error!(error = %::diagnostics::chain(&error), "saving the theme");
                sidebar.error = Some(editor_core::Problem::caused_by(
                    "Couldn't save the theme.",
                    &error,
                ));
            }
        }
        ViewAction::ThreadViewport { .. }
        | ViewAction::ThreadWheel
        | ViewAction::ThreadDragStarted { .. }
        | ViewAction::ThreadDragEnded { .. } => {}
    }
    false
}

pub(crate) fn thread_menu(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    viewport: Size,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<(Element, PopupOptions)> {
    let Some(RowMenu::Thread(menu)) = &sidebar.menu else {
        return None;
    };
    let host = menu.target.owner(core)?;
    let thread = host.threads.get(&menu.target.thread)?;
    let row = sidebar.lists.row(&host.id, &menu.target.thread)?;
    let actions = menu_actions(row, thread);
    let mut content = Container::column().style(Style::new().width(Length::Px(THREAD_MENU_WIDTH)));
    for action in actions {
        if action == MenuAction::Archive {
            content = content.child(Divider::Rule.build(theme, Surface::Menu.padding_px()));
        }
        let (id, icon, label, hover) = match action {
            MenuAction::Settle { .. } => (
                "sidebar-menu-settle",
                AssetId::TABLER_CIRCLE_CHECK,
                "Settle Thread",
                Hover::Neutral,
            ),
            MenuAction::Rename => (
                "sidebar-menu-rename",
                AssetId::TABLER_PENCIL,
                "Rename Thread",
                Hover::Neutral,
            ),
            MenuAction::MarkUnread => (
                "sidebar-menu-unread",
                AssetId::TABLER_BELL,
                "Mark as Unread",
                Hover::Neutral,
            ),
            MenuAction::Archive => (
                "sidebar-menu-archive",
                AssetId::TABLER_ARCHIVE,
                "Archive Thread",
                Hover::Destructive,
            ),
        };
        let icon_color = match hover {
            Hover::Destructive => theme.colors.destructive_text,
            Hover::Neutral => theme.colors.text_muted,
        };
        let selected_thread = menu.target.thread.clone();
        let selected_host = host.id.clone();
        let selected_instance = host.instance();
        let generation = sidebar.menu_generation;
        let selected_emit = Rc::clone(emit);
        let item = RowItem::new(id, *theme, Row::MenuItem, Surface::Menu, label)
            .trailing(IconSize::Md.glyph(icon, icon_color.to_reference_paint()))
            .on_activate(move || {
                selected_emit(ViewAction::ThreadMenuAction {
                    host: selected_host.clone(),
                    instance: selected_instance,
                    thread: selected_thread.clone(),
                    generation,
                    action,
                });
            });
        content = content.child(match hover {
            Hover::Destructive => item.destructive().build(),
            Hover::Neutral => item.build(),
        });
    }
    let dismiss = Rc::clone(emit);
    let dismiss_host = host.id.clone();
    let dismiss_instance = host.instance();
    let dismiss_generation = sidebar.menu_generation;
    Some(
        Popover::new(
            "sidebar-menu",
            "Thread actions",
            menu.position,
            *theme,
            content.build().with_key("thread-menu-hover-surface"),
            viewport,
            move || {
                dismiss(ViewAction::DismissThreadMenuFor {
                    host: dismiss_host.clone(),
                    instance: dismiss_instance,
                    generation: dismiss_generation,
                });
            },
        )
        .into_parts(),
    )
}

pub(crate) fn project_menu(
    daemon: bool,
    sidebar: &Sidebar,
    theme: &ArtisanTheme,
    viewport: Size,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<(Element, PopupOptions)> {
    let Some(RowMenu::Project(menu)) = &sidebar.menu else {
        return None;
    };
    let generation = sidebar.menu_generation;
    let (id, label, action) = match menu.stage {
        ProjectMenuStage::Actions => (
            "sidebar-menu-remove-project",
            if daemon {
                "Archive Project"
            } else {
                "Remove Project"
            },
            ProjectAction::Remove,
        ),
        ProjectMenuStage::ConfirmingRemoval => (
            "sidebar-menu-confirm-remove-project",
            if daemon { "Archive" } else { "Remove" },
            ProjectAction::ConfirmRemoval,
        ),
    };
    let selected_group = menu.group.clone();
    let selected_emit = Rc::clone(emit);
    let item = RowItem::new(id, *theme, Row::MenuItem, Surface::Menu, label)
        .trailing(IconSize::Md.glyph(
            if daemon {
                AssetId::TABLER_ARCHIVE
            } else {
                AssetId::TABLER_TRASH
            },
            theme.colors.destructive_text.to_reference_paint(),
        ))
        .on_activate(move || {
            selected_emit(ViewAction::ProjectMenuAction {
                group: selected_group.clone(),
                generation,
                action,
            });
        })
        .destructive()
        .build();
    let content = Container::column()
        .style(Style::new().width(Length::Px(THREAD_MENU_WIDTH)))
        .children(match menu.stage {
            ProjectMenuStage::Actions => None,
            ProjectMenuStage::ConfirmingRemoval => Some(removal_notice(theme, &menu.label, daemon)),
        })
        .child(item);
    let dismiss = Rc::clone(emit);
    Some(
        Popover::new(
            "sidebar-menu",
            "Project actions",
            menu.position,
            *theme,
            content.build().with_key("thread-menu-hover-surface"),
            viewport,
            move || dismiss(ViewAction::DismissProjectMenu { generation }),
        )
        .into_parts(),
    )
}

fn removal_notice(theme: &ArtisanTheme, label: &str, daemon: bool) -> Element {
    use editor_ui::kit::TextRole;
    Container::column()
        .child(
            Container::column()
                .spaced(Space::S4)
                .padded(Space::S12)
                .child(
                    TextRole::Label
                        .text(
                            theme,
                            if daemon {
                                format!("Archive {label}?")
                            } else {
                                format!("Remove {label}?")
                            },
                        )
                        .wrap(true)
                        .build(),
                )
                .child(
                    TextRole::Caption
                        .text(
                            theme,
                            "Its threads disappear from the list. The folder and its files stay.",
                        )
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .wrap(true)
                        .build(),
                )
                .build(),
        )
        .child(Divider::Rule.build(theme, Surface::Menu.padding_px()))
        .build()
}

pub(crate) fn rename_editor(
    sidebar: &Sidebar,
    core: &Core,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<editor_ui::text::mount::EditorController> {
    use editor_ui::text::{
        Editor, Mode,
        mount::{EditorController, EditorEvent},
    };

    let target = sidebar.rename.as_ref()?;
    let host = target.owner(core)?;
    let thread = target.thread.clone();
    let title = host
        .threads
        .get(&thread)
        .and_then(|thread| thread.title.as_deref())
        .unwrap_or_default();
    let mut editor = Editor::new(title, Mode::SingleLine);
    editor.select_all();
    let state = Rc::new(std::cell::RefCell::new(editor));
    let submitted = Rc::clone(&state);
    let host_id = host.id.clone();
    let instance = host.instance();
    let generation = sidebar.rename_generation;
    Some(EditorController::from_shared(state, move |event| {
        if event == EditorEvent::Submitted {
            emit(ViewAction::SubmitRenameFor {
                host: host_id.clone(),
                instance,
                thread: thread.clone(),
                generation,
                text: submitted.borrow().text().to_owned(),
            });
        }
    }))
}

pub fn search_editor(
    sidebar: &Sidebar,
    theme: &ArtisanTheme,
    now: web_time::Instant,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Element {
    use editor_ui::text::{
        Mode,
        mount::{EditorController, EditorEvent},
    };

    EditorController::from_shared(Rc::clone(&sidebar.search), move |event| {
        if event == EditorEvent::Changed {
            emit(ViewAction::Search);
        }
    })
    .element_with_notice_keyed(
        "sidebar-thread-search",
        Mode::SingleLine,
        theme,
        &sidebar.thread_turn.placeholder(now, None),
        true,
        false,
    )
}

pub(crate) fn rename_dialog(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    editor: &editor_ui::text::mount::EditorController,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<editor_ui::dialog::Dialog> {
    let target = sidebar.rename.as_ref()?;
    let host = target.owner(core)?;
    let thread = target.thread.clone();
    let host_id = host.id.clone();
    let instance = host.instance();
    let generation = sidebar.rename_generation;
    let input = editor.element_with_notice_keyed(
        "sidebar-rename-input",
        editor_ui::text::Mode::SingleLine,
        theme,
        "Thread title",
        true,
        false,
    );
    let content = Surface::Field.build(theme, vec![input]);
    Some(
        editor_ui::dialog::Dialog::new("sidebar-rename", *theme, "Rename Thread", content)
            .stacked()
            .max_width(480.0)
            .on_dismiss(move |_| {
                emit(ViewAction::DismissRenameFor {
                    host: host_id.clone(),
                    instance,
                    thread: thread.clone(),
                    generation,
                });
            }),
    )
}

pub const ROOT_KEY: &str = "sidebar-root";

pub fn thread_drag(
    sidebar: &Sidebar,
    workspace: Element,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    use aqua_core::InputEvent;
    use aqua_ui::input::{
        DragPayload, DragRequest, EventPhase, InputKind, InputResponse, RoutedInput,
    };

    use super::row::Press;
    let moving = Rc::clone(&sidebar.thread_press);
    let start = Rc::clone(emit);
    let end = Rc::clone(emit);
    let finished = Rc::clone(&sidebar.thread_press);
    workspace
        .on_input(InputKind::PointerMove, EventPhase::Capture, move |event| {
            let RoutedInput::Native(InputEvent::PointerMove(pointer)) = &event.input else {
                return InputResponse::default();
            };
            let moving = moving.borrow();
            let Press::Dragging(grip) = &*moving else {
                return InputResponse::default();
            };
            if grip.contact != pointer.contact || pointer.buttons & 1 == 0 {
                return InputResponse::default();
            }
            start(ViewAction::ThreadDragStarted {
                payload: grip.payload.clone(),
                instance: grip.instance,
                offset: grip.offset,
            });
            InputResponse {
                drag: DragRequest::Start(DragPayload::new(grip.payload.clone())),
                ..InputResponse::handled()
            }
        })
        .on_input(InputKind::DragEnd, EventPhase::Bubble, move |event| {
            if let RoutedInput::DragEnd { payload, .. } = &event.input
                && payload.get::<editor_core::DraggedThread>().is_some()
                && let Press::Dragging(grip) = finished.take()
            {
                end(ViewAction::ThreadDragEnded {
                    host: grip.payload.host,
                    instance: grip.instance,
                    thread: grip.payload.thread,
                });
            }
            InputResponse::default()
        })
}

pub fn thread_face_keys(sidebar: &Sidebar, area: Element, emit: Rc<dyn Fn(ViewAction)>) -> Element {
    use super::faces::Turn;
    use aqua_core::{InputEvent, Key, NamedKey};
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};

    let motion = sidebar.thread_turn;
    area.on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
        if !matches!(motion, Turn::Rest(_)) || event.target != event.current_target {
            return InputResponse::default();
        }
        let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
            return InputResponse::default();
        };
        let direction = match key.key {
            Key::Named(NamedKey::Left) => -1.0,
            Key::Named(NamedKey::Right) => 1.0,
            Key::Named(_) | Key::Char(_) => return InputResponse::default(),
        };
        emit(ViewAction::SettleThreads(direction));
        InputResponse {
            stop_propagation: true,
            ..InputResponse::handled()
        }
    })
}

fn thread_list_item(lead: f32, row: Element) -> Element {
    if lead <= 0.0 {
        return row;
    }
    Container::column()
        .width(Length::Pct(100.0))
        .children((lead > 0.0).then(|| Container::new().height(lead).build().aria_hidden()))
        .child(row)
        .build()
}

fn project_header(
    theme: &ArtisanTheme,
    group: &super::grouping::GroupKey,
    label: String,
    mark: Option<Element>,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let row = RowItem::new(
        format!("sidebar-project-{group}"),
        *theme,
        super::geometry::HEADING,
        super::geometry::LIST,
        label.clone(),
    );
    project_actions(
        match mark {
            Some(mark) => row.leading(mark).build(),
            None => row.build(),
        },
        group,
        label,
        emit,
    )
}

pub fn project_actions(
    row: Element,
    group: &super::grouping::GroupKey,
    label: String,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    use aqua_core::{InputEvent, PointerButton};
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
    let open = {
        let emit = Rc::clone(emit);
        let group = group.clone();
        Rc::new(move |position: Point| {
            emit(ViewAction::OpenProjectMenu {
                group: group.clone(),
                label: label.clone(),
                position,
            });
            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
    };
    let open_by_key = Rc::clone(&open);
    row.aria_description("Project actions: Shift+F10")
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            if let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input
                && super::row::opens_aqua_keyboard_menu(key)
            {
                open_by_key(Point::new(event.bounds.x, event.bounds.bottom()))
            } else {
                InputResponse::default()
            }
        })
        .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
            if let RoutedInput::Native(InputEvent::PointerDown(pointer, PointerButton::Secondary)) =
                &event.input
            {
                open(pointer.position)
            } else {
                InputResponse::default()
            }
        })
}

pub type ThreadVisualFactory = Rc<dyn Fn(&super::list::RowData, &str) -> super::row::RowVisuals>;

#[derive(Debug, PartialEq, Eq)]
pub struct Typing {
    pub title: String,
    pub shown: String,
}

pub type TypedTitles = std::collections::HashMap<ThreadId, Typing>;

struct DrawnList {
    version: CollectionSnapshot,
    look: u64,
    typed: Rc<TypedTitles>,
    entries: super::geometry::Entries,
}

#[derive(Default)]
struct DrawnPane {
    lineage: SnapshotLineage,
    last: Option<DrawnList>,
}

#[derive(Default)]
pub(super) struct DrawnLists {
    inbox: std::cell::RefCell<DrawnPane>,
    settled: std::cell::RefCell<DrawnPane>,
}

struct Edition {
    version: CollectionSnapshot,
    changes: Option<(u64, Vec<Change>)>,
}

impl DrawnLists {
    fn edition(
        &self,
        pane: ThreadPane,
        look: u64,
        lists: &super::list::Lists,
        entries: &super::geometry::Entries,
        typed: &Rc<TypedTitles>,
    ) -> Edition {
        let mut drawn = match pane {
            ThreadPane::Inbox => &self.inbox,
            ThreadPane::Settled => &self.settled,
        }
        .borrow_mut();
        let revision = drawn.last.as_ref().map_or(0, |last| last.version.revision);
        let changes = drawn
            .last
            .as_ref()
            .filter(|last| last.look == look)
            .map(|last| {
                let retyped: std::collections::BTreeSet<_> = typed
                    .keys()
                    .chain(last.typed.keys())
                    .flat_map(|thread| lists.rows_named(thread))
                    .filter_map(|row| entries.find(row))
                    .collect();
                entries.changes_since(&last.entries, retyped.into_iter())
            });
        let version = drawn.lineage.at(match &changes {
            Some(changes) if changes.is_empty() => revision,
            Some(_) | None => revision + 1,
        });
        drawn.last = Some(DrawnList {
            version,
            look,
            typed: Rc::clone(typed),
            entries: entries.clone(),
        });
        Edition {
            version,
            changes: changes.map(|changes| (revision, changes)),
        }
    }
}

#[derive(Clone, Copy, Hash)]
struct Computer {
    instance: HostInstance,
    offline: bool,
}

struct ProjectIcon {
    mark: editor_ui::project_mark::Mark,
    drawn: (Option<aqua_core::ImageId>, Option<AssetId>),
}

impl ProjectIcon {
    fn of(host: &editor_core::HostData, project: &ProjectId, theme: &ArtisanTheme) -> Self {
        use editor_ui::project_mark::{Forge, Mark, icon};
        let mode = theme.colors.mode;
        Self {
            mark: Mark::of(host, project, mode),
            drawn: (
                icon(host, project, mode).map(|image| image.id()),
                match Forge::of(host.repository(project), mode) {
                    Forge::Folder => None,
                    Forge::Repository { asset, .. } => Some(asset),
                },
            ),
        }
    }
}

struct ThreadList {
    owner: (HostId, HostInstance),
    computers: std::collections::BTreeMap<HostId, Computer>,
    icons: std::collections::BTreeMap<super::grouping::GroupKey, ProjectIcon>,
    epoch: u64,
    theme: ArtisanTheme,
    viewport: ThreadViewport,
    visuals: ThreadVisualFactory,
    typed: Rc<TypedTitles>,
    edition: Edition,
    press: super::row::ThreadPress,
    emit: Rc<dyn Fn(ViewAction)>,
    entries: super::geometry::Entries,
}

impl ThreadList {
    fn lead(&self, index: usize) -> f32 {
        let inset = if index == 0 { self.viewport.top } else { 0.0 };
        self.entries.lead(index) + inset
    }

    fn height(&self, index: usize) -> f32 {
        self.lead(index) + self.entries.height(index, &self.theme)
    }

    fn typed(&self, row: &super::list::RowData) -> Option<&str> {
        self.typed
            .get(&row.id)
            .filter(|typing| row.matched.is_empty() && typing.title == row.title.as_str())
            .map(|typing| typing.shown.as_str())
    }

    fn revision(&self, index: usize) -> u64 {
        use super::geometry::Entry;
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut drawn = DefaultHasher::new();
        (
            self.epoch,
            self.lead(index).to_bits(),
            self.viewport.left.to_bits(),
            &self.owner,
        )
            .hash(&mut drawn);
        match self.entries.at(index) {
            Entry::Thread(row) => {
                row.drawn().hash(&mut drawn);
                self.typed(row).hash(&mut drawn);
                self.computers
                    .get(&row.host)
                    .map(|computer| (computer.instance, computer.offline))
                    .hash(&mut drawn);
            }
            Entry::Project(section) => {
                (&section.group.key, &section.group.label).hash(&mut drawn);
                self.icons
                    .get(&section.group.key)
                    .map(|icon| &icon.drawn)
                    .hash(&mut drawn);
            }
            Entry::Hit(hit) => hit.hash(&mut drawn),
            Entry::Heading(label) => label.hash(&mut drawn),
        }
        drawn.finish()
    }

    fn content(&self, index: usize) -> Element {
        use super::geometry::Entry;
        let entry = self.entries.at(index);
        let content = match entry {
            Entry::Thread(row) => self.thread(row),
            Entry::Hit(hit) => self.hit(hit),
            Entry::Project(section) => project_header(
                &self.theme,
                &section.group.key,
                section.group.label.clone(),
                self.icons
                    .get(&section.group.key)
                    .map(|icon| icon.mark.view(self.theme.colors.text_muted)),
                &self.emit,
            ),
            Entry::Heading(label) => RowItem::new(
                format!("sidebar-heading-{label}"),
                self.theme,
                super::geometry::HEADING,
                super::geometry::LIST,
                label,
            )
            .build(),
        };
        let lamp = match entry {
            Entry::Thread(row) if row.selected => Some(editor_ui::carved::lamp::Lamp::Left.layer(
                &self.theme,
                0.0,
                self.entries.height(index, &self.theme) / 2.0,
                &row.id,
            )),
            Entry::Thread(_) | Entry::Hit(_) | Entry::Project(_) | Entry::Heading(_) => None,
        };
        thread_list_item(
            self.lead(index),
            Container::column()
                .width(Length::Pct(100.0))
                .style(self.viewport.content_style())
                .children(lamp)
                .child(content)
                .build(),
        )
    }

    fn thread(&self, row: &super::list::RowData) -> Element {
        let Some(computer) = self.computers.get(&row.host) else {
            return Container::new().build().aria_hidden();
        };
        let theme = if computer.offline {
            super::machines::greyed(&self.theme)
        } else {
            self.theme
        };
        let title = self.typed(row).unwrap_or(row.title.as_str());
        super::row::build(
            row,
            computer.instance,
            (!computer.offline)
                .then(|| super::row::drag(row))
                .flatten()
                .map(|payload| (payload, Rc::clone(&self.press))),
            (self.visuals)(row, title),
            &theme,
            &self.emit,
        )
    }

    fn hit(&self, hit: &super::list::HitRow) -> Element {
        let emit = Rc::clone(&self.emit);
        let (host, instance) = self.owner.clone();
        let opened = hit.clone();
        super::row::hit(&self.theme, hit, move || {
            emit(ViewAction::OpenHit {
                host: host.clone(),
                instance,
                hit: opened.clone(),
            });
        })
    }
}

impl CollectionSource for ThreadList {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn key(&self, index: usize) -> Key {
        Key::U64(self.entries.key(index))
    }

    fn row_revision(&self, index: usize) -> Option<u64> {
        Some(self.revision(index))
    }

    fn snapshot(&self) -> Option<CollectionSnapshot> {
        Some(self.edition.version)
    }

    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        self.edition
            .changes
            .as_ref()
            .filter(|(since, _)| *since == revision)
            .map(|(_, changes)| changes.clone())
    }

    fn layout(&self, available_width: f32) -> CollectionLayout {
        CollectionLayout {
            content_width: available_width,
            column_widths: Vec::new(),
        }
    }

    fn row(&self, index: usize, _layout: &CollectionLayout) -> Element {
        Container::new()
            .child(self.content(index))
            .build()
            .role(aqua_core::Role::ListItem)
    }

    fn header(&self, _layout: &CollectionLayout) -> Option<Element> {
        None
    }

    fn role(&self) -> CollectionRole {
        CollectionRole::List
    }

    fn validate(&self) -> Result<(), CollectionError> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ThreadViewport {
    pub left: f32,
    pub top: f32,
}

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the scroll clip reaches the frame while row content keeps its one-sided inset"
)]
impl ThreadViewport {
    #[must_use]
    pub fn frame_style(self) -> Style {
        Style::new().margin_insets(aqua_core::Insets {
            left: -self.left,
            ..aqua_core::Insets::default()
        })
    }

    #[must_use]
    pub fn content_style(self) -> Style {
        Style::new().padding_insets(aqua_core::Insets {
            left: self.left,
            ..aqua_core::Insets::default()
        })
    }
}

#[derive(Debug)]
pub struct ShownThreads {
    pub viewport: ThreadViewport,
    pub entries: super::geometry::Entries,
    pub pane: ThreadPane,
    pub reduced_motion: bool,
    pub typed: Rc<TypedTitles>,
}

pub fn thread_list(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    shown: ShownThreads,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<CollectionDescriptor> {
    let ShownThreads {
        viewport,
        entries,
        pane,
        reduced_motion,
        typed,
    } = shown;
    let host = sidebar.host_data(core)?;
    let owner = (host.id.clone(), host.instance());
    let epoch = sidebar.row_epoch(theme, reduced_motion);
    let computers: std::collections::BTreeMap<_, _> = core
        .hosts()
        .map(|(_, host)| {
            (
                host.id.clone(),
                Computer {
                    instance: host.instance(),
                    offline: super::machines::offline(host),
                },
            )
        })
        .collect();
    let icons: std::collections::BTreeMap<_, ProjectIcon> = entries
        .sections()
        .filter_map(|section| {
            Some((
                section.group.key.clone(),
                ProjectIcon::of(core.host(&section.host)?, &section.project, theme),
            ))
        })
        .collect();
    let look = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut look = DefaultHasher::new();
        (&owner, epoch, &computers).hash(&mut look);
        (viewport.left.to_bits(), viewport.top.to_bits()).hash(&mut look);
        for (group, icon) in &icons {
            (group, &icon.drawn).hash(&mut look);
        }
        look.finish()
    };
    let edition = sidebar
        .drawn_lists
        .edition(pane, look, &sidebar.lists, &entries, &typed);
    let list = Rc::new(ThreadList {
        owner,
        computers,
        icons,
        epoch,
        theme: *theme,
        viewport,
        visuals: sidebar.thread_visual_factory(theme, reduced_motion),
        typed,
        edition,
        press: Rc::clone(&sidebar.thread_press),
        emit: sidebar.row_emit(emit),
        entries,
    });
    let mut descriptor = CollectionDescriptor::new(
        Rc::<ThreadList>::clone(&list),
        vec![
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        ],
        true,
        super::geometry::THREAD.height(theme),
        ROWS_BEFORE_LAYOUT,
    );
    descriptor.overscan_pixels = Some(super::geometry::READ_AHEAD);
    descriptor.initial_height = Some({
        let list = Rc::clone(&list);
        Rc::new(move |index| list.height(index))
    });
    descriptor.on_viewport = Some({
        let emit = Rc::clone(&list.emit);
        Rc::new(move |viewport| emit(ViewAction::ThreadViewport { pane, viewport }))
    });
    Some(descriptor)
}

pub fn thread_entries_view(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    shown: ShownThreads,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    use aqua_ui::input::{EventPhase, InputKind, InputResponse};

    let pane = shown.pane;
    let wheeled = sidebar.row_emit(Rc::clone(&emit));
    let list = thread_list(sidebar, core, theme, shown, emit)?;
    Some(
        Element::collection(list)
            .with_key(pane.scroller())
            .on_input(InputKind::Scroll, EventPhase::Bubble, move |_| {
                wheeled(ViewAction::ThreadWheel);
                InputResponse::default()
            }),
    )
}

fn working_threads(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    reduced_motion: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let entries = sidebar
        .lists
        .entries(sidebar.host_data(core)?, super::faces::Face::Working);
    thread_entries_view(
        sidebar,
        core,
        theme,
        ShownThreads {
            viewport: ThreadViewport {
                left: 0.0,
                top: 0.0,
            },
            entries,
            pane: ThreadPane::Inbox,
            reduced_motion,
            typed: Rc::default(),
        },
        Rc::clone(emit),
    )
}

pub fn build(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    visible: bool,
    now: web_time::Instant,
    reduced_motion: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    if let Screen::Settings(page) = core.workspace_screen() {
        let navigate = Rc::clone(emit);
        let navigate_to: Rc<dyn Fn(editor_core::SettingsPage)> =
            Rc::new(move |page| navigate(ViewAction::Navigate(Screen::Settings(page))));
        return super::settings_nav::build(
            sidebar.host_data(core),
            Some(*page),
            theme,
            &navigate_to,
        );
    }
    let rail = super::rail::build(sidebar, core, theme, now, emit);
    let mut column = Container::column()
        .height(Length::Pct(100.0))
        .spaced(COLUMN_GAP)
        .style(
            Style::new()
                .flex_grow(1.0)
                .min_width(Length::Pct(0.0))
                .min_height(Length::Pct(0.0)),
        );
    if visible {
        let list = working_threads(sidebar, core, theme, reduced_motion, emit)
            .unwrap_or_else(|| Container::new().style(Style::new().flex_grow(1.0)).build());
        column = column.child(
            Container::new()
                .style(Style::new().flex_grow(1.0).min_height(Length::Pct(0.0)))
                .child(list)
                .child(sidebar.threads_edges.band(
                    "sidebar-threads-edge-top",
                    editor_ui::scroll_edge::Edge::Top,
                    theme.colors.background,
                ))
                .child(sidebar.threads_edges.band(
                    "sidebar-threads-edge-bottom",
                    editor_ui::scroll_edge::Edge::Bottom,
                    theme.colors.background,
                ))
                .build()
                .with_key("sidebar-threads-hover-surface"),
        );
        if let Some(host) = sidebar.host_data(core) {
            if host.is_live()
                && let Some(error) = host.thread_page(false).error()
            {
                column = column.child(problem_with_action(
                    theme,
                    ("sidebar-threads-problem", error),
                    (
                        "sidebar-threads-retry",
                        "Try again",
                        ViewAction::RetryThreads,
                    ),
                    emit,
                ));
            }
            if host.project_icons_failed() {
                let retry = Rc::clone(emit);
                column = column.child(
                    Button::text(
                        "sidebar-metadata-retry",
                        *theme,
                        ButtonTone::Neutral,
                        "Load project icons again",
                    )
                    .on_activate(move |_| retry(ViewAction::RetryProjectIcons))
                    .build(),
                );
            }
        }
        if let Some(error) = &sidebar.error {
            column = column.child(problem_with_action(
                theme,
                ("sidebar-problem", error),
                ("sidebar-error-dismiss", "Dismiss", ViewAction::DismissError),
                emit,
            ));
        }
    }
    Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .child(rail)
        .child(column.build().with_key("sidebar"))
        .build()
        .with_key(ROOT_KEY)
}

fn problem_with_action(
    theme: &ArtisanTheme,
    (key, problem): (&'static str, &editor_core::Problem),
    (button, label, action): (&'static str, &'static str, ViewAction),
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let emit = Rc::clone(emit);
    editor_ui::kit::ProblemNotice::new(key, *theme, problem)
        .action(
            Button::text(button, *theme, ButtonTone::Neutral, label)
                .on_activate(move |_| emit(action.clone()))
                .build(),
        )
        .build()
}
