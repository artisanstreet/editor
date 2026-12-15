use super::{Action, FolderUpdate, Listing, Visit};
use artisan_folders::Failure;
use std::path::Path;

#[test]
fn a_late_reply_must_not_override_the_latest_double_click() {
    let projects = Path::new("Artisan Street");
    let mut visit = Visit::Opening {
        sequence: 2,
        path: projects.to_owned(),
    };
    let update = |sequence, listing| FolderUpdate { sequence, listing };
    for listing in [Listing::Waiting, Listing::Ready, Listing::Timeout] {
        assert!(
            matches!(visit.update(update(1, listing), "mini"), Action::Ignore),
            "the first click no longer owns the dialog"
        );
    }
    assert!(matches!(
        visit.update(update(2, Listing::Waiting), "mini"),
        Action::Title(_)
    ));
    assert!(
        !visit.selectable(projects),
        "a pending double click cannot confirm the project"
    );
    assert!(
        matches!(visit.update(update(2, Listing::Ready), "mini"), Action::Enter(path) if path == projects)
    );
    assert!(
        visit.selectable(projects),
        "the folder can be selected once it opens"
    );
    assert!(
        matches!(
            visit.update(update(2, Listing::Waiting), "mini"),
            Action::Ignore
        ),
        "delayed progress cannot replace the normal title"
    );
}

#[test]
fn declining_access_blocks_only_the_failed_folder() {
    let desktop = Path::new("Desktop");
    let mut visit = Visit::Opening {
        sequence: 1,
        path: desktop.to_owned(),
    };
    let update = |listing| FolderUpdate {
        sequence: 1,
        listing,
    };
    assert!(matches!(
        visit.update(update(Listing::Declined(Failure::Denied)), "mini"),
        Action::Title(_)
    ));
    assert!(
        !visit.selectable(desktop),
        "denial must not confirm an unreadable folder"
    );
    assert!(
        visit.selectable(Path::new("Artisan Street")),
        "an unrelated folder can still be chosen"
    );
    assert!(
        matches!(visit.update(update(Listing::Ready), "mini"), Action::Ignore),
        "a failed request cannot reopen the directory"
    );
}
