use super::{Running, original};
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
};

#[test]
fn a_program_replaced_on_disk_keeps_its_folder() {
    assert_eq!(
        original(Path::new("/home/a/.local/bin/forge (deleted)")),
        PathBuf::from("/home/a/.local/bin/forge")
    );
    assert_eq!(
        original(Path::new("/home/a/forge")),
        PathBuf::from("/home/a/forge")
    );
}

#[test]
fn the_process_behind_a_socket_is_opened_from_the_kernel() {
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let running = Running::behind(&ours, std::process::id()).unwrap();
    assert_eq!(running.program, std::env::current_exe().unwrap());
    assert!(running.executable.metadata().unwrap().len() > 0);
}
