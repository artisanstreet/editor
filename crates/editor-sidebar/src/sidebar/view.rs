use std::rc::Rc;

use aqua_core::{Point, Size};
use aqua_ui::{
    element::{Container, Element},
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
    ToggleHistory,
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
        host: HostId,
        instance: HostInstance,
        pane: ThreadPane,
        viewport: aqua_ui::collection_runtime::CollectionViewport,
        visible_projects: Vec<(HostId, ProjectId)>,
    },
    ThreadWheel {
        host: HostId,
        instance: HostInstance,
    },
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

type PageMark = (Option<editor_core::Problem>, bool, bool);

type EntryRenderer = Rc<dyn Fn(usize, &super::geometry::Entry, f32) -> Element>;

#[derive(PartialEq, Eq)]
enum SearchMark {
    Idle,
    Searching,
    Failed(editor_core::Problem),
}

fn visible_load_state(sidebar: &Sidebar, core: &Core) -> (Option<PageMark>, SearchMark) {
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

pub(super) fn visible_state(sidebar: &Sidebar, core: &Core) -> impl PartialEq + use<> {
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
        sidebar.history_open,
        (
            sidebar.host.clone(),
            sidebar.open.clone(),
            sidebar.lists.clone(),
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
        ViewAction::ThreadViewport {
            host,
            instance,
            pane,
            viewport,
            visible_projects,
        } => {
            let before = visible_load_state(sidebar, core);
            sidebar.report_thread_viewport(
                core,
                host,
                *instance,
                *pane,
                *viewport,
                visible_projects,
            );
            before != visible_load_state(sidebar, core)
        }
        ViewAction::ThreadWheel { host, instance } => {
            let before = visible_load_state(sidebar, core);
            if sidebar
                .host_data(core)
                .map(|current| (&current.id, current.instance()))
                == Some((host, *instance))
            {
                sidebar.page_at_viewport(core, true);
            }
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
        | ViewAction::ToggleHistory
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
        ViewAction::ToggleHistory => sidebar.toggle_history(core),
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
        | ViewAction::ThreadWheel { .. }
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
    let row = sidebar
        .lists
        .inbox
        .iter()
        .chain(
            sidebar
                .lists
                .history
                .iter()
                .flat_map(|group| group.rows.iter()),
        )
        .find(|row| row.host == host.id && row.id == menu.target.thread)?;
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

#[expect(
    clippy::too_many_arguments,
    reason = "a pane's entries are sized from the theme's text scale alongside the sidebar, core, viewport, pane, renderer and emitter"
)]
fn thread_entries(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    viewport: ThreadViewport,
    entries: &[super::geometry::Entry],
    pane: ThreadPane,
    render: EntryRenderer,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    use super::geometry::{Entry, READ_AHEAD, entry_keys, history_spacer, listed};
    use aqua_ui::{
        collection::List,
        input::{EventPhase, InputKind, InputResponse},
    };

    let host = sidebar.host_data(core)?;
    let host_id = host.id.clone();
    let instance = host.instance();
    let spacer = history_spacer(
        theme,
        entries,
        viewport.height - viewport.top,
        sidebar.history_fraction,
    );
    let keys = entry_keys(entries);
    let items: Vec<_> = listed(entries)
        .into_iter()
        .enumerate()
        .map(|(position, listed)| {
            let inset = if position == 0 { viewport.top } else { 0.0 };
            (
                keys[listed.entry].clone(),
                listed.entry,
                entries[listed.entry].clone(),
                listed.lead(spacer) + inset,
            )
        })
        .collect();
    let heights: Vec<_> = items
        .iter()
        .map(|(_, _, entry, lead)| lead + entry.height(theme))
        .collect();
    let viewport_entries: Rc<Vec<Entry>> =
        Rc::new(items.iter().map(|(_, _, entry, _)| entry.clone()).collect());
    let viewport_emit = Rc::clone(&emit);
    let viewport_host = host_id.clone();
    let wheel_emit = emit;
    let fraction = sidebar.history_fraction;
    Some(
        List::new()
            .items(items)
            .key(|(key, _, _, _)| key.clone())
            .row(move |(_, index, entry, lead)| {
                let row = render(*index, entry, fraction);
                thread_list_item(*lead, row)
            })
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .estimated_row_height(Length::Px(
                super::geometry::ThreadLayout::Standalone.height(theme),
            ))
            .initial_height(move |index| heights.get(index).copied().unwrap_or(0.0))
            .virtualize()
            .overscan_pixels(READ_AHEAD)
            .on_viewport(move |viewport| {
                let start = viewport.visible.start.min(viewport_entries.len());
                let end = viewport.visible.end.min(viewport_entries.len()).max(start);
                let visible_projects = viewport_entries[start..end]
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Thread(row, _) => Some((row.host.clone(), row.project.clone())),
                        Entry::Hit(_)
                        | Entry::Project { .. }
                        | Entry::History
                        | Entry::Heading(_)
                        | Entry::Gap(_)
                        | Entry::Spacer => None,
                    })
                    .collect();
                viewport_emit(ViewAction::ThreadViewport {
                    host: viewport_host.clone(),
                    instance,
                    pane,
                    viewport,
                    visible_projects,
                });
            })
            .build()
            .with_key(pane.scroller())
            .on_input(InputKind::Scroll, EventPhase::Bubble, move |_| {
                wheel_emit(ViewAction::ThreadWheel {
                    host: host_id.clone(),
                    instance,
                });
                InputResponse::default()
            }),
    )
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

pub type ThreadVisualFactory = Rc<
    dyn Fn(
        &super::list::RowData,
        Option<std::sync::Arc<aqua::images::ImageHandle>>,
        editor_ui::project_mark::Forge,
    ) -> super::row::RowVisuals,
>;

#[derive(Clone)]
struct ThreadMetadata {
    instance: HostInstance,
    offline: bool,
    icon: Option<std::sync::Arc<aqua::images::ImageHandle>>,
    forge: editor_ui::project_mark::Forge,
    drag: Option<editor_core::DraggedThread>,
}

#[derive(Clone, Copy, Debug)]
pub struct ThreadViewport {
    pub height: f32,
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

fn thread_list_view(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    viewport_height: f32,
    visuals: ThreadVisualFactory,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    thread_entries_view(
        sidebar,
        core,
        theme,
        ThreadViewport {
            height: viewport_height,
            left: 0.0,
            top: 0.0,
        },
        super::geometry::entries(&sidebar.lists, sidebar.history_visible()),
        ThreadPane::Inbox,
        visuals,
        emit,
    )
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "each thread pane is rendered with its own entries, viewport height, pane and visual factory alongside the sidebar, core, theme and emitter; the pane renderer closure handles thread, project, history and spacer entries in one place"
)]
pub fn thread_entries_view(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    viewport: ThreadViewport,
    entries: Vec<super::geometry::Entry>,
    pane: ThreadPane,
    visuals: ThreadVisualFactory,
    emit: Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    use super::geometry::Entry;
    use aqua_core::Transform2D;
    use std::collections::HashMap;

    let host = sidebar.host_data(core)?;
    let host_id = host.id.clone();
    let instance = host.instance();
    let history_index = entries
        .iter()
        .position(|entry| matches!(entry, Entry::History));
    let metadata: HashMap<_, _> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let Entry::Thread(row, _) = entry else {
                return None;
            };
            let host = core.host(&row.host)?;
            let thread = host.threads.get(&row.id)?;
            let offline = super::machines::offline(host);
            Some((
                index,
                ThreadMetadata {
                    instance: host.instance(),
                    offline,
                    icon: editor_ui::project_mark::icon(host, &row.project, theme.colors.mode),
                    forge: editor_ui::project_mark::Forge::of(
                        host.repository(&row.project),
                        theme.colors.mode,
                    ),
                    drag: if offline {
                        None
                    } else {
                        super::row::drag(host.id.clone(), thread)
                    },
                },
            ))
        })
        .collect();
    let project_marks: HashMap<_, _> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let Entry::Project { host, id, .. } = entry else {
                return None;
            };
            Some((
                index,
                editor_ui::project_mark::Mark::of(core.host(host)?, id, theme.colors.mode),
            ))
        })
        .collect();
    let row_entries = entries;
    let press = Rc::clone(&sidebar.thread_press);
    let row_emit = Rc::clone(&emit);
    let row_host = host_id;
    let row_theme = *theme;
    let renderer = Rc::new(move |index: usize, entry: &Entry, fraction: f32| {
        let theme = &row_theme;
        let content = match entry {
            Entry::Thread(data, layout) => {
                let Some(meta) = metadata.get(&index).cloned() else {
                    return Container::new().build().aria_hidden();
                };
                let grey;
                let theme = if meta.offline {
                    grey = super::machines::greyed(theme);
                    &grey
                } else {
                    theme
                };
                let row_visuals = visuals(data, meta.icon, meta.forge);
                super::row::build(
                    data,
                    data.host.clone(),
                    meta.instance,
                    meta.drag.map(|payload| (payload, Rc::clone(&press))),
                    row_visuals,
                    *layout,
                    theme,
                    &row_emit,
                )
            }
            Entry::Hit(data) => {
                let emit = Rc::clone(&row_emit);
                let host = row_host.clone();
                let hit = data.clone();
                super::row::hit(theme, data, move || {
                    emit(ViewAction::OpenHit {
                        host: host.clone(),
                        instance,
                        hit: hit.clone(),
                    });
                })
            }
            Entry::Project { group, label, .. } => project_header(
                theme,
                group,
                label.clone(),
                project_marks
                    .get(&index)
                    .map(|mark| mark.view(theme.colors.text_muted)),
                &row_emit,
            ),
            Entry::Gap(_) | Entry::Spacer => Container::new().build().aria_hidden(),
            Entry::Heading(label) => RowItem::new(
                format!("sidebar-heading-{label}"),
                *theme,
                super::geometry::HEADING,
                super::geometry::LIST,
                *label,
            )
            .build(),
            Entry::History => history_toggle(theme, fraction, &row_emit),
        };
        let content = Container::column()
            .width(Length::Pct(100.0))
            .style(viewport.content_style())
            .children(match entry {
                Entry::Thread(row, layout) if row.selected => {
                    Some(editor_ui::carved::lamp::Lamp::Left.layer(
                        theme,
                        0.0,
                        layout.height(theme) / 2.0,
                        &row.id,
                    ))
                }
                Entry::Thread(..)
                | Entry::Hit(_)
                | Entry::Project { .. }
                | Entry::History
                | Entry::Heading(_)
                | Entry::Gap(_)
                | Entry::Spacer => None,
            })
            .child(content)
            .build();
        if history_index.is_some_and(|history| index > history) {
            Container::new()
                .height(entry.height(theme))
                .clip(true)
                .child(
                    Container::new()
                        .height(entry.height(theme))
                        .opacity(fraction)
                        .style(Style::new().transform(Transform2D::translate(
                            0.0,
                            Space::S8.px() * (1.0 - fraction),
                        )))
                        .child(content)
                        .build(),
                )
                .build()
        } else {
            content
        }
    });
    thread_entries(
        sidebar,
        core,
        theme,
        viewport,
        &row_entries,
        pane,
        renderer,
        emit,
    )
}

fn history_toggle(theme: &ArtisanTheme, fraction: f32, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let toggle = Rc::clone(emit);
    let caret = editor_ui::icon::disclosure_chevron(
        fraction,
        IconSize::Sm.px(),
        theme.colors.text_muted.to_reference_paint(),
    );
    Container::column()
        .width(Length::Pct(100.0))
        .child(Divider::Rule.build(theme, 0.0))
        .child(
            RowItem::new(
                "sidebar-history",
                *theme,
                super::geometry::TOGGLE,
                super::geometry::LIST,
                "History",
            )
            .leading(IconSize::Md.glyph(
                AssetId::TABLER_ARCHIVE,
                theme.colors.text_muted.to_reference_paint(),
            ))
            .trailing(caret)
            .on_activate(move || toggle(ViewAction::ToggleHistory))
            .build(),
        )
        .build()
}

#[expect(
    clippy::too_many_arguments,
    reason = "the sidebar frame takes the viewport, visibility and clock from the workspace each frame"
)]
pub fn build(
    sidebar: &Sidebar,
    core: &Core,
    theme: &ArtisanTheme,
    viewport: Size,
    visible: bool,
    now: web_time::Instant,
    visuals: ThreadVisualFactory,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    if let Screen::Settings(page) = sidebar.screen(core) {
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
        let list_height =
            (viewport.h - editor_ui::chrome::TITLEBAR_HEIGHT - COLUMN_GAP.px()).max(0.0);
        let list = thread_list_view(sidebar, core, theme, list_height, visuals, Rc::clone(emit))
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
