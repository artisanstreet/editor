use artisan_api::{Item, ItemId, ItemKind, LiveTarget, Phase, Status, ThreadId};
use editor_aqua::core::{CoreEvent, HostChange, HostEvent, HostId, SummaryChange, ThreadChange};
use editor_aqua::core::{Screen, SettingsPage, SettingsSection};
use editor_aqua::shell::host::{Shown, ThreadsShown, event_cause};
use editor_aqua::shell::refresh::{Refresh, Section};
use std::sync::Arc;

fn host(name: &str) -> HostId {
    HostId(name.to_owned())
}

fn thread(name: &str) -> ThreadId {
    ThreadId(name.to_owned())
}

fn live(host_name: &str, thread_name: &str) -> CoreEvent {
    CoreEvent::Host {
        host: host(host_name),
        event: HostEvent::Live {
            thread_id: thread(thread_name),
            target: LiveTarget::Text {
                item_id: ItemId::new(),
            },
        },
    }
}

fn host_event(host_name: &str, event: HostEvent) -> CoreEvent {
    CoreEvent::Host {
        host: host(host_name),
        event,
    }
}

fn changed(thread_name: &str, change: ThreadChange) -> CoreEvent {
    host_event(
        "a",
        HostEvent::ThreadChanged {
            thread_id: thread(thread_name),
            change,
        },
    )
}

fn summary(thread_name: &str) -> CoreEvent {
    host_event(
        "a",
        HostEvent::ThreadSummaryChanged {
            thread_id: thread(thread_name),
            change: SummaryChange::Work,
        },
    )
}

fn stored(host_name: &str, thread_name: &str, status: Status) -> CoreEvent {
    host_event(
        host_name,
        HostEvent::Item(Arc::new(Item {
            id: ItemId::from("reply"),
            thread_id: thread(thread_name),
            run_id: None,
            position: Default::default(),
            seq: Default::default(),
            parent_id: None,
            status,
            created_at: Default::default(),
            updated_at: Default::default(),
            kind: ItemKind::AssistantMessage {
                text: "An answer".to_owned().into(),
                phase: Phase::Final,
            },
        })),
    )
}

fn refresh_with(
    event: &CoreEvent,
    threads: ThreadsShown,
    scene: impl FnOnce(&mut Shown<'_>),
) -> Refresh {
    let open = (host("a"), thread("open"));
    let mut shown = Shown {
        open: Some(&open),
        threads,
        assistant: false,
        mentions: false,
    };
    scene(&mut shown);
    event_cause(event, &shown).map_or(Refresh::NOTHING, |cause| Refresh::of(cause.sections()))
}

fn refresh(event: &CoreEvent, threads: ThreadsShown) -> Refresh {
    refresh_with(event, threads, |_| {})
}

#[test]
fn items_and_live_text_of_the_open_thread_refresh_only_the_transcript() {
    for event in [
        live("a", "open"),
        stored("a", "open", Status::Running),
        stored("a", "open", Status::Done),
    ] {
        assert_eq!(
            refresh(&event, ThreadsShown::Transcript),
            Refresh::of(&[Section::Transcript]),
            "{event:?}"
        );
    }
}

#[test]
fn items_and_live_text_of_threads_not_shown_change_nothing() {
    for event in [
        live("a", "other"),
        live("b", "open"),
        stored("a", "other", Status::Done),
        stored("b", "open", Status::Running),
        summary("other"),
        changed("other", ThreadChange::Usage),
        changed("other", ThreadChange::Tools),
    ] {
        assert_eq!(
            refresh(&event, ThreadsShown::Transcript),
            Refresh::NOTHING,
            "{event:?}"
        );
    }
    assert_eq!(
        refresh_with(&live("a", "open"), ThreadsShown::Transcript, |shown| {
            shown.open = None;
        }),
        Refresh::NOTHING
    );
}

#[test]
fn another_thread_changing_refreshes_its_row_and_only_named_threads_reach_the_transcript() {
    let renamed = changed("other", ThreadChange::Title);
    let sidebar = Refresh::of(&[Section::Sidebar]);
    for shown in [ThreadsShown::Transcript, ThreadsShown::Listed] {
        assert_eq!(refresh(&renamed, shown), sidebar);
    }
    assert_eq!(
        refresh_with(&renamed, ThreadsShown::Transcript, |shown| shown.mentions =
            true),
        Refresh::of(&[Section::Sidebar, Section::Transcript]),
        "a transcript that names other threads shows their new title"
    );
    assert_eq!(
        refresh_with(
            &changed("other", ThreadChange::Run),
            ThreadsShown::Transcript,
            |shown| shown.mentions = true
        ),
        sidebar,
        "a title is all the transcript shows of another thread"
    );
}

#[test]
fn only_screen_settings_and_connection_changes_rebuild_the_window() {
    for event in [
        host_event("a", HostEvent::Reset),
        host_event("a", HostEvent::Changed(HostChange::Connection)),
        CoreEvent::HostsChanged,
        CoreEvent::SettingsChanged,
        CoreEvent::ScreenChanged,
    ] {
        assert!(
            refresh(&event, ThreadsShown::Transcript).covers(Section::Workspace),
            "{event:?}"
        );
    }
    let thread: &[Section] = &[Section::Page, Section::Header, Section::Sidebar];
    for (event, sections) in [
        (
            host_event("a", HostEvent::ImagesChanged),
            &[
                Section::Transcript,
                Section::Composer,
                Section::Navigator,
                Section::Preview,
            ][..],
        ),
        (changed("open", ThreadChange::Run), thread),
        (changed("open", ThreadChange::Archived), thread),
    ] {
        assert_eq!(
            refresh(&event, ThreadsShown::Transcript),
            Refresh::of(sections),
            "{event:?}"
        );
    }
}

#[test]
fn a_computer_change_refreshes_every_place_that_draws_it() {
    use Section::{
        Composer, Cover, Dialogs, Header, Page, Palette, Settings, Sidebar, SidebarFrame, Workspace,
    };
    let table: [(HostChange, &[Section]); 17] = [
        (HostChange::Connection, &[Workspace]),
        (HostChange::Metadata, &[Workspace]),
        (HostChange::Wsl, &[Workspace]),
        (
            HostChange::Settings,
            &[SidebarFrame, Page, Header, Settings, Dialogs],
        ),
        (
            HostChange::Projects,
            &[SidebarFrame, Page, Header, Settings, Dialogs],
        ),
        (
            HostChange::ForgeUpdate,
            &[SidebarFrame, Page, Header, Settings, Cover],
        ),
        (HostChange::Activity, &[SidebarFrame, Page, Dialogs]),
        (
            HostChange::Repository,
            &[Palette, Sidebar, Page, Header, Settings],
        ),
        (
            HostChange::Icons,
            &[Palette, Sidebar, Page, Header, Settings],
        ),
        (HostChange::Threads, &[Sidebar, Settings]),
        (HostChange::Engines, &[SidebarFrame, Page, Settings]),
        (HostChange::EngineUsage, &[SidebarFrame, Page, Settings]),
        (HostChange::Skills, &[Page, Settings]),
        (HostChange::Prompt, &[Page, Settings]),
        (HostChange::Browsers, &[Page, Settings]),
        (HostChange::Preferences, &[Composer, Settings]),
        (HostChange::Rollback, &[SidebarFrame, Settings]),
    ];
    for (change, sections) in table {
        assert_eq!(
            refresh(
                &host_event("a", HostEvent::Changed(change)),
                ThreadsShown::Transcript
            ),
            Refresh::of(sections),
            "{change:?}"
        );
    }
}

#[test]
fn thread_activity_under_the_settings_sheet_leaves_settings_alone() {
    let shown = ThreadsShown::on(&Screen::Settings(SettingsPage::GlobalPrompt));
    for event in [
        live("a", "open"),
        stored("a", "open", Status::Running),
        changed("other", ThreadChange::Title),
        changed("open", ThreadChange::Run),
        summary("open"),
    ] {
        assert_eq!(refresh(&event, shown), Refresh::NOTHING, "{event:?}");
    }
    assert!(
        refresh(
            &host_event("a", HostEvent::Changed(HostChange::Engines)),
            shown
        )
        .covers(Section::Settings)
    );
}

#[test]
fn thread_changes_refresh_the_settings_pages_that_list_threads() {
    for page in [
        SettingsPage::Threads,
        SettingsPage::Section(SettingsSection::Archive),
    ] {
        assert_eq!(
            refresh(
                &changed("archived", ThreadChange::Archived),
                ThreadsShown::on(&Screen::Settings(page))
            ),
            Refresh::of(&[Section::Settings])
        );
    }
}
