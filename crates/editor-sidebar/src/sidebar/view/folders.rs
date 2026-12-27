use super::super::picker::{Destination, Directory, FolderPicker};
use super::ViewAction;
use aqua_core::Size;
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems, JustifyContent,
    collection::List,
    element::{Container, Element, Scroll},
    style::{Axis, Length, Style},
};
use editor_assets::AssetId;
use editor_ui::{
    dialog::Dialog,
    kit::{
        Button, ButtonSize, ButtonTone, Density, Divider, Finish, IconButton, IconButtonSize,
        IconSize, ProblemNotice, Row, RowItem, Space, Spaced, Surface, TextRole,
    },
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::rc::Rc;

struct Browser<'a> {
    picker: &'a FolderPicker,
    theme: &'a ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
    viewport: Size,
}

impl Browser<'_> {
    fn busy(&self) -> bool {
        self.picker.loading() || self.picker.creating()
    }

    fn compact(&self) -> bool {
        self.viewport.h < 332.0 || (self.picker.problem().is_some() && self.viewport.h < 406.0)
    }

    fn navigate(&self, destination: Destination) -> impl Fn() + 'static + use<> {
        let emit = Rc::clone(&self.emit);
        let picker = self.picker.identity.clone();
        move || {
            emit(ViewAction::BrowseFolder {
                picker: picker.clone(),
                destination,
            });
        }
    }

    fn toolbar(&self, directory: &Directory) -> Element {
        let theme = self.theme;
        let up = self.navigate(Destination::Parent);
        let home = self.navigate(Destination::Home);
        let root = self.navigate(Destination::Ancestor(0));
        let muted = theme.colors.text_muted.to_reference_paint();
        let crumbs = directory.crumbs();
        let mut bar = Container::new()
            .width(Length::Pct(100.0))
            .spaced(Space::S4)
            .style(Style::new().align(AlignItems::CENTER))
            .child(
                IconButton::new(
                    "sidebar-folder-up",
                    *theme,
                    AssetId::TABLER_ARROW_UP,
                    "Parent folder",
                    IconButtonSize::Md,
                    Finish::Plain,
                )
                .disabled(self.busy() || !directory.can_go_up())
                .on_activate(move |_| up())
                .build(),
            );
        let machine = RowItem::new(
            "sidebar-folder-computer",
            *theme,
            Row::ListItem(Density::Dense),
            Surface::Dialog,
            self.picker.machine.clone(),
        )
        .leading(IconSize::Md.glyph(AssetId::TABLER_DEVICE_LAPTOP, muted));
        let machine =
            if matches!(directory, Directory::Forge { .. }) && !crumbs.is_empty() && !self.busy() {
                machine.on_activate(root)
            } else {
                machine
            };
        bar = bar.child(
            machine.build().style(
                Style::new()
                    .width(Length::Auto)
                    .min_width(Length::Px(32.0))
                    .max_width(Length::Pct(38.0)),
            ),
        );
        if crumbs.len() > 1 && self.viewport.w >= 500.0 {
            let depth = crumbs.len() - 1;
            let parent = self.navigate(Destination::Ancestor(depth));
            bar = bar
                .child(IconSize::Sm.glyph(AssetId::TABLER_CHEVRON_RIGHT, muted))
                .child(
                    RowItem::new(
                        "sidebar-folder-ancestor",
                        *theme,
                        Row::ListItem(Density::Dense),
                        Surface::Dialog,
                        crumbs[depth - 1].to_owned(),
                    )
                    .disabled(self.busy())
                    .on_activate(parent)
                    .build()
                    .style(
                        Style::new()
                            .width(Length::Auto)
                            .min_width(Length::Px(0.0))
                            .max_width(Length::Pct(24.0)),
                    ),
                );
        }
        if let Some(current) = crumbs.last() {
            bar = bar
                .child(IconSize::Sm.glyph(AssetId::TABLER_CHEVRON_RIGHT, muted))
                .child(
                    TextRole::Label
                        .text(theme, (*current).to_owned())
                        .overflow(OverflowMode::EndEllipsis)
                        .style(
                            Style::new()
                                .min_width(Length::Px(0.0))
                                .text_wrap(false)
                                .flex_grow(1.0),
                        )
                        .build(),
                );
        } else {
            bar = bar.child(Container::new().style(Style::new().flex_grow(1.0)).build());
        }
        bar = bar.child(
            Button::text("sidebar-folder-home", *theme, ButtonTone::Quiet, "Home")
                .size(ButtonSize::Sm)
                .disabled(self.busy())
                .on_activate(move |_| home())
                .build(),
        );
        if self.compact() {
            bar = bar.child(self.close());
        }
        bar.build()
    }

    fn close(&self) -> Element {
        let identity = self.picker.identity.clone();
        let emit = Rc::clone(&self.emit);
        IconButton::new(
            "dialog-close",
            *self.theme,
            AssetId::TABLER_X,
            "Close",
            IconButtonSize::Md,
            Finish::Plain,
        )
        .disabled(self.picker.creating())
        .on_activate(move |_| emit(ViewAction::DismissProjectPicker(identity.clone())))
        .build()
    }

    fn filter(&self, editor: &EditorController) -> Element {
        let theme = self.theme;
        let input = editor.element_with_notice_keyed(
            "sidebar-folder-search",
            Mode::SingleLine,
            theme,
            "Filter folders",
            true,
            false,
        );
        let mut row = Container::new()
            .width(Length::Pct(100.0))
            .height(36.0)
            .spaced(Space::S8)
            .padded(Space::S4)
            .style(Style::new().align(AlignItems::CENTER))
            .child(IconSize::Md.glyph(
                AssetId::TABLER_SEARCH,
                theme.colors.text_muted.to_reference_paint(),
            ))
            .child(input.style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0))));
        if !self.picker.filter.borrow().text().is_empty() {
            let identity = self.picker.identity.clone();
            let emit = Rc::clone(&self.emit);
            row = row.child(
                IconButton::new(
                    "sidebar-folder-clear",
                    *theme,
                    AssetId::TABLER_X,
                    "Clear filter",
                    IconButtonSize::Sm,
                    Finish::Plain,
                )
                .on_activate(move |_| {
                    emit(ViewAction::ClearFolderFilter(identity.clone()));
                })
                .build(),
            );
        }
        row.build()
    }

    fn folders(&self, directory: &Directory, editor: &EditorController) -> (Element, usize) {
        let theme = *self.theme;
        let filter = self.picker.filter.borrow().text().trim().to_lowercase();
        let rows = directory
            .rows()
            .into_iter()
            .enumerate()
            .filter(|(_, name)| filter.is_empty() || name.to_lowercase().contains(&filter))
            .map(|(index, name)| (index, name.to_owned()))
            .collect::<Vec<_>>();
        let count = rows.len();
        let controls = if self.compact() { 196.0 } else { 260.0 };
        let notice = if self.picker.problem().is_some() {
            74.0
        } else {
            0.0
        };
        let height = (self.viewport.h - controls - notice).clamp(
            36.0,
            if self.viewport.w < 500.0 {
                548.0
            } else {
                364.0
            },
        );
        let body = self.results(rows, filter.is_empty(), height);
        let card = Surface::Inset.build(
            &theme,
            vec![
                self.filter(editor),
                Divider::Rule.build(&theme, Surface::Inset.padding_px()),
                body,
            ],
        );
        (card, count)
    }

    fn results(&self, rows: Vec<(usize, String)>, unfiltered: bool, height: f32) -> Element {
        let theme = *self.theme;
        let row = Row::ListItem(Density::Regular);
        let line = if self.viewport.w < 500.0 {
            row.height(&theme).max(46.0)
        } else {
            row.height(&theme)
        };
        if rows.is_empty() {
            let message = if self.picker.loading() {
                "Loading folders…"
            } else if unfiltered {
                "No folders inside"
            } else {
                "No matching folders"
            };
            Container::column()
                .width(Length::Pct(100.0))
                .height(height)
                .spaced(Space::S8)
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER),
                )
                .children((height >= 64.0).then(|| {
                    IconSize::Lg.glyph(
                        AssetId::TABLER_FOLDER_OPEN,
                        theme.colors.text_faint.to_reference_paint(),
                    )
                }))
                .child(
                    TextRole::Label
                        .text(&theme, message)
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .build(),
                )
                .build()
        } else {
            let busy = self.busy();
            let emit = Rc::clone(&self.emit);
            let identity = self.picker.identity.clone();
            List::new()
                .items(rows)
                .key(|(index, _)| format!("folder-{index}"))
                .row(move |(index, name)| {
                    let index = *index;
                    let picker = identity.clone();
                    let action = Rc::clone(&emit);
                    RowItem::new(
                        format!("folder-row-{index}"),
                        theme,
                        row,
                        Surface::Inset,
                        name.clone(),
                    )
                    .leading(IconSize::Md.glyph(
                        AssetId::TABLER_FOLDER,
                        theme.colors.link.to_reference_paint(),
                    ))
                    .trailing(IconSize::Sm.glyph(
                        AssetId::TABLER_CHEVRON_RIGHT,
                        theme.colors.text_faint.to_reference_paint(),
                    ))
                    .disabled(busy)
                    .on_activate(move || {
                        action(ViewAction::BrowseFolder {
                            picker: picker.clone(),
                            destination: Destination::Child(index),
                        });
                    })
                    .build()
                    .style(Style::new().height(Length::Px(line)))
                })
                .style(
                    Style::new()
                        .width(Length::Pct(100.0))
                        .height(Length::Px(height)),
                )
                .estimated_row_height(Length::Px(line))
                .virtualize()
                .build()
                .with_key(super::FOLDER_SCROLL)
        }
    }

    fn footer(&self, count: usize) -> Element {
        let theme = self.theme;
        let identity = self.picker.identity.clone();
        let emit = Rc::clone(&self.emit);
        let label = if self.picker.loading() {
            "Loading…".to_owned()
        } else if self.picker.directory().is_some_and(Directory::selected) {
            self.picker.machine.clone()
        } else if count == 1 {
            "1 folder".to_owned()
        } else {
            format!("{count} folders")
        };
        let mut controls = Container::new()
            .width(Length::Pct(100.0))
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::CENTER))
            .child(
                TextRole::Caption
                    .text(theme, label)
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .overflow(OverflowMode::EndEllipsis)
                    .style(Style::new().min_width(Length::Px(0.0)).flex_grow(1.0))
                    .build(),
            );
        if self.picker.problem().is_some() {
            let restart = self.navigate(Destination::Restart);
            controls = controls.child(
                Button::text(
                    "sidebar-folder-restart",
                    *theme,
                    ButtonTone::Neutral,
                    "Reopen",
                )
                .on_activate(move |_| restart())
                .build(),
            );
        }
        let label = if self.picker.creating() {
            "Adding…"
        } else {
            "Add this folder"
        };
        let enabled = !self.busy() && self.picker.directory().is_some_and(Directory::selectable);
        let add = Button::text("sidebar-folder-add", *theme, ButtonTone::Primary, label)
            .disabled(!enabled)
            .on_activate(move |_| emit(ViewAction::CreateProject(identity.clone())))
            .build();
        controls.child(add).build()
    }
}

pub(crate) fn project_picker_dialog(
    picker: &FolderPicker,
    theme: &ArtisanTheme,
    viewport: Size,
    emit: Rc<dyn Fn(ViewAction)>,
) -> (Dialog, EditorController) {
    let identity = picker.identity.clone();
    let change = Rc::clone(&emit);
    let filter = EditorController::from_shared(Rc::clone(&picker.filter), move |event| {
        if event == EditorEvent::Changed {
            change(ViewAction::FilterFolders(identity.clone()));
        }
    });
    let browser = Browser {
        picker,
        theme,
        emit: Rc::clone(&emit),
        viewport,
    };
    let mut content = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S8);
    let mut count = 0;
    let directory = picker.directory().filter(|directory| !directory.selected());
    if let Some(directory) = directory {
        content = content.child(browser.toolbar(directory));
        if picker.problem().is_none() || viewport.h >= 308.0 {
            let (folders, total) = browser.folders(directory, &filter);
            count = total;
            content = content.child(folders);
        }
    }
    if let Some(problem) = picker.problem() {
        content =
            content.child(ProblemNotice::new("sidebar-folder-problem", *theme, problem).build());
    }
    let panel = content.child(browser.footer(count)).build();
    let identity = picker.identity.clone();
    let dialog = |panel| {
        Dialog::new("sidebar-add-project", *theme, "Add a project", panel)
            .dismissible(!picker.creating())
            .on_dismiss(move |_| emit(ViewAction::DismissProjectPicker(identity.clone())))
    };
    let dialog = if browser.compact() && directory.is_some() {
        let body = Scroll::new()
            .style(Style::new().axis(Axis::Column).min_height(Length::Px(0.0)))
            .child(panel)
            .build();
        dialog(Surface::Dialog.build(theme, vec![body])).bare()
    } else {
        dialog(panel)
    };
    (dialog, filter)
}
