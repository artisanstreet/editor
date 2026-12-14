#[cfg(unix)]
use artisan_folders::{Failure, names, wire};
use artisan_folders::{Folder, FolderId, Reply, Request, forge::Folders};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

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

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(windows)]
#[test]
fn finder_can_resolve_a_nested_windows_path_and_reject_a_replaced_folder() {
    use artisan_folders::forge::BrowseError;
    use std::process::Command;
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("Windows PC");
    let directory = root.join("Projects & notes");
    let project = directory.join("Ångström");
    fs::create_dir_all(&project).unwrap();
    fs::write(directory.join("notes.txt"), "private").unwrap();
    fs::create_dir(directory.join(".private")).unwrap();
    let hidden = directory.join("hidden");
    fs::create_dir(&hidden).unwrap();
    let attributes = Command::new("attrib.exe")
        .arg("+H")
        .arg(&hidden)
        .status()
        .unwrap();
    assert!(attributes.success(), "mark the directory hidden");
    let junction = directory.join("alias");
    let link = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junction)
        .arg(base.path())
        .output()
        .unwrap();
    assert!(link.status.success(), "create the junction: {link:?}");
    let mut source = Folders::new(&root).unwrap();
    let parent = listing(&mut source, FolderId::ROOT)[0].id;
    let children = listing(&mut source, parent);
    assert_eq!(
        children.len(),
        1,
        "files, junctions and hidden folders stay on the PC"
    );
    let folder = children[0].id;
    assert_eq!(children[0].name, "Ångström");
    let Reply::Selected { path } = source.answer(Request::Resolve { folder }).unwrap() else {
        panic!("selecting a folder must return its Windows path");
    };
    assert_eq!(path, project.to_str().unwrap());
    fs::rename(&project, directory.join("original")).unwrap();
    fs::create_dir(&project).unwrap();
    assert!(
        matches!(source.answer(Request::Resolve{folder}),Err(BrowseError::Gone(id)) if id==folder),
        "a folder replacement cannot redirect the user's selection"
    );
    let replacement = listing(&mut source, parent)
        .into_iter()
        .find(|f| f.name == "Ångström")
        .unwrap();
    assert_ne!(folder, replacement.id, "a replacement is a new selection");
}
