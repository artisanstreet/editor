use super::{Catalog, project};
use crate::{Folder, FolderId};
use std::{
    fs,
    sync::{Arc, Mutex},
};

#[test]
fn macos_reads_only_visited_windows_directories_and_ejects_the_read_only_volume() {
    let base = tempfile::tempdir().unwrap();
    let mount = base.path().join("Windows PC");
    let parent = "R&D #12 %";
    let operations = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&operations);
    let source = Box::new(move |folder| {
        requests.lock().unwrap().push(folder);
        let (id, name) = match folder {
            FolderId::ROOT => (18, parent),
            FolderId(18) => (26, "Café"),
            _ => panic!("unexpected request {folder:?}"),
        };
        Ok(vec![Folder {
            id: FolderId(id),
            name: name.to_owned(),
            modified: 1_700_000_000,
        }])
    });
    let selected = project(
        &mount,
        Catalog::new(source, "Windows PC".into()),
        |catalog| {
            for _ in 0..2 {
                let entry = fs::read_dir(&mount).unwrap().next().unwrap().unwrap();
                assert_eq!(
                    entry.file_name(),
                    parent,
                    "percent signs and XML characters must survive a round trip"
                );
                let project = entry.path().join("Café");
                assert!(
                    project.is_dir(),
                    "a native lookup must find the accented directory"
                );
            }
            assert!(
                fs::create_dir(mount.join("local")).is_err(),
                "the mount must reject local folders"
            );
            Ok(catalog
                .lock()
                .unwrap()
                .select(&mount, &mount.join(parent).join("Cafe\u{301}"))?)
        },
    )
    .unwrap();
    assert_eq!(selected, FolderId(26));
    assert!(!mount.exists(), "the project volume must be removed");
    assert_eq!(*operations.lock().unwrap(), [FolderId::ROOT, FolderId(18)]);
}
