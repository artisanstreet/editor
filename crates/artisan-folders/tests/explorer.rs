use super::{
    Catalog, DialogEvent, FolderUpdate, Listing, MountError, PickError, Projection, project,
};
use crate::{Failure, Folder, FolderId, SourceError};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream},
    runtime::Builder,
};

fn folder(id: u64, name: &str) -> Folder {
    Folder {
        id: FolderId(id),
        name: name.to_owned(),
        modified: 1_700_000_000,
    }
}

fn projection<T>(
    root: &Path,
    visit: impl FnOnce(&mut Projection<'_>) -> Result<T, PickError>,
) -> Result<T, PickError> {
    let source = Box::new(|id| match id {
        FolderId::ROOT => Ok(vec![folder(1, "Desktop"), folder(7, "Artisan Street")]),
        _ => panic!("a shell probe must never request {id:?} from Forge"),
    });
    project(root, Catalog::new(source, "mini".to_owned()), root, visit)
}

fn read_directory(path: &Path) -> Vec<u8> {
    let output = Command::new("cmd.exe")
        .current_dir(path)
        .args(["/d", "/c", "for /d %F in (*) do @echo %F"])
        .output()
        .expect("enumerate folders from outside the provider");
    assert!(
        output.status.success(),
        "directory enumeration failed: {output:?}"
    );
    output.stdout
}

async fn send(writer: &mut DuplexStream, event: DialogEvent) {
    let mut bytes = serde_json::to_vec(&event).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
}

async fn received(reader: &mut BufReader<DuplexStream>, sequence: u64) -> Listing {
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    let update: FolderUpdate = serde_json::from_str(&line).unwrap();
    assert_eq!(update.sequence, sequence);
    update.listing
}

#[test]
fn a_permission_prompt_cannot_hold_up_a_sibling_or_the_final_selection() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("mini");
    let desktop = root.join("Desktop");
    let projects = root.join("Artisan Street");
    let picked = projection(&root, |projection| {
        assert!(
            read_directory(&desktop).is_empty(),
            "a shell probe must not fetch Desktop"
        );
        let runtime = Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        runtime.block_on(async {
            let (mut input, events) = tokio::io::duplex(4096);
            let (replies, output) = tokio::io::duplex(4096);
            let mut output = BufReader::new(output);
            let calls = &AtomicUsize::new(0);
            let source = |id| async move {
                match id {
                    FolderId(1) => std::future::pending().await,
                    FolderId(7) => {
                        calls.fetch_add(1, Ordering::Relaxed);
                        Ok(vec![folder(21, "Editor")])
                    }
                    _ => panic!("unexpected folder request {id:?}"),
                }
            };
            let user = async {
                send(
                    &mut input,
                    DialogEvent::Visit {
                        sequence: 1,
                        path: desktop.clone(),
                    },
                )
                .await;
                assert!(
                    matches!(received(&mut output, 1).await, Listing::Waiting),
                    "the picker must signal a slow folder"
                );
                for sequence in [2, 3] {
                    send(
                        &mut input,
                        DialogEvent::Visit {
                            sequence,
                            path: projects.clone(),
                        },
                    )
                    .await;
                    assert!(
                        matches!(received(&mut output, sequence).await, Listing::Ready),
                        "a sibling must be available"
                    );
                    assert_eq!(read_directory(&projects), b"Editor\r\n");
                }
                send(
                    &mut input,
                    DialogEvent::Finish(Some(projects.join("Editor"))),
                )
                .await;
            };
            let (picked, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(projection.browse(events, replies, &source), user)
            })
            .await
            .expect("switching folders must abandon the unanswered request");
            assert_eq!(
                calls.load(Ordering::Relaxed),
                1,
                "a repeated visit must stay local"
            );
            picked
        })
    })
    .unwrap();
    assert_eq!(picked, Some(FolderId(21)));
    assert!(
        !root.exists(),
        "both opened and unopened folders must be released"
    );
}

#[test]
fn denied_folders_can_be_reopened_and_cancel_does_not_wait_for_forge() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("mini");
    let picked = projection(&root, |projection| {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        runtime.block_on(async {
            let (mut input, events) = tokio::io::duplex(4096);
            let (replies, output) = tokio::io::duplex(4096);
            let calls = AtomicUsize::new(0);
            let source = |_| async {
                if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                    return Err(SourceError::Declined(Failure::Denied));
                }
                std::future::pending().await
            };
            let user = async {
                let mut output = BufReader::new(output);
                let visit = |sequence| DialogEvent::Visit {
                    sequence,
                    path: root.join("Desktop"),
                };
                send(&mut input, visit(1)).await;
                assert!(matches!(
                    received(&mut output, 1).await,
                    Listing::Declined(Failure::Denied)
                ));
                send(&mut input, visit(2)).await;
                assert!(
                    matches!(received(&mut output, 2).await, Listing::Waiting),
                    "retry should start another request"
                );
                send(&mut input, DialogEvent::Finish(None)).await;
            };
            let (picked, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(projection.browse(events, replies, &source), user)
            })
            .await
            .expect("cancel must stop an outstanding read");
            picked
        })
    })
    .unwrap();
    assert_eq!(picked, None);
    assert!(!root.exists());
}

#[test]
fn an_explorer_read_handle_cannot_block_selection() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("mini");
    let projects = root.join("Artisan Street");
    let selected = projection(&root, |projection| {
        let _reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&projects)
            .unwrap();
        projection.folder(&projects)
    })
    .unwrap();
    assert_eq!(selected, FolderId(7));
    assert!(
        !root.exists(),
        "closing the reader must allow projection cleanup"
    );
}

#[test]
fn a_partial_listing_releases_created_placeholders_and_preserves_local_folders() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("mini");
    let parent = root.join("Artisan Street");
    let existing = parent.join("Local");
    let first = parent.join("Editor");
    let result = projection(&root, |projection| {
        fs::create_dir(&existing).unwrap();
        let result = projection.populate(&parent, &[folder(21, "Editor"), folder(22, "Local")]);
        assert!(
            matches!(result, Err(MountError::Populate { .. })),
            "a local folder must cause a collision"
        );
        assert!(
            first.is_dir(),
            "the batch must have created its first placeholder"
        );
        result.map_err(PickError::Mount)
    });
    assert!(
        matches!(result, Err(PickError::Mount(MountError::Populate { .. }))),
        "the picker should report the original collision"
    );
    assert!(
        !first.exists(),
        "created placeholders must be removed after an error"
    );
    assert!(existing.is_dir(), "the local folder must survive cleanup");
}

#[test]
fn disconnect_preserves_a_new_local_folder_even_when_its_name_matches() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("mini");
    let projects = root.join("Artisan Street");
    let result = projection(&root, |projection| {
        fs::rename(&projects, root.join("moved")).unwrap();
        fs::create_dir(&projects).unwrap();
        assert!(matches!(
            projection.folder(&projects),
            Err(PickError::Mount(MountError::Replaced(_)))
        ));
        Ok(())
    });
    assert!(
        matches!(result, Err(PickError::Mount(MountError::Replaced(_)))),
        "expected a replaced folder, got {result:?}"
    );
    assert!(
        projects.is_dir(),
        "a local replacement is not a placeholder"
    );
}
