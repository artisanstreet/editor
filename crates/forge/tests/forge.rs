use std::process::Command;

#[tokio::test]
async fn serving_folders_uses_the_selected_root_without_opening_the_running_forge_database() {
    use artisan_folders::{FolderId, Reply, Request, wire};
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = dir.path().join("projects");
    let project = root.join("Plan alpha");
    std::fs::create_dir(&data).unwrap();
    let _lock = forge_http::lock_data_dir(&data).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(root.join("local.ini"), "private").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&data, root.join("other")).unwrap();

    let mut child = tokio::process::Command::new(test_support::built_binary!("forge"))
        .arg("--data")
        .arg(&data)
        .arg("--serve-folders")
        .arg(&root)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    tokio::time::timeout(test_support::wait::LIVENESS, async {
        let mut bytes = Vec::new();
        wire::send(
            &mut bytes,
            &Request::List {
                folder: FolderId::ROOT,
            },
        )
        .unwrap();
        input.write_all(&bytes).await.unwrap();
        bytes.clear();
        output.read_until(b'\n', &mut bytes).await.unwrap();
        let Some(Reply::Listing { folders }) = wire::receive(&mut &bytes[..]).unwrap() else {
            panic!("Forge must answer the directory request before EOF");
        };
        assert_eq!(folders.len(), 1, "files and symlinks stay on the server");
        assert_eq!(folders[0].name, "Plan alpha");
        bytes.clear();
        wire::send(
            &mut bytes,
            &Request::Resolve {
                folder: folders[0].id,
            },
        )
        .unwrap();
        input.write_all(&bytes).await.unwrap();
        drop(input);
        bytes.clear();
        output.read_until(b'\n', &mut bytes).await.unwrap();
        let Some(Reply::Selected { path }) = wire::receive(&mut &bytes[..]).unwrap() else {
            panic!("Forge must resolve the selected folder ID");
        };
        assert_eq!(
            project.canonicalize().unwrap(),
            std::fs::canonicalize(&path).unwrap()
        );
        let status = child.wait().await.unwrap();
        assert!(status.success(), "folder session ended with {status}");
    })
    .await
    .expect("Forge must finish when the transport closes");
}

#[test]
fn a_second_forge_on_the_same_data_exits_and_logs_why() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let _lock = forge_http::lock_data_dir(&data).unwrap();
    let log = dir.path().join("forge.log");
    let status = Command::new(test_support::built_binary!("forge"))
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0", "--log"])
        .arg(&log)
        .status()
        .unwrap();
    assert!(!status.success());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("another Forge is using"), "{text}");
}

#[test]
fn forge_rotates_a_full_log_into_an_archive() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let _lock = forge_http::lock_data_dir(&data).unwrap();
    let log = dir.path().join("forge.log");
    let full = vec![b'x'; 16 * 1024 * 1024];
    std::fs::write(&log, &full).unwrap();
    let status = Command::new(test_support::built_binary!("forge"))
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0", "--log"])
        .arg(&log)
        .status()
        .unwrap();
    assert!(!status.success());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("another Forge is using"), "{text}");
    assert!(text.len() < 64 * 1024, "the old log moved out of forge.log");
    assert_eq!(
        std::fs::read(dir.path().join("forge.log.1")).unwrap().len(),
        full.len(),
        "the full log is kept as the first archive"
    );
}

#[cfg(windows)]
struct Running(std::process::Child);

#[cfg(windows)]
impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().expect("stop the Forge under test");
    }
}

#[cfg(windows)]
#[test]
fn a_stop_asked_for_while_forge_starts_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let mut command = Command::new(test_support::built_binary!("forge"));
    command
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0"]);
    for (variable, folder) in [
        ("USERPROFILE", "home"),
        ("LOCALAPPDATA", "local"),
        ("APPDATA", "roaming"),
    ] {
        let folder = dir.path().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        command.env(variable, folder);
    }
    let mut forge = Running(command.spawn().unwrap());

    std::fs::write(data.join("forge.stop"), forge.0.id().to_string()).unwrap();

    let status = test_support::wait::wait_for(
        "Forge to honour the stop request",
        test_support::wait::LIVENESS,
        || forge.0.try_wait().unwrap(),
    );
    let log = std::fs::read_to_string(data.join("forge.log")).unwrap();
    assert!(status.success(), "{log}");
    assert!(log.contains("asked to stop by"), "{log}");
    assert!(!data.join("forge.pid").exists(), "{log}");
}
