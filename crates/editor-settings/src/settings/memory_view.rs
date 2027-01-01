use std::rc::Rc;

use aqua_ui::element::Element;
use artisan_api::MemorySummary;

use super::{
    controller::{Gear, SettingsController},
    memory::{Listing, MemoryKey, Opened, groups},
    search::{Row, Section},
    ui,
    view::{ViewAction, host_switch},
};
use editor_core::{HostData, HostSwitch};
use editor_ui::{
    carved::{
        glyph::Icon,
        menu::{Entry, MenuItem},
    },
    kit::ButtonTone,
    text::{
        Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};

fn editor(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    which: Field,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let (shared, key, mode) = match which {
        Field::Description => (
            &controller.memory_description,
            "settings-memory-description",
            Mode::SingleLine,
        ),
        Field::Body => (
            &controller.memory_body,
            "settings-memory-body",
            Mode::Source,
        ),
    };
    let send = Rc::clone(emit);
    EditorController::from_shared(Rc::clone(shared), move |event| match event {
        EditorEvent::PresentationChanged => send(ViewAction::MemoryPresentationChanged),
        EditorEvent::Changed
        | EditorEvent::SelectionChanged { .. }
        | EditorEvent::Submitted
        | EditorEvent::CommandSubmitted
        | EditorEvent::List(_)
        | EditorEvent::PastedFiles { .. } => {}
    })
    .element_with_notice_keyed(key, mode, theme, "", true, false)
}

#[derive(Clone, Copy)]
enum Field {
    Description,
    Body,
}

fn form(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let saving = controller.memory.saving();
    let cancel = Rc::clone(emit);
    let save = Rc::clone(emit);
    ui::form_block(
        theme,
        vec![
            ui::field(
                theme,
                "Description",
                ui::input(theme, editor(controller, theme, Field::Description, emit)),
            ),
            ui::field(
                theme,
                "Memory",
                ui::text_area(theme, editor(controller, theme, Field::Body, emit)),
            ),
            ui::actions()
                .child(ui::button(
                    theme,
                    "memory-cancel",
                    "Cancel",
                    ButtonTone::Quiet,
                    saving,
                    move || cancel(ViewAction::MemoryCancel),
                ))
                .child(ui::button(
                    theme,
                    "memory-save",
                    if saving { "Saving…" } else { "Save" },
                    ButtonTone::Primary,
                    saving,
                    move || save(ViewAction::MemorySave),
                ))
                .build(),
        ],
    )
}

fn memory_row(
    controller: &SettingsController,
    memory: &MemorySummary,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let key = MemoryKey::of(memory);
    let gear = Gear::Memory(key.clone());
    let send = Rc::clone(emit);
    let forgetting = controller.memory.forgetting.contains(&key);
    let control = (!forgetting).then(|| {
        ui::gear(
            theme,
            gear.key(),
            format!("{} options", memory.name),
            controller.gear.as_ref() == Some(&gear),
            move || send(ViewAction::Gear(Some(gear.clone()))),
        )
    });
    let mut content = vec![ui::row(
        theme,
        memory.name.clone(),
        format!("{}, {}", memory.kind.label(), memory.description),
        control,
    )];
    match &controller.memory.opened {
        Some(Opened::Reading(open)) if *open == key => {
            content.push(ui::note(theme, "Loading…"));
        }
        Some(opened @ (Opened::Editing(_) | Opened::Saving(_))) if opened.key() == key => {
            content.push(form(controller, theme, emit));
        }
        Some(_) | None => {}
    }
    Row::custom(memory.name.clone(), "memory", content)
}

pub(crate) fn sections(
    controller: &SettingsController,
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let error = controller
        .memory
        .error
        .as_ref()
        .map(|problem| ui::problem(theme, "memory-error", problem).build());
    let switch = host_switch(
        theme,
        host,
        HostSwitch::Memories,
        "settings-memories",
        "Use memories",
        artisan_api::switch_decl(artisan_api::MEMORIES_KEY).description,
        emit,
    );
    let memories = match &controller.memory.listing {
        Listing::Loaded(memories) => memories,
        Listing::Stale | Listing::Loading | Listing::ReloadPending => {
            return vec![Section::rows(
                "Memory",
                vec![
                    switch,
                    Row::Accompanying(ui::note(theme, "Loading memories…")),
                ],
            )];
        }
        Listing::Failed(problem) => {
            let retry = Rc::clone(emit);
            return vec![Section::rows(
                "Memory",
                vec![
                    switch,
                    Row::Accompanying(ui::problem(theme, "memory-load", problem).build()),
                    Row::Accompanying(ui::button(
                        theme,
                        "memory-retry",
                        "Try again",
                        ButtonTone::Quiet,
                        false,
                        move || retry(ViewAction::ReloadMemories),
                    )),
                ],
            )];
        }
    };
    let mut general = vec![switch];
    if memories.is_empty() {
        general.push(Row::Accompanying(ui::note(theme, "No memories yet.")));
    }
    let grouped = groups(memories, &host.projects);
    let global: Vec<Row<Element>> = grouped
        .global
        .into_iter()
        .map(|memory| memory_row(controller, memory, theme, emit))
        .collect();
    let mut sections = vec![Section::rows("Memory", general)];
    if !global.is_empty() {
        sections.push(Section::rows("Every project", global));
    }
    sections.extend(grouped.projects.into_iter().map(|(title, memories)| {
        Section::named_rows(
            title,
            memories
                .into_iter()
                .map(|memory| memory_row(controller, memory, theme, emit))
                .collect(),
        )
    }));
    if let Some(last) = sections.last_mut() {
        last.footer = error;
    }
    sections
}

pub(crate) fn gear_entries(key: &MemoryKey) -> Vec<Entry<ViewAction>> {
    vec![
        Entry::Item(MenuItem::new(
            ViewAction::MemoryOpen(key.clone()),
            "Edit memory",
            Icon::Pencil,
        )),
        Entry::Separator,
        Entry::Item(
            MenuItem::new(
                ViewAction::MemoryForget(key.clone()),
                "Delete memory",
                Icon::Trash,
            )
            .danger(),
        ),
    ]
}
