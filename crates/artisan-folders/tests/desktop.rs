use super::{Catalog, Folder, FolderId};

#[test]
fn a_picker_can_read_nested_folder_metadata_without_opening_the_folder() {
    let source = Box::new(|parent| match parent {
        FolderId::ROOT => Ok(vec![Folder {
            id: FolderId(1),
            name: "Work".into(),
            modified: 12,
        }]),
        FolderId(1) => Ok(vec![Folder {
            id: FolderId(2),
            name: "Project files".into(),
            modified: 34,
        }]),
        _ => Err(crate::Failure::Denied.into()),
    });
    let mut catalog = Catalog::new(source, "Remote".into());
    let folder = catalog
        .find(&["Work".into(), "Project files".into()])
        .unwrap();
    assert_eq!(folder.id, FolderId(2));
    assert_eq!(folder.modified, 34);
}
