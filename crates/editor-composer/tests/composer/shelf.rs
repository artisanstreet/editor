use super::{DraftId, DraftKeeper, OpenShelfError, Shelf};
use crate::composer::draft_body::DraftBody;
use crate::composer::draft_session::{DraftHome, KeptDraft, Shelving};

fn drawing(images: Vec<artisan_api::BlobHash>) -> KeptDraft {
    KeptDraft {
        home: DraftHome::NewThread,
        shelving: Shelving::InComposer,
        edited_at: 1,
        body: DraftBody {
            text: "with a picture".into(),
            images,
            ..DraftBody::default()
        },
        post: None,
        lost: Vec::new(),
    }
}

#[test]
fn a_forgotten_draft_takes_its_image_along_unless_another_draft_shows_it() {
    let directory = tempfile::tempdir().unwrap();
    let shelf = Shelf::new(directory.path(), &DraftKeeper::ThisComputer);
    let shared = shelf.keep_image(b"shared").unwrap();
    let own = shelf.keep_image(b"own").unwrap();
    let (first, second) = (DraftId::fresh(), DraftId::fresh());
    shelf
        .keep(&first, drawing(vec![shared.clone(), own.clone()]))
        .unwrap();
    shelf.keep(&second, drawing(vec![shared.clone()])).unwrap();

    shelf.forget(&first).unwrap();

    assert_eq!(shelf.image(&own).unwrap(), None);
    assert_eq!(shelf.image(&shared).unwrap(), Some(b"shared".to_vec()));
}

#[test]
fn unreadable_drafts_are_moved_aside_and_new_ones_can_be_kept() {
    let directory = tempfile::tempdir().unwrap();
    let shelf = Shelf::new(directory.path(), &DraftKeeper::ThisComputer);
    let id = DraftId::fresh();
    shelf.keep(&id, drawing(Vec::new())).unwrap();
    std::fs::write(&shelf.0.record, "{ torn").unwrap();

    let Err(OpenShelfError::SetAside { moved_to, .. }) = shelf.open() else {
        panic!("the torn drafts are set aside");
    };
    assert_eq!(std::fs::read_to_string(moved_to).unwrap(), "{ torn");
    shelf.keep(&id, drawing(Vec::new())).unwrap();
    assert_eq!(shelf.open().unwrap().len(), 1);
}

#[test]
fn one_accounts_drafts_never_open_for_another() {
    let directory = tempfile::tempdir().unwrap();
    let first = Shelf::new(directory.path(), &DraftKeeper::Account("ada".into()));
    let second = Shelf::new(directory.path(), &DraftKeeper::Account("bob".into()));
    first.keep(&DraftId::fresh(), drawing(Vec::new())).unwrap();

    assert_eq!(first.open().unwrap().len(), 1);
    assert!(second.open().unwrap().is_empty());
}
