use super::*;
use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use test_support::wait::LIVENESS;

#[test]
fn unattended_setup_finishes_while_the_service_inheriting_its_output_stays_alive() {
    let (mut client, service) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(LIVENESS)).unwrap();
    let (finished, result) = std::sync::mpsc::channel();
    let installer = std::thread::spawn(move || {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "exec 3<&0; cat <&3 >&3 &"])
            .stdin(OwnedFd::from(service));
        finished.send(run_headless(&mut command)).unwrap();
    });
    result.recv_timeout(LIVENESS).unwrap().unwrap();
    client.write_all(b"ready").unwrap();
    let mut reply = [0; 5];
    client.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"ready");
    drop(client);
    installer.join().unwrap();
}

#[test]
fn unattended_setup_reports_a_failed_installer() {
    let error = run_headless(Command::new("/bin/sh").args(["-c", "exit 17"])).unwrap_err();
    assert!(matches!(error, InstallError::Exited { status, .. } if status.code() == Some(17)));
}
