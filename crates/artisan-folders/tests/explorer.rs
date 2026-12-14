use super::{Client, PreviewError, preview};
use crate::{Folder, FolderId, Reply, Request, wire};
use std::{
    fs,
    io::{self, BufReader, Cursor},
    path::Path,
    process::Command,
};

fn projection(root: &Path, visit: impl FnOnce(&Path)) -> Result<Vec<FolderId>, PreviewError> {
    let mut replies = Vec::new();
    for (id, name) in [(7, "projects"), (21, "Editor")] {
        wire::send(
            &mut replies,
            &Reply::Listing {
                folders: vec![Folder {
                    id: FolderId(id),
                    name: name.to_owned(),
                    modified: 1_700_000_000,
                }],
            },
        )
        .expect("encode directory listing");
    }
    let (read, write) = io::pipe().expect("open the request pipe");
    let client = Client::from_streams(Cursor::new(replies), write)?;
    preview(root, client, |_| {
        visit(&root.join("projects"));
        Ok(())
    })?;
    let mut requests = BufReader::new(read);
    let mut listed = Vec::new();
    while let Some(request) = wire::receive(&mut requests).expect("decode folder request") {
        let Request::List { folder } = request else {
            panic!("browsing alone cannot confirm a project");
        };
        listed.push(folder);
    }
    Ok(listed)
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
    assert!(!root.exists(), "disconnect must remove the empty preview");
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
        matches!(result, Err(PreviewError::Replaced(_))),
        "expected a replaced folder, got {result:?}"
    );
    assert!(
        root.join("projects").is_dir(),
        "a local replacement is not a placeholder"
    );
}
