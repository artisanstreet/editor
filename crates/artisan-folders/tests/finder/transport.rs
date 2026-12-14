use artisan_folders::{FolderId, Reply, Request, wire};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::{self, Read},
    process::{Command, Stdio},
};

#[test]
fn closing_the_windows_transport_ejects_an_idle_mount() {
    let directory = tempfile::tempdir().unwrap();
    let mount = directory.path().join("Test PC");
    let mut child = Command::new(env!("CARGO_BIN_EXE_artisan-folders"))
        .args(["--receive", "mount"])
        .arg(&mount)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    wire::send(
        &mut input,
        &Reply::Listing {
            folders: Vec::new(),
        },
    )
    .unwrap();
    drop(input);
    let mut messages = Vec::new();
    let mut bytes = [0; 256];
    let timeout = Timespec {
        tv_sec: 8,
        tv_nsec: 0,
    };
    for _ in 0..3 {
        let mut watching = [PollFd::new(&output, PollFlags::IN)];
        if poll(&mut watching, Some(&timeout)).unwrap() == 0 {
            break;
        }
        let size = output.read(&mut bytes).unwrap();
        if size == 0 {
            let status = child.wait().unwrap();
            assert!(
                status.success(),
                "the receiver should exit after EOF: {status}"
            );
            let root = wire::receive::<Request>(&mut io::Cursor::new(messages)).unwrap();
            assert!(
                matches!(
                    root,
                    Some(Request::List {
                        folder: FolderId::ROOT
                    })
                ),
                "the receiver must have requested the root"
            );
            assert!(
                !mount.exists(),
                "no disconnected network volume should remain"
            );
            return;
        }
        messages.extend_from_slice(&bytes[..size]);
    }
    if mount.exists() {
        let status = Command::new("/sbin/umount").arg(&mount).status().unwrap();
        assert!(status.success(), "eject the stalled test volume");
    }
    child.kill().unwrap();
    child.wait().unwrap();
    panic!("Finder must disconnect when the transport closes");
}
