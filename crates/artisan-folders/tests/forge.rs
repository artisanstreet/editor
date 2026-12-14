use artisan_folders::{Failure, Folder, FolderId, Reply, Request, forge::Folders, names, wire};
use std::{fs, os::unix::fs::symlink};

fn listing(source: &mut Folders, folder: FolderId) -> Vec<Folder> {
    match source
        .answer(Request::List { folder })
        .expect("folder should be readable")
    {
        Reply::Listing { folders } => folders,
        reply @ (Reply::Selected { .. } | Reply::Failed { .. }) => {
            panic!("expected results for {folder:?}, got {reply:?}")
        }
    }
}

#[test]
fn browser_labels_never_replace_the_original_project_path() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("a:b");
    let project = parent.join("NUL.txt");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir(root.path().join("a_b")).unwrap();
    fs::create_dir(root.path().join(".keys")).unwrap();
    fs::write(root.path().join("notes.txt"), "private").unwrap();
    symlink(&parent, root.path().join("alias")).unwrap();

    let mut source = Folders::new(root.path()).unwrap();
    let folders = listing(&mut source, FolderId::ROOT);
    assert_eq!(
        folders.iter().map(|f| &*f.name).collect::<Vec<_>>(),
        ["a:b", "a_b"]
    );
    let local = names::windows(folders).unwrap();
    assert_ne!(
        local[0].name, local[1].name,
        "both names must be selectable"
    );
    let children = names::windows(listing(&mut source, local[0].id)).unwrap();
    assert_ne!(
        children[0].name, "NUL.txt",
        "Windows reserves NUL even with an extension"
    );
    let folder = children[0].id;
    assert_eq!(
        listing(&mut source, local[0].id)[0].id,
        folder,
        "reopening the parent keeps its child selectable"
    );
    let Reply::Selected { path } = source.answer(Request::Resolve { folder }).unwrap() else {
        panic!("expected the Mac path");
    };
    assert_eq!(
        fs::canonicalize(project).unwrap(),
        std::path::Path::new(&path)
    );
}

#[test]
fn replacing_a_folder_or_an_ancestor_cannot_redirect_an_open_picker() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("projects");
    let project = parent.join("editor");
    fs::create_dir_all(&project).unwrap();
    let mut source = Folders::new(root.path()).unwrap();
    let parent_id = listing(&mut source, FolderId::ROOT)[0].id;
    let folder = listing(&mut source, parent_id)[0].id;
    let moved = root.path().join("moved");
    fs::rename(&parent, &moved).unwrap();
    symlink(&moved, &parent).unwrap();

    let mut requests = Vec::new();
    wire::send(&mut requests, &Request::List { folder }).unwrap();
    wire::send(&mut requests, &Request::Resolve { folder }).unwrap();
    wire::send(
        &mut requests,
        &Request::List {
            folder: FolderId::ROOT,
        },
    )
    .unwrap();
    let mut replies = Vec::new();
    source.serve(&requests[..], &mut replies).unwrap();
    let mut response = &replies[..];
    for operation in ["listing", "selection"] {
        let error = wire::receive::<Reply>(&mut response).unwrap();
        assert!(
            matches!(
                error,
                Some(Reply::Failed {
                    error: Failure::Gone
                })
            ),
            "{operation} must reject a symlink substitution: {error:?}"
        );
    }
    let Some(Reply::Listing { folders }) = wire::receive(&mut response).unwrap() else {
        panic!("the user can still browse the original root");
    };
    assert_eq!(folders[0].name, "moved");

    fs::remove_file(&parent).unwrap();
    fs::create_dir_all(&project).unwrap();
    assert!(
        source.answer(Request::Resolve { folder }).is_err(),
        "a new directory with the old name must not become the selection"
    );
    let replacement = listing(&mut source, FolderId::ROOT)
        .into_iter()
        .find(|f| f.name == "projects")
        .unwrap();
    assert_ne!(
        listing(&mut source, replacement.id)[0].id,
        folder,
        "a new folder receives a new identity"
    );
}
