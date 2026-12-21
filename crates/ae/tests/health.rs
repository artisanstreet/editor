use super::*;
use std::net::TcpListener;

const SOON: Duration = Duration::from_millis(300);

fn listener() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let address = listener.local_addr().expect("the bound address");
    (listener, address)
}

#[test]
fn a_forge_that_accepts_connections_but_never_reacts_is_unhealthy() {
    let (hung, address) = listener();

    let checked = check(address, SOON);

    assert!(
        matches!(checked, Err(Unhealthy::Silent { .. })),
        "{checked:?}"
    );
    drop(hung);
}

#[test]
fn a_forge_that_turns_the_knock_away_is_alive() {
    let (serving, address) = listener();
    let refusing = std::thread::spawn(move || {
        let (mut connection, _) = serving.accept().expect("accept the health check");
        connection
            .read_exact(&mut [0; KNOCK.len()])
            .expect("read the health check's knock");
    });

    let checked = check(address, test_support::wait::LIVENESS);

    assert!(checked.is_ok(), "{checked:?}");
    refusing.join().expect("the stand-in Forge finishes");
}

#[test]
fn a_forge_that_answers_is_alive_wherever_it_listens() {
    let (serving, address) = listener();
    let answering = std::thread::spawn(move || {
        let (mut connection, _) = serving.accept().expect("accept the health check");
        connection
            .write_all(b"\x15\x03\x03\x00\x02\x02\x46")
            .expect("answer the health check");
    });
    let everywhere = SocketAddr::from(([0, 0, 0, 0], address.port()));

    let checked = check(everywhere, test_support::wait::LIVENESS);

    assert!(checked.is_ok(), "{checked:?}");
    answering.join().expect("the stand-in Forge finishes");
}

#[test]
fn a_port_nobody_listens_on_is_unreachable() {
    let (closed, address) = listener();
    drop(closed);

    let checked = check(address, SOON);

    assert!(
        matches!(checked, Err(Unhealthy::Unreachable { .. })),
        "{checked:?}"
    );
}
