use super::*;
use crate::{Folder, FolderId};

#[test]
#[ignore = "requires a user mount namespace with /dev/fuse and fusermount3"]
fn file_chooser_can_traverse_a_lazy_read_only_volume_and_release_it() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("Workstation");
    let visits = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&visits);
    let source = Box::new(move |id| {
        requests.lock().unwrap().push(id);
        let (id, name) = match id {
            FolderId::ROOT => (8, "Projects"),
            FolderId(8) => (11, "Démo & notes"),
            _ => panic!("unexpected request {id:?}"),
        };
        Ok(vec![Folder {
            id: FolderId(id),
            name: name.to_owned(),
            modified: 1_700_000_000,
        }])
    });
    let tree = Catalog::new(source, "Workstation".into());
    let (selected, open_directory) = project(&root, tree, |catalog| {
        let folder = root.join("Projects/Démo & notes");
        assert!(folder.is_dir());
        for _ in 0..2 {
            let names = fs::read_dir(root.join("Projects"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>();
            assert_eq!(names, ["Démo & notes"]);
        }
        assert!(fs::create_dir(root.join("New Folder")).is_err());
        assert!(fs::write(root.join("private"), "ignored").is_err());
        assert!(matches!(
            catalog.lock().unwrap().select(&root, base.path()),
            Err(crate::catalog::LookupError::Outside { .. })
        ));
        let id = catalog.lock().unwrap().select(&root, &folder)?;
        Ok((id, fs::File::open(folder).unwrap()))
    })
    .unwrap();
    assert_eq!(selected, FolderId(11));
    assert_eq!(*visits.lock().unwrap(), [FolderId::ROOT, FolderId(8)]);
    assert!(!root.exists());
    drop(open_directory);
}
