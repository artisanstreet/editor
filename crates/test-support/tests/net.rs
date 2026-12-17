#![cfg(any(target_os = "linux", target_os = "macos"))]

use test_support::net::PortReservation;

#[cfg(target_os = "linux")]
fn first_ephemeral_port() -> u16 {
    let range = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .expect("read the ephemeral port range");
    range
        .split_whitespace()
        .next()
        .expect("the ephemeral port range starts with its first port")
        .parse()
        .expect("the first ephemeral port is a port number")
}

#[cfg(target_os = "macos")]
fn first_ephemeral_port() -> u16 {
    let output = std::process::Command::new("sysctl")
        .args(["-n", "net.inet.ip.portrange.first"])
        .output()
        .expect("read the ephemeral port range");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("the first ephemeral port is a port number")
}

#[test]
fn a_reserved_port_is_one_no_other_listener_can_be_handed_by_binding_port_zero() {
    let reservation = PortReservation::loopback();

    assert!(
        reservation.address().port() < first_ephemeral_port(),
        "{} lies in the range the system hands to listeners bound to port 0",
        reservation.address()
    );
}

#[test]
fn a_reserved_port_cannot_be_reserved_again_while_it_is_held() {
    let reservation = PortReservation::loopback();

    assert!(
        PortReservation::at(reservation.address().port()).is_none(),
        "{} was handed to a second reservation, so two Forges would race for it",
        reservation.address()
    );
}
