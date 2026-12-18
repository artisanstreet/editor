use super::*;
use std::os::unix::process::ExitStatusExt as _;
use std::process::{Child, Command, Stdio};

const TERMINATED: i32 = 15;

fn running_as(directory: &Path, name: &str) -> Child {
    let program = directory.join(name);
    std::fs::copy("/bin/cat", &program).expect("copy the stand-in program");
    Command::new(program)
        .stdin(Stdio::piped())
        .spawn()
        .expect("start the stand-in program")
}

#[test]
fn forge_starts_again_once_the_update_waiter_is_ended_and_the_old_forge_has_settled() {
    let root = tempfile::tempdir().unwrap();
    let group = root.path().join("artisan-forge.service");
    let subgroup = group.join("forge");
    std::fs::create_dir_all(&subgroup).unwrap();
    let mut waiter = running_as(root.path(), "systemd-run");
    let mut forge = running_as(root.path(), "forge");
    let pids = [waiter.id(), forge.id()];
    std::fs::write(group.join("cgroup.procs"), "").unwrap();
    std::fs::write(
        subgroup.join("cgroup.procs"),
        format!("{}\n{}\n", pids[0], pids[1]),
    )
    .unwrap();

    let exits = std::thread::spawn(move || {
        let waiting = waiter.stdin.take();
        let waiter = waiter.wait().unwrap();
        drop(waiting);
        drop(forge.stdin.take());
        (waiter, forge.wait().unwrap())
    });
    settle(&group, Duration::from_secs(20)).unwrap();

    assert!(leftovers(&group).unwrap().is_empty());
    let (waiter, forge) = exits.join().unwrap();
    assert_eq!(waiter.signal(), Some(TERMINATED));
    assert!(forge.success(), "{forge}");
}
