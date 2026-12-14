#[cfg(unix)]
use artisan_folders::{Failure, names};
use artisan_folders::{Folder, FolderId, forge::Folders};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

fn listing(source: &mut Folders, folder: FolderId) -> Vec<Folder> {
    source.list(folder).expect("folder should be readable")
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
    let path = source.resolve(folder).unwrap();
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

    assert_eq!(source.list(folder).unwrap_err().failure(), Failure::Gone);
    assert_eq!(source.resolve(folder).unwrap_err().failure(), Failure::Gone);
    assert_eq!(source.list(FolderId::ROOT).unwrap()[0].name, "moved");

    fs::remove_file(&parent).unwrap();
    fs::create_dir_all(&project).unwrap();
    assert!(
        source.resolve(folder).is_err(),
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
    let path = source.resolve(folder).unwrap();
    assert_eq!(path, project.to_str().unwrap());
    fs::rename(&project, directory.join("original")).unwrap();
    fs::create_dir(&project).unwrap();
    assert!(
        matches!(source.resolve(folder),Err(BrowseError::Gone(id)) if id==folder),
        "a folder replacement cannot redirect the user's selection"
    );
    let replacement = listing(&mut source, parent)
        .into_iter()
        .find(|f| f.name == "Ångström")
        .unwrap();
    assert_ne!(folder, replacement.id, "a replacement is a new selection");
}

#[test]
fn opening_at_home_starts_at_the_correct_folder_and_allows_visiting_its_parent() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home").join("Account");
    fs::create_dir_all(home.join("Projects")).unwrap();
    fs::create_dir(home.with_file_name("Other")).unwrap();
    let (mut folders, opened) = Folders::computer(&home).unwrap();
    let account = opened.home.last().unwrap().id;
    let parent = opened.home[opened.home.len() - 2].id;
    let resolved = folders.resolve(account).unwrap();
    assert!(!resolved.starts_with(r"\\?\"));
    assert!(std::path::Path::new(&resolved).is_absolute());
    assert_eq!(
        fs::canonicalize(resolved).unwrap(),
        fs::canonicalize(&home).unwrap()
    );
    assert_eq!(folders.list(account).unwrap()[0].name, "Projects");
    let siblings = folders.list(parent).unwrap();
    assert_eq!(siblings[0].id, account);
    assert_eq!(siblings[1].name, "Other");
    #[cfg(windows)]
    {
        assert_eq!(
            folders.resolve(FolderId::ROOT).unwrap_err().failure(),
            artisan_folders::Failure::Gone
        );
        assert!(
            folders
                .list(FolderId::ROOT)
                .unwrap()
                .iter()
                .any(|volume| volume.id == opened.home[0].id)
        );
    }
}
