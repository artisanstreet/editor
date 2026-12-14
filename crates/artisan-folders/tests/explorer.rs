use super::{Catalog, MountError, PickError, project};
use crate::{Folder, FolderId};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};

fn projection(root: &Path, visit: impl FnOnce(&Path)) -> Result<Vec<FolderId>, PickError> {
    let listed = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&listed);
    let source = Box::new(move |folder| {
        requests.lock().unwrap().push(folder);
        let (id, name) = match folder {
            FolderId::ROOT => (7, "projects"),
            FolderId(7) => (21, "Editor"),
            _ => panic!("unexpected request {folder:?}"),
        };
        Ok(vec![Folder {
            id: FolderId(id),
            name: name.to_owned(),
            modified: 1_700_000_000,
        }])
    });
    project(
        root,
        Catalog::new(source, "Mac mini".to_owned()),
        |catalog| {
            visit(&root.join("projects"));
            let selection = catalog
                .lock()
                .unwrap()
                .select(root, &root.join("projects/Editor"))?;
            assert_eq!(selection, FolderId(21));
            Ok(())
        },
    )?;
    Ok(listed.lock().unwrap().clone())
}

fn read_directory(path: &Path) -> Vec<u8> {
    let output = Command::new("cmd.exe")
        .current_dir(path)
        .args(["/d", "/c", "dir", "/b", "/ad"])
        .output()
        .expect("enumerate folders from a process outside the Cloud Files provider");
    assert!(
        output.status.success(),
        "directory enumeration failed: {output:?}"
    );
    output.stdout
}

#[test]
fn explorer_populates_only_visited_directories_and_releases_the_projection() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("Mac mini");
    let listed = projection(&root, |projects| {
        for _ in 0..2 {
            assert_eq!(read_directory(projects), b"Editor\r\n");
        }
    })
    .unwrap();
    assert_eq!(
        listed,
        [FolderId::ROOT, FolderId(7)],
        "a repeated visit should stay local"
    );
    assert!(
        !root.exists(),
        "disconnect must remove the empty projection"
    );
}

#[test]
fn disconnect_preserves_a_new_local_folder_even_when_its_name_matches() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("Mac mini");
    let result = projection(&root, |projects| {
        assert_eq!(read_directory(projects), b"Editor\r\n");
        fs::rename(projects, root.join("moved")).unwrap();
        fs::create_dir(projects).unwrap();
    });
    assert!(
        matches!(result, Err(PickError::Mount(MountError::Replaced(_)))),
        "expected a replaced folder, got {result:?}"
    );
    assert!(
        root.join("projects").is_dir(),
        "a local replacement is not a placeholder"
    );
}
