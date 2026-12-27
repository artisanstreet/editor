use editor_aqua::core::{HostChange, SummaryChange, ThreadChange};
use editor_aqua::shell::refresh::{Cause, Invalidation, Outcome, Refresh, Section};

const THREAD_CHANGES: [ThreadChange; 18] = [
    ThreadChange::Presence,
    ThreadChange::Title,
    ThreadChange::Project,
    ThreadChange::Archived,
    ThreadChange::Config,
    ThreadChange::Activity,
    ThreadChange::Reading,
    ThreadChange::Parked,
    ThreadChange::BackgroundWork,
    ThreadChange::Queued,
    ThreadChange::Lineage,
    ThreadChange::Run,
    ThreadChange::Usage,
    ThreadChange::Waiting,
    ThreadChange::Tools,
    ThreadChange::Suggestion,
    ThreadChange::Sending,
    ThreadChange::Editing,
];

fn refresh(causes: &[Cause]) -> Refresh {
    let mut invalidation = Invalidation::default();
    for cause in causes {
        invalidation.note(*cause, true);
    }
    invalidation.refresh()
}

#[test]
fn each_cause_refreshes_the_sections_that_show_it() {
    use Section::{
        Composer, Cover, Dialogs, Header, Page, Palette, Preview, Settings, SidePanel, Sidebar,
        SidebarFrame, Title, Transcript, Workspace,
    };
    let table: &[(&[Cause], &[Section])] = &[
        (&[Cause::ThreadItems], &[Transcript]),
        (&[Cause::LiveText], &[Transcript]),
        (&[Cause::WorkClock], &[Transcript]),
        (
            &[Cause::AfterLayout, Cause::LayoutMotion, Cause::Reveals],
            &[Transcript],
        ),
        (&[Cause::Viewport, Cause::Rows], &[Transcript]),
        (&[Cause::StoredRows, Cause::RowSources], &[Transcript]),
        (
            &[Cause::StoredRows, Cause::SidebarTick],
            &[Transcript, Sidebar],
        ),
        (
            &[Cause::OpenThread(ThreadChange::Title)],
            &[Header, Sidebar],
        ),
        (&[Cause::OpenThread(ThreadChange::Usage)], &[SidePanel]),
        (&[Cause::OpenThread(ThreadChange::Suggestion)], &[Composer]),
        (
            &[Cause::OpenThread(ThreadChange::Waiting)],
            &[Transcript, Composer, SidePanel, Header, Sidebar],
        ),
        (
            &[Cause::OpenThread(ThreadChange::Run)],
            &[Page, Header, Sidebar],
        ),
        (&[Cause::ListedThread(ThreadChange::Run)], &[Sidebar]),
        (&[Cause::ListedThread(ThreadChange::Usage)], &[]),
        (
            &[Cause::MentionedThread(ThreadChange::Title)],
            &[Sidebar, Transcript],
        ),
        (&[Cause::ManagedThread(ThreadChange::Title)], &[Settings]),
        (&[Cause::ThreadSummary(SummaryChange::Work)], &[SidePanel]),
        (&[Cause::ComposerState], &[Composer]),
        (&[Cause::PaletteInput], &[Palette]),
        (&[Cause::ImagePreview], &[Preview]),
        (&[Cause::SettingsActions], &[Settings]),
        (&[Cause::ActionFailures], &[Dialogs]),
        (&[Cause::Titlebar], &[Header]),
        (&[Cause::TitleReveal], &[Sidebar, Title]),
        (&[Cause::TitleRevealed], &[Sidebar, Header]),
        (&[Cause::SidebarTick, Cause::SidebarMotion], &[SidebarFrame]),
        (
            &[Cause::SidebarResize, Cause::WorkClock],
            &[SidebarFrame, Transcript],
        ),
        (&[Cause::ConnectionAnimation], &[Cover]),
        (&[Cause::Host(HostChange::Connection)], &[Workspace]),
        (&[Cause::Screen, Cause::WorkClock], &[Workspace]),
        (&[Cause::Account], &[Workspace]),
        (&[Cause::EditorSettings], &[Workspace]),
    ];
    for (causes, sections) in table {
        assert_eq!(refresh(causes), Refresh::of(sections), "{causes:?}");
    }
}

#[test]
fn a_change_in_another_thread_never_leaves_the_sidebar() {
    for change in THREAD_CHANGES {
        let refresh = refresh(&[Cause::ListedThread(change)]);
        assert!(
            refresh.is_empty() || refresh == Refresh::of(&[Section::Sidebar]),
            "{change:?} refreshed {refresh:?}"
        );
    }
}

#[test]
fn no_change_in_the_open_thread_rebuilds_the_window() {
    for change in THREAD_CHANGES {
        let refresh = refresh(&[Cause::OpenThread(change)]);
        assert!(!refresh.covers(Section::Workspace), "{change:?}");
    }
}

#[test]
fn starting_stopping_and_asking_reach_the_composer_the_tail_and_the_row_together() {
    for change in [
        ThreadChange::Run,
        ThreadChange::Waiting,
        ThreadChange::BackgroundWork,
    ] {
        let refresh = refresh(&[Cause::OpenThread(change)]);
        for section in [Section::Composer, Section::Transcript, Section::Sidebar] {
            assert!(refresh.covers(section), "{change:?} misses {section:?}");
        }
    }
}

fn visited(refresh: Refresh, answer: impl Fn(Section) -> Outcome) -> (Vec<Section>, Refresh) {
    let mut visited = Vec::new();
    let refreshed = refresh.apply(|section| {
        visited.push(section);
        answer(section)
    });
    (visited, refreshed)
}

#[test]
fn a_wider_section_replaces_the_ones_inside_it() {
    let refresh = Refresh::of(&[Section::Transcript])
        .merge(Refresh::of(&[Section::Page]))
        .merge(Refresh::of(&[Section::Sidebar]));
    let (visited, refreshed) = visited(refresh, |_| Outcome::Refreshed);
    assert_eq!(visited, [Section::Page, Section::Sidebar]);
    assert_eq!(refreshed, refresh);
}

#[test]
fn a_structural_change_rebuilds_only_the_section_it_names() {
    let wanted = Refresh::of(&[Section::Transcript, Section::Composer, Section::Sidebar]);
    let (visited, refreshed) = visited(wanted, |section| {
        if section == Section::Transcript {
            Outcome::Structural(Section::Page)
        } else {
            Outcome::Refreshed
        }
    });
    assert_eq!(
        visited,
        [Section::Transcript, Section::Page, Section::Sidebar],
        "the page already holds the composer"
    );
    assert!(!refreshed.covers(Section::Workspace));
    assert!(refreshed.covers(Section::Composer));
}

#[test]
fn a_section_that_is_not_mounted_needs_nothing() {
    let wanted = Refresh::of(&[Section::Transcript, Section::Sidebar]);
    let (visited, refreshed) = visited(wanted, |section| {
        if section == Section::Transcript {
            Outcome::NotMounted
        } else {
            Outcome::Refreshed
        }
    });
    assert_eq!(visited, [Section::Transcript, Section::Sidebar]);
    assert_eq!(refreshed, Refresh::of(&[Section::Sidebar]));
}

#[test]
fn a_window_rebuild_ends_the_pass() {
    let wanted = Refresh::of(&[Section::Header, Section::Sidebar]);
    let (visited, refreshed) = visited(wanted, |section| {
        if section == Section::Header {
            Outcome::Structural(Section::Workspace)
        } else {
            Outcome::Refreshed
        }
    });
    assert_eq!(visited, [Section::Header, Section::Workspace]);
    assert!(refreshed.covers(Section::Sidebar));
}
