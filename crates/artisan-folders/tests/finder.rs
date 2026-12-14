use super::{Client, project};
use crate::{Folder, FolderId, Reply, Request, wire};
use std::{
    fs,
    io::{BufReader, Cursor},
    os::unix::net::UnixStream,
    time::Duration,
};

fn listing(id: u64, name: &str) -> Reply {
    Reply::Listing {
        folders: vec![Folder {
            id: FolderId(id),
            name: name.to_owned(),
            modified: 1_700_000_000,
        }],
    }
}

#[test]
fn macos_reads_only_visited_windows_directories_and_ejects_the_read_only_volume() {
    let base = tempfile::tempdir().unwrap();
    let mount = base.path().join("Windows PC");
    let parent = "R&D #12 %";
    let selected = r"C:\R&D #12 %\Café";
    let mut replies = Vec::new();
    for reply in [
        listing(18, parent),
        listing(26, "Café"),
        Reply::Selected {
            path: selected.to_owned(),
        },
    ] {
        wire::send(&mut replies, &reply).unwrap();
    }
    let (input, output) = UnixStream::pair().unwrap();
    input
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let client = Client::from_streams(Cursor::new(replies), output).unwrap();
    let path = project(&mount, client, |_, catalog| {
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
        let selected = catalog
            .lock()
            .unwrap()
            .resolve(&[parent.to_owned(), "Cafe\u{301}".to_owned()])?;
        Ok(selected)
    })
    .unwrap();
    assert_eq!(path, selected);
    assert!(
        !mount.exists(),
        "a completed preview must remove its mount point"
    );
    let mut requests = BufReader::new(input);
    let mut operations = Vec::new();
    while let Some(request) = wire::receive::<Request>(&mut requests).unwrap() {
        operations.push(request);
    }
    assert!(
        matches!(
            operations.as_slice(),
            [
                Request::List {
                    folder: FolderId::ROOT
                },
                Request::List {
                    folder: FolderId(18)
                },
                Request::Resolve {
                    folder: FolderId(26)
                }
            ]
        ),
        "only the two visited directories and the user's final choice belong on the wire: {operations:?}"
    );
}
